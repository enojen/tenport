use reqwest::{Response, StatusCode};
use ring::hmac;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};

use crate::client;
use crate::pull_requests::{
    HEAD, MERGE_COMMIT, NEW_HEAD, REPO, task_with_checks, task_with_checks_and_no_ci, wanted,
};
use crate::server::{GITHUB_WEBHOOK_SECRET, TestServer};
use crate::stored_events::{TaskScope, stored_events, stored_events_of_type};

fn signature(secret: &str, body: &[u8]) -> String {
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    format!("sha256={}", hex::encode(hmac::sign(&key, body).as_ref()))
}

pub async fn post_webhook(server: &TestServer, event: &str, payload: &Value) -> Response {
    let signed = signature(GITHUB_WEBHOOK_SECRET, payload.to_string().as_bytes());
    let response = client::receive_github_webhook(server, event, Some(&signed), payload).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    response
}

fn repository() -> Value {
    json!({ "full_name": REPO })
}

pub fn pull_request_changed(action: &str, number: u64) -> Value {
    json!({
        "action": action,
        "number": number,
        "pull_request": { "number": number },
        "repository": repository()
    })
}

fn check_run_completed(sha: &str) -> Value {
    json!({
        "action": "completed",
        "check_run": { "head_sha": sha, "status": "completed", "conclusion": "success" },
        "repository": repository()
    })
}

fn check_run(status: &str, conclusion: Option<&str>) -> Value {
    json!({ "name": "build", "status": status, "conclusion": conclusion })
}

async fn opened_pull_request(server: &TestServer, token: &Token) -> String {
    let project = task_with_checks(server, token, None).await;
    let response = client::open_pull_request(server, token, &wanted(&project, false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    project
}

pub fn ten_301<'a>(token: &'a Token, project: &'a str) -> TaskScope<'a> {
    TaskScope {
        token,
        project,
        task: "TEN-301",
    }
}

pub async fn pr_changes_with(
    server: &TestServer,
    scope: &TaskScope<'_>,
    field: &str,
) -> Vec<Value> {
    stored_events_of_type(server, scope, "pr.changed")
        .await
        .into_iter()
        .filter(|event| event.get(field).is_some())
        .collect()
}

async fn actors_of_type(server: &TestServer, kind: &str) -> Vec<String> {
    sqlx::query_scalar("select actor from events where type = ? order by rowid")
        .bind(kind)
        .fetch_all(&server.db)
        .await
        .unwrap()
}

async fn wait_for_commit_statuses_written(
    server: &TestServer,
    scope: &TaskScope<'_>,
    count: usize,
) {
    for _ in 0..200 {
        if stored_events_of_type(server, scope, "task.commit_status_written")
            .await
            .len()
            >= count
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    panic!("the commit statuses were not written");
}

async fn stored_pull_request_12(
    server: &TestServer,
    token: &Token,
    project: &str,
) -> (String, Option<String>) {
    let response = client::find_pull_request(server, token, "12", &[("project", project)]).await;
    let read: Value = response.json().await.unwrap();
    let ci = read["ci"].as_str().map(str::to_owned);
    (read["state"].as_str().unwrap().to_owned(), ci)
}

fn ci_finished(project: &str, sha: &str, ci: &str) -> Value {
    json!({
        "type": "pr.changed",
        "project": project,
        "task": "TEN-301",
        "number": 12,
        "head_sha": sha,
        "ci": ci
    })
}

#[tokio::test]
async fn a_webhook_with_a_bad_or_missing_signature_is_unauthorized() {
    let server = TestServer::start().await;
    let payload = json!({ "zen": "Keep it logically awesome." });
    let wrong = signature("another secret", payload.to_string().as_bytes());

    let bad = client::receive_github_webhook(&server, "ping", Some(&wrong), &payload).await;
    let missing = client::receive_github_webhook(&server, "ping", None, &payload).await;

    assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(missing.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn ping_is_answered() {
    let server = TestServer::start().await;

    post_webhook(
        &server,
        "ping",
        &json!({ "zen": "Keep it logically awesome.", "hook_id": 1 }),
    )
    .await;
}

#[tokio::test]
async fn without_a_webhook_secret_the_route_is_not_found() {
    let server = TestServer::start_without_github_webhook_secret().await;
    let payload = json!({ "zen": "Keep it logically awesome." });
    let signed = signature(GITHUB_WEBHOOK_SECRET, payload.to_string().as_bytes());

    let response = client::receive_github_webhook(&server, "ping", Some(&signed), &payload).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_merged_pull_request_writes_the_merge_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;
    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "merge_commit_sha").await,
        vec![json!({
            "type": "pr.changed",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "state": "merged",
            "merge_commit_sha": MERGE_COMMIT,
            "head_in_base": true
        })]
    );
    assert_eq!(actors_of_type(&server, "pr.changed").await, vec!["server"]);
}

#[tokio::test]
async fn a_squash_merge_has_the_head_outside_the_base() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "diverged");

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;

    let merged = pr_changes_with(&server, &ten_301(&token, &project), "merge_commit_sha").await;
    assert_eq!(merged[0]["head_in_base"], false);
    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await.0,
        "merged".to_owned()
    );
}

#[tokio::test]
async fn a_close_without_merge_writes_the_close_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.close_pull(12);

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;
    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "state").await,
        vec![
            json!({ "type": "pr.changed", "project": project, "task": "TEN-301", "number": 12, "state": "closed" })
        ]
    );
    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "merge_commit_sha")
            .await
            .is_empty()
    );
    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await.0,
        "closed".to_owned()
    );
}

#[tokio::test]
async fn a_draft_marked_ready_on_github_and_back_writes_both_events() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;

    server.github.set_draft(12, false);
    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("ready_for_review", 12),
    )
    .await;
    server.github.set_draft(12, true);
    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("converted_to_draft", 12),
    )
    .await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "draft").await,
        vec![
            json!({ "type": "pr.changed", "project": project, "task": "TEN-301", "number": 12, "draft": false }),
            json!({ "type": "pr.changed", "project": project, "task": "TEN-301", "number": 12, "draft": true })
        ]
    );
    assert_eq!(
        actors_of_type(&server, "pr.changed").await,
        vec!["server", "server"]
    );
}

#[tokio::test]
async fn a_merge_with_a_finished_ci_records_the_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![ci_finished(&project, HEAD, "pass")]
    );
    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await,
        ("merged".to_owned(), Some("pass".to_owned()))
    );
}

#[tokio::test]
async fn a_new_push_writes_the_new_head_and_waits_for_the_expected_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.push_branch("TEN-301", NEW_HEAD);

    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("synchronize", 12),
    )
    .await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "head_sha").await,
        vec![json!({
            "type": "pr.changed",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "head_sha": NEW_HEAD
        })]
    );
    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .is_empty()
    );
    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await,
        ("open".to_owned(), Some("pending".to_owned()))
    );
}

#[tokio::test]
async fn a_completed_check_run_writes_the_ci_pass() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);

    post_webhook(&server, "check_run", &check_run_completed(HEAD)).await;
    post_webhook(&server, "check_run", &check_run_completed(HEAD)).await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![ci_finished(&project, HEAD, "pass")]
    );
    assert_eq!(actors_of_type(&server, "pr.changed").await, vec!["server"]);
}

#[tokio::test]
async fn a_check_run_with_other_checks_still_running_writes_nothing() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_check_runs(
        HEAD,
        vec![
            check_run("completed", Some("success")),
            check_run("in_progress", None),
        ],
    );

    post_webhook(&server, "check_run", &check_run_completed(HEAD)).await;

    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_ci_that_finishes_after_the_merge_is_still_recorded() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");
    server
        .github
        .set_check_runs(HEAD, vec![check_run("in_progress", None)]);
    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("failure"))]);

    post_webhook(
        &server,
        "check_suite",
        &json!({
            "action": "completed",
            "check_suite": { "head_sha": HEAD, "conclusion": "failure" },
            "repository": repository()
        }),
    )
    .await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![ci_finished(&project, HEAD, "fail")]
    );
    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await,
        ("merged".to_owned(), Some("fail".to_owned()))
    );
}

#[tokio::test]
async fn a_commit_status_finishes_the_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_statuses(
        HEAD,
        vec![json!({ "state": "success", "context": "ci/build" })],
    );

    post_webhook(
        &server,
        "status",
        &json!({ "sha": HEAD, "state": "success", "context": "ci/build", "repository": repository() }),
    )
    .await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![ci_finished(&project, HEAD, "pass")]
    );
}

#[tokio::test]
async fn a_commit_status_of_tenbox_reads_no_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_statuses(
        HEAD,
        vec![json!({ "state": "success", "context": "ci/build" })],
    );

    post_webhook(
        &server,
        "status",
        &json!({ "sha": HEAD, "state": "success", "context": "tenbox/fast", "repository": repository() }),
    )
    .await;

    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_repository_without_workflows_or_rules_has_no_ci_right_after_the_pull_request_opens() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks_and_no_ci(&server, &token, None).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.json::<Value>().await.unwrap()["ci"], "none");
    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![ci_finished(&project, HEAD, "none")]
    );
}

#[tokio::test]
async fn a_403_for_the_branch_rules_counts_as_no_rules_for_the_pull_request_event() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks_and_no_ci(&server, &token, None).await;
    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    server.github.forbid_branch_rules();
    server.github.push_branch("TEN-301", NEW_HEAD);

    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("synchronize", 12),
    )
    .await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .last(),
        Some(&ci_finished(&project, NEW_HEAD, "none"))
    );
}

#[tokio::test]
async fn a_rate_limited_answer_for_the_branch_rules_is_still_an_error() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks_and_no_ci(&server, &token, None).await;
    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    server.github.rate_limit_branch_rules(37);
    server.github.push_branch("TEN-301", NEW_HEAD);
    let payload = pull_request_changed("synchronize", 12);
    let signed = signature(GITHUB_WEBHOOK_SECRET, payload.to_string().as_bytes());

    let response =
        client::receive_github_webhook(&server, "pull_request", Some(&signed), &payload).await;

    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "37");
}

#[tokio::test]
async fn a_workflow_on_pull_request_keeps_the_ci_pending() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.json::<Value>().await.unwrap()["ci"], "pending");
    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_workflow_on_push_only_is_no_ci_of_the_pull_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    server
        .github
        .add_workflow("release.yaml", "on:\n  push:\n    tags: ['v*']\n");
    let project = task_with_checks_and_no_ci(&server, &token, None).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.json::<Value>().await.unwrap()["ci"], "none");
}

#[tokio::test]
async fn required_status_checks_of_the_base_keep_the_ci_pending() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    server.github.require_status_checks("main");
    let project = task_with_checks_and_no_ci(&server, &token, None).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.json::<Value>().await.unwrap()["ci"], "pending");
    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci")
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn reading_a_pull_request_writes_the_mergeable_change() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_mergeable(12, Some(false), "dirty");

    let read: Value = client::find_pull_request(&server, &token, "12", &[("project", &project)])
        .await
        .json()
        .await
        .unwrap();
    client::find_pull_request(&server, &token, "12", &[("project", &project)]).await;

    assert_eq!(read["mergeable"], false);
    assert_eq!(read["mergeable_state"], "dirty");
    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "mergeable").await,
        vec![json!({
            "type": "pr.changed",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "mergeable": false,
            "mergeable_state": "dirty"
        })]
    );
}

#[tokio::test]
async fn a_push_to_the_base_reads_the_mergeable_of_its_open_pull_requests() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_mergeable(12, Some(true), "clean");

    post_webhook(
        &server,
        "push",
        &json!({ "ref": "refs/heads/other", "repository": repository() }),
    )
    .await;
    assert!(
        pr_changes_with(&server, &ten_301(&token, &project), "mergeable")
            .await
            .is_empty()
    );
    post_webhook(
        &server,
        "push",
        &json!({ "ref": "refs/heads/main", "repository": repository() }),
    )
    .await;

    let changed = pr_changes_with(&server, &ten_301(&token, &project), "mergeable").await;
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0]["mergeable_state"], "clean");
}

#[tokio::test]
async fn a_pull_request_that_tenport_does_not_know_is_ignored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    let scope = ten_301(&token, &project);
    wait_for_commit_statuses_written(&server, &scope, 2).await;
    let before = stored_events(&server, &scope).await.len();

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 99)).await;
    post_webhook(
        &server,
        "check_run",
        &check_run_completed("0123456789abcdef0123456789abcdef01234567"),
    )
    .await;
    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("labeled", 12),
    )
    .await;
    post_webhook(&server, "issues", &json!({ "action": "opened" })).await;

    assert_eq!(stored_events(&server, &scope).await.len(), before);
}

#[tokio::test]
async fn a_body_that_is_not_the_event_is_a_bad_request() {
    let server = TestServer::start().await;
    let payload = json!({ "action": "closed" });
    let signed = signature(GITHUB_WEBHOOK_SECRET, payload.to_string().as_bytes());

    let response =
        client::receive_github_webhook(&server, "pull_request", Some(&signed), &payload).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_pull_request_that_is_closed_reopened_and_then_merged_closes_its_task() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.close_pull(12);
    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;
    post_webhook(
        &server,
        "pull_request",
        &pull_request_changed("reopened", 12),
    )
    .await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;

    assert_eq!(
        stored_pull_request_12(&server, &token, &project).await.0,
        "merged".to_owned()
    );
    let closed = stored_events_of_type(&server, &ten_301(&token, &project), "task.closed").await;
    assert_eq!(closed.len(), 1);
}

#[tokio::test]
async fn a_ci_that_is_run_again_at_the_same_head_and_passes_writes_the_pass() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("failure"))]);
    post_webhook(&server, "check_run", &check_run_completed(HEAD)).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);

    post_webhook(&server, "check_run", &check_run_completed(HEAD)).await;

    assert_eq!(
        pr_changes_with(&server, &ten_301(&token, &project), "ci").await,
        vec![
            ci_finished(&project, HEAD, "fail"),
            ci_finished(&project, HEAD, "pass")
        ]
    );
}
