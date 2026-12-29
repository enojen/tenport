use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::client;
use crate::runs::project_of;
use crate::server::TestServer;
use crate::stored_events::{TaskScope, stored_events_of_type};

mod commit_statuses;
mod refresh_open;

pub const REPO: &str = "enojen/tenport";
pub const HEAD: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const OLD_HEAD: &str = "9b0ab1fa0c3e5e0a3f1b5e2d7c4a8b6e1f0d2c3a";
pub const MERGE_COMMIT: &str = "7d1f0c2b3a4e5f60718293a4b5c6d7e8f9a0b1c2";
pub const NEW_HEAD: &str = "c3d2e1f0a9b8c7d6e5f4a3b2c1d0e9f8a7b6c5d4";
pub const PULL_REQUEST_WORKFLOW: &str =
    "on: pull_request\njobs:\n  build:\n    runs-on: ubuntu-latest\n";
const STARTED_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40";
const FAST_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";
const FULL_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f42";

fn event(id: &str, kind: &str, project: &str) -> Value {
    json!({
        "id": id,
        "at": OffsetDateTime::now_utc().format(&Rfc3339).unwrap(),
        "type": kind,
        "project": project,
        "task": "TEN-301"
    })
}

fn started(project: &str, title: Option<&str>, branch: Option<&str>) -> Value {
    let mut started = event(STARTED_ID, "task.started", project);
    started["title"] = json!(title);
    if let Some(branch) = branch {
        started["branch"] = json!(branch);
        started["base"] = json!("main");
    }
    started
}

fn check_finished(id: &str, project: &str, tier: &str, sha: &str, summary: &str) -> Value {
    let mut check = event(id, "check.finished", project);
    check["tier"] = json!(tier);
    check["ok"] = json!(true);
    check["sha"] = json!(sha);
    check["summary"] = json!(summary);
    check
}

pub fn wanted(project: &str, ready: bool) -> Value {
    json!({ "project": project, "task": "TEN-301", "ready": ready })
}

const DECISION_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f43";
const DESCRIPTION: &str = "## Intent\n\nNo intent was recorded.\n\n## Decisions\n\n- keep the slot table\n\n## Proofs\n\nNo proof was recorded.\n\n## New words\n\nNo new words.\n\n## Review\n\nNo review was recorded.";
const CHECKS: &str =
    "## Checks\n\n### fast tier\n\nall 3 check(s) pass\n\n### full tier\n\nall 9 check(s) pass";

async fn post_decision(server: &TestServer, token: &Token, project: &str) {
    let mut decision = event(DECISION_ID, "decision.made", project);
    decision["text"] = json!("keep the slot table");
    assert_eq!(
        client::record_events(server, token, &json!([decision]))
            .await
            .status(),
        StatusCode::OK
    );
}

pub async fn task_with_checks(server: &TestServer, token: &Token, title: Option<&str>) -> String {
    server.github.add_workflow("ci.yml", PULL_REQUEST_WORKFLOW);
    task_with_checks_and_no_ci(server, token, title).await
}

pub async fn task_with_checks_and_no_ci(
    server: &TestServer,
    token: &Token,
    title: Option<&str>,
) -> String {
    let project = project_of(server, token).await;
    server.github.install(REPO);
    server.github.push_branch("TEN-301", HEAD);
    let events = json!([
        started(&project, title, Some("TEN-301")),
        check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass"),
        check_finished(FULL_ID, &project, "full", HEAD, "all 9 check(s) pass"),
    ]);
    assert_eq!(
        client::record_events(server, token, &events).await.status(),
        StatusCode::OK
    );
    project
}

async fn pr_opened_events(server: &TestServer, token: &Token, project: &str) -> Vec<Value> {
    let scope = TaskScope {
        token,
        project,
        task: "TEN-301",
    };
    stored_events_of_type(server, &scope, "pr.opened").await
}

fn pull_request_12(project: &str, draft: bool, ci: Option<&str>) -> Value {
    json!({
        "project": project,
        "task": "TEN-301",
        "number": 12,
        "url": "https://github.com/enojen/tenport/pull/12",
        "draft": draft,
        "state": "open",
        "head_sha": HEAD,
        "ci": ci,
        "merged": false,
        "merge_commit_sha": null,
        "head_in_base": null,
        "mergeable": null,
        "mergeable_state": null
    })
}

#[tokio::test]
async fn a_new_pull_request_is_a_draft_with_the_checks_in_its_body_and_writes_pr_opened() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, Some("Open the PR from Tenport")).await;
    post_decision(&server, &token, &project).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        pull_request_12(&project, true, Some("pending"))
    );
    assert_eq!(
        server.github.pull_writes(),
        vec![json!({
            "title": "Open the PR from Tenport",
            "body": format!("{DESCRIPTION}\n\n{CHECKS}"),
            "head": "TEN-301",
            "base": "main",
            "draft": true
        })]
    );
    let opened = pr_opened_events(&server, &token, &project).await;
    assert_eq!(opened.len(), 1);
    assert_eq!(opened[0]["number"], 12);
    assert_eq!(
        opened[0]["url"],
        "https://github.com/enojen/tenport/pull/12"
    );
    assert_eq!(opened[0]["draft"], true);
    assert_eq!(opened[0]["sha"], HEAD);
}

#[tokio::test]
async fn a_task_with_try_scenarios_and_a_try_run_has_the_section_try() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, Some("Open the PR from Tenport")).await;
    let mut written = event(
        "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f44",
        "try.written",
        &project,
    );
    written["scenarios"] = json!(["list the items"]);
    let mut finished = event(
        "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f45",
        "try.finished",
        &project,
    );
    finished["sha"] = json!(HEAD);
    finished["ok"] = json!(true);
    finished["errors"] = json!([]);
    assert_eq!(
        client::record_events(&server, &token, &json!([written, finished]))
            .await
            .status(),
        StatusCode::OK
    );

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    let body = server.github.pull(12)["body"].as_str().unwrap().to_owned();
    assert!(
        body.contains("## Try\n\nScenarios:\n- list the items\n\nTry run: green.\n\n## Review")
    );
}

#[tokio::test]
async fn a_second_call_updates_the_open_pull_request_and_writes_no_event() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, Some("Open the PR from Tenport")).await;
    client::open_pull_request(&server, &token, &wanted(&project, false)).await;
    post_decision(&server, &token, &project).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        pull_request_12(&project, true, Some("pending"))
    );
    let pull = server.github.pull(12);
    assert_eq!(pull["title"], "Open the PR from Tenport");
    assert_eq!(pull["body"], format!("{DESCRIPTION}\n\n{CHECKS}"));
    assert_eq!(server.github.pull_writes().len(), 2);
    assert_eq!(pr_opened_events(&server, &token, &project).await.len(), 1);
}

#[tokio::test]
async fn the_body_comes_from_the_records_of_the_task_and_not_from_a_sent_description() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    post_decision(&server, &token, &project).await;
    let mut old_client = wanted(&project, false);
    old_client["description"] = json!("Adds it.");

    let response = client::open_pull_request(&server, &token, &old_client).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        server.github.pull(12)["body"],
        format!("{DESCRIPTION}\n\n{CHECKS}")
    );
}

#[tokio::test]
async fn ready_marks_an_open_draft_ready() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, true)).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        pull_request_12(&project, false, Some("pending"))
    );
    assert_eq!(server.github.marked_ready(), vec!["PR_node_12".to_owned()]);
    let read = client::find_pull_request(&server, &token, "12", &[("project", &project)]).await;
    assert_eq!(read.json::<Value>().await.unwrap()["draft"], false);
    let events: Vec<Value> =
        client::list_task_events(&server, &token, "TEN-301", &[("project", &project)])
            .await
            .json()
            .await
            .unwrap();
    let ready: Vec<&Value> = events
        .iter()
        .filter(|event| event["type"] == "pr.changed" && event["draft"] == false)
        .collect();
    assert_eq!(ready.len(), 1);
    assert_eq!(ready[0]["number"], 12);
    assert_eq!(ready[0]["task"], "TEN-301");
}

#[tokio::test]
async fn the_answer_of_an_update_is_the_stored_pull_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks_and_no_ci(&server, &token, None).await;
    client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, true)).await;

    assert_eq!(response.status(), StatusCode::OK);
    let updated: Value = response.json().await.unwrap();
    assert_eq!(updated, pull_request_12(&project, false, Some("none")));
    let read = client::find_pull_request(&server, &token, "12", &[("project", &project)]).await;
    assert_eq!(read.json::<Value>().await.unwrap(), updated);
}

#[tokio::test]
async fn a_client_cannot_send_pr_changed() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut changed = event(STARTED_ID, "pr.changed", &project);
    changed["number"] = json!(12);
    changed["draft"] = json!(false);

    let response = client::record_events(&server, &token, &json!([changed])).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_new_pull_request_asked_ready_is_no_draft() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;

    let response = client::open_pull_request(&server, &token, &wanted(&project, true)).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(response.json::<Value>().await.unwrap()["draft"], false);
    assert!(server.github.marked_ready().is_empty());
}

#[tokio::test]
async fn checks_at_an_older_sha_are_stale() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    server.github.push_branch("TEN-301", OLD_HEAD);

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let detail = response.json::<Value>().await.unwrap()["detail"].clone();
    assert_eq!(
        detail,
        format!(
            "the checks are stale: the last check.finished of the fast tier is at {HEAD}, but the branch head on GitHub is {OLD_HEAD}"
        )
    );
    assert!(server.github.pull_writes().is_empty());
}

#[tokio::test]
async fn a_push_that_the_open_pull_request_does_not_show_yet_makes_the_checks_stale() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    client::open_pull_request(&server, &token, &wanted(&project, false)).await;
    let body = server.github.pull(12)["body"].clone();
    server
        .github
        .push_branch_before_the_pull_sees_it("TEN-301", NEW_HEAD);

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let detail = response.json::<Value>().await.unwrap()["detail"].clone();
    assert_eq!(
        detail,
        format!(
            "the checks are stale: the last check.finished of the fast tier is at {HEAD}, but the branch head on GitHub is {NEW_HEAD}"
        )
    );
    assert_eq!(server.github.pull_writes().len(), 1);
    assert_eq!(server.github.pull(12)["body"], body);
}

#[tokio::test]
async fn a_task_without_a_fast_check_has_stale_checks() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    server.github.install(REPO);
    server.github.push_branch("TEN-301", HEAD);
    assert_eq!(
        client::record_events(
            &server,
            &token,
            &json!([started(&project, None, Some("TEN-301"))])
        )
        .await
        .status(),
        StatusCode::OK
    );

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let detail = response.json::<Value>().await.unwrap()["detail"].clone();
    assert!(detail.as_str().unwrap().contains(HEAD), "{detail}");
}

#[tokio::test]
async fn a_task_without_a_branch_is_a_conflict() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    server.github.install(REPO);
    assert_eq!(
        client::record_events(&server, &token, &json!([started(&project, None, None)]))
            .await
            .status(),
        StatusCode::OK
    );

    let response = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let detail = response.json::<Value>().await.unwrap()["detail"].clone();
    assert_eq!(
        detail,
        "the task TEN-301 has no branch and base: send task.started with branch and base first"
    );
}

#[tokio::test]
async fn the_title_is_the_task_id_without_a_stored_title_or_a_tracker() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;

    client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(server.github.pull(12)["title"], "TEN-301");
}

#[tokio::test]
async fn a_member_lists_the_pull_requests_of_a_task_and_reads_one() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    let listed = client::list_pull_requests(
        &server,
        &token,
        &[("project", &project), ("task", "TEN-301")],
    )
    .await;
    assert_eq!(listed.status(), StatusCode::OK);
    assert_eq!(
        listed.json::<Value>().await.unwrap(),
        json!([pull_request_12(&project, true, Some("pending"))])
    );
    let one = client::find_pull_request(&server, &token, "12", &[("project", &project)]).await;
    assert_eq!(one.status(), StatusCode::OK);
    assert_eq!(
        one.json::<Value>().await.unwrap(),
        pull_request_12(&project, true, Some("pending"))
    );
    let missing = client::find_pull_request(&server, &token, "13", &[("project", &project)]).await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_pull_requests_of_a_task_come_newest_first_in_pages() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    for number in [12, 15, 20] {
        insert_pull_request(&server, &project, number).await;
    }

    let first = client::list_pull_requests(
        &server,
        &token,
        &[("project", &project), ("task", "TEN-301"), ("limit", "2")],
    )
    .await;
    let link = first.headers()["link"].to_str().unwrap().to_owned();
    assert_eq!(numbers_of(first).await, vec![20, 15]);
    assert_eq!(
        link,
        format!("</pull-requests?project={project}&task=TEN-301&limit=2&after=15>; rel=\"next\"")
    );
    let rest = client::list_pull_requests(
        &server,
        &token,
        &[
            ("project", &project),
            ("task", "TEN-301"),
            ("limit", "2"),
            ("after", "15"),
        ],
    )
    .await;
    assert_eq!(numbers_of(rest).await, vec![12]);
}

async fn numbers_of(response: Response) -> Vec<i64> {
    let listed: Vec<Value> = response.json().await.unwrap();
    listed
        .iter()
        .map(|item| item["number"].as_i64().unwrap())
        .collect()
}

async fn insert_pull_request(server: &TestServer, project: &str, number: i64) {
    sqlx::query(
        "insert into pull_requests (project_id, number, task_id, url, draft, state, opened_at, opened_by)
         values (?, ?, 'TEN-301', 'https://github.com/enojen/tenport/pull/1', 1, 'open', '2026-12-04T10:00:00Z', 'server')",
    )
    .bind(project)
    .bind(number)
    .execute(&server.db)
    .await
    .unwrap();
}

#[tokio::test]
async fn a_user_of_another_organization_is_forbidden() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ayse", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;

    let opened = client::open_pull_request(&server, &stranger, &wanted(&project, false)).await;
    let listed = client::list_pull_requests(
        &server,
        &stranger,
        &[("project", &project), ("task", "TEN-301")],
    )
    .await;
    let one = client::find_pull_request(&server, &stranger, "12", &[("project", &project)]).await;

    assert_eq!(opened.status(), StatusCode::FORBIDDEN);
    assert_eq!(listed.status(), StatusCode::FORBIDDEN);
    assert_eq!(one.status(), StatusCode::FORBIDDEN);
    assert!(server.github.pull_writes().is_empty());
}

#[tokio::test]
async fn an_open_pull_request_that_tenport_did_not_store_is_stored_at_the_next_call() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = task_with_checks(&server, &token, None).await;
    sqlx::query(
        "create trigger refuse_pr_opened before insert on events when new.type = 'pr.opened'
         begin select raise(abort, 'the disk is full'); end",
    )
    .execute(&server.db)
    .await
    .unwrap();
    let failed = client::open_pull_request(&server, &token, &wanted(&project, false)).await;
    assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
    sqlx::query("drop trigger refuse_pr_opened")
        .execute(&server.db)
        .await
        .unwrap();

    let again = client::open_pull_request(&server, &token, &wanted(&project, false)).await;

    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(pr_opened_events(&server, &token, &project).await.len(), 1);
}
