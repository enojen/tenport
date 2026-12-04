use std::time::Duration;

use super::*;
use crate::server::TEST_CI_WAIT;

const MERGE_COMMIT: &str = "7d1f0c2b3a4e5f60718293a4b5c6d7e8f9a0b1c2";

async fn opened_pull_request(server: &TestServer, token: &Token) -> String {
    let project = task_with_checks(server, token, None).await;
    let response = post_pull_request(server, token, wanted(&project, "Adds it.", false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    project
}

async fn poll(server: &TestServer) {
    server
        .pull_requests
        .poll_open_pull_requests(&server.db)
        .await
        .unwrap();
}

async fn events_of_type(server: &TestServer, kind: &str) -> Vec<Value> {
    let bodies: Vec<String> =
        sqlx::query_scalar("select body from events where type = ? order by rowid")
            .bind(kind)
            .fetch_all(&server.db)
            .await
            .unwrap();
    bodies
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect()
}

async fn pull_request_12(server: &TestServer, token: &Token, project: &str) -> Value {
    get(
        server,
        token,
        &format!("/pull-requests/12?project={project}"),
    )
    .await
    .json()
    .await
    .unwrap()
}

fn check_run(status: &str, conclusion: Option<&str>) -> Value {
    json!({ "name": "build", "status": status, "conclusion": conclusion })
}

fn ci_finished(project: &str, ci: &str) -> Value {
    json!({
        "type": "pr.ci_finished",
        "project": project,
        "task": "TEN-301",
        "number": 12,
        "sha": HEAD,
        "ci": ci
    })
}

#[tokio::test]
async fn a_green_ci_writes_pr_ci_finished_pass_once_per_sha() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);
    server.github.set_statuses(
        HEAD,
        vec![json!({ "state": "success", "context": "ci/old" })],
    );

    poll(&server).await;
    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "pass")]);
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["ci"], "pass");
    assert_eq!(read["head_sha"], HEAD);
    assert_eq!(read["state"], "open");
    assert_eq!(read["merged"], false);
}

#[tokio::test]
async fn a_failed_or_cancelled_check_is_a_failed_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_check_runs(
        HEAD,
        vec![
            check_run("completed", Some("success")),
            check_run("completed", Some("cancelled")),
            check_run("in_progress", None),
        ],
    );

    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "fail")]);
}

#[tokio::test]
async fn a_failed_commit_status_is_a_failed_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);
    server
        .github
        .set_statuses(HEAD, vec![json!({ "state": "error", "context": "ci/old" })]);

    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "fail")]);
}

#[tokio::test]
async fn a_pending_check_writes_no_event_and_the_table_says_pending() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_check_runs(
        HEAD,
        vec![
            check_run("completed", Some("success")),
            check_run("queued", None),
        ],
    );

    poll(&server).await;

    assert!(events_of_type(&server, "pr.ci_finished").await.is_empty());
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["ci"], "pending");
    assert_eq!(read["head_sha"], HEAD);
}

#[tokio::test]
async fn no_checks_is_pending_at_first_and_none_after_the_wait() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;

    poll(&server).await;
    assert!(events_of_type(&server, "pr.ci_finished").await.is_empty());
    tokio::time::sleep(TEST_CI_WAIT.checks_appear_within).await;
    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "none")]);
    assert_eq!(
        pull_request_12(&server, &token, &project).await["ci"],
        "none"
    );
}

#[tokio::test]
async fn an_answer_that_did_not_change_writes_nothing() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("in_progress", None)]);

    poll(&server).await;
    let events_before = all_events(&server).await;
    poll(&server).await;

    assert_eq!(server.github.not_modified(), 3);
    assert_eq!(all_events(&server).await, events_before);
}

async fn all_events(server: &TestServer) -> i64 {
    sqlx::query_scalar("select count(*) from events")
        .fetch_one(&server.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_merge_writes_pr_merged_with_the_head_in_the_base() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    poll(&server).await;
    poll(&server).await;

    let merged = events_of_type(&server, "pr.merged").await;
    assert_eq!(
        merged,
        vec![json!({
            "type": "pr.merged",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "merge_commit_sha": MERGE_COMMIT,
            "head_in_base": true
        })]
    );
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["state"], "merged");
    assert_eq!(read["merged"], true);
    assert_eq!(read["merge_commit_sha"], MERGE_COMMIT);
    assert_eq!(read["head_in_base"], true);
}

#[tokio::test]
async fn a_squash_merge_has_the_head_outside_the_base() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "diverged");

    poll(&server).await;

    let merged = events_of_type(&server, "pr.merged").await;
    assert_eq!(merged[0]["head_in_base"], false);
    assert_eq!(
        pull_request_12(&server, &token, &project).await["head_in_base"],
        false
    );
}

#[tokio::test]
async fn a_close_without_merge_writes_pr_closed() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.close_pull(12);

    poll(&server).await;
    poll(&server).await;

    let closed = events_of_type(&server, "pr.closed").await;
    assert_eq!(
        closed,
        vec![json!({ "type": "pr.closed", "project": project, "task": "TEN-301", "number": 12 })]
    );
    assert!(events_of_type(&server, "pr.merged").await.is_empty());
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["state"], "closed");
    assert_eq!(read["merged"], false);
}

#[tokio::test]
async fn a_pull_request_that_fails_does_not_stop_the_others() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    insert_pull_request(&server, &project, 9).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);

    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "pass")]);
}

#[tokio::test]
async fn opening_a_pull_request_wakes_the_poller() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    tokio::spawn(
        server
            .pull_requests
            .clone()
            .poll_every(server.db.clone(), Duration::from_secs(3600)),
    );
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);

    let project = opened_pull_request(&server, &token).await;

    for _ in 0..100 {
        if !events_of_type(&server, "pr.ci_finished").await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "pass")]);
}

#[tokio::test]
async fn a_client_cannot_send_the_polled_events() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut finished = event(STARTED_ID, "pr.ci_finished", &project);
    finished["number"] = json!(12);
    finished["sha"] = json!(HEAD);
    finished["ci"] = json!("pass");
    let mut merged = event(FAST_ID, "pr.merged", &project);
    merged["number"] = json!(12);
    merged["merge_commit_sha"] = json!(MERGE_COMMIT);
    merged["head_in_base"] = json!(true);
    let mut closed = event(FULL_ID, "pr.closed", &project);
    closed["number"] = json!(12);
    let mut synchronized = event(STARTED_ID, "pr.synchronized", &project);
    synchronized["number"] = json!(12);
    synchronized["head_sha"] = json!(HEAD);
    let mut converted = event(FAST_ID, "pr.converted_to_draft", &project);
    converted["number"] = json!(12);
    let mut mergeable = event(FULL_ID, "pr.mergeable_changed", &project);
    mergeable["number"] = json!(12);
    mergeable["mergeable"] = json!(true);
    mergeable["mergeable_state"] = json!("clean");

    for sent in [finished, merged, closed, synchronized, converted, mergeable] {
        let response = reqwest::Client::new()
            .post(server.url("/events"))
            .bearer_auth(token.expose())
            .json(&json!([sent]))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
}

async fn actors_of_type(server: &TestServer, kind: &str) -> Vec<String> {
    sqlx::query_scalar("select actor from events where type = ? order by rowid")
        .bind(kind)
        .fetch_all(&server.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn a_new_push_writes_pr_synchronized_then_the_ci_of_the_new_sha() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);
    poll(&server).await;
    server.github.push_branch("TEN-301", OLD_HEAD);
    server
        .github
        .set_check_runs(OLD_HEAD, vec![check_run("completed", Some("failure"))]);

    poll(&server).await;

    assert_eq!(
        events_of_type(&server, "pr.synchronized").await,
        vec![json!({
            "type": "pr.synchronized",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "head_sha": OLD_HEAD
        })]
    );
    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished.len(), 2);
    assert_eq!(finished[1]["sha"], OLD_HEAD);
    assert_eq!(finished[1]["ci"], "fail");
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["head_sha"], OLD_HEAD);
    assert_eq!(read["ci"], "fail");
}

#[tokio::test]
async fn a_new_push_makes_the_ci_pending_until_it_finishes() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server
        .github
        .set_check_runs(HEAD, vec![check_run("completed", Some("success"))]);
    poll(&server).await;
    server.github.push_branch("TEN-301", OLD_HEAD);
    server
        .github
        .set_check_runs(OLD_HEAD, vec![check_run("in_progress", None)]);

    poll(&server).await;

    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["head_sha"], OLD_HEAD);
    assert_eq!(read["ci"], "pending");
}

#[tokio::test]
async fn a_draft_marked_ready_on_github_and_back_writes_both_events() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;

    server.github.set_draft(12, false);
    poll(&server).await;
    assert_eq!(
        pull_request_12(&server, &token, &project).await["draft"],
        false
    );
    server.github.set_draft(12, true);
    poll(&server).await;
    poll(&server).await;

    let ready = events_of_type(&server, "pr.ready_for_review").await;
    assert_eq!(
        ready,
        vec![
            json!({ "type": "pr.ready_for_review", "project": project, "task": "TEN-301", "number": 12 })
        ]
    );
    assert_eq!(
        actors_of_type(&server, "pr.ready_for_review").await,
        vec!["server"]
    );
    let converted = events_of_type(&server, "pr.converted_to_draft").await;
    assert_eq!(
        converted,
        vec![
            json!({ "type": "pr.converted_to_draft", "project": project, "task": "TEN-301", "number": 12 })
        ]
    );
    assert_eq!(
        pull_request_12(&server, &token, &project).await["draft"],
        true
    );
}

#[tokio::test]
async fn mergeable_is_written_once_github_knows_it() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;

    poll(&server).await;
    assert!(
        events_of_type(&server, "pr.mergeable_changed")
            .await
            .is_empty()
    );
    server.github.set_mergeable(12, Some(false), "dirty");
    poll(&server).await;
    poll(&server).await;

    assert_eq!(
        events_of_type(&server, "pr.mergeable_changed").await,
        vec![json!({
            "type": "pr.mergeable_changed",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "mergeable": false,
            "mergeable_state": "dirty"
        })]
    );
    let read = pull_request_12(&server, &token, &project).await;
    assert_eq!(read["mergeable"], false);
    assert_eq!(read["mergeable_state"], "dirty");
}

#[tokio::test]
async fn a_sha_with_only_a_tenbox_status_has_no_ci() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.set_statuses(
        HEAD,
        vec![json!({ "state": "success", "context": "tenbox/fast" })],
    );

    poll(&server).await;
    assert!(events_of_type(&server, "pr.ci_finished").await.is_empty());
    tokio::time::sleep(TEST_CI_WAIT.checks_appear_within).await;
    poll(&server).await;

    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished, vec![ci_finished(&project, "none")]);
}
