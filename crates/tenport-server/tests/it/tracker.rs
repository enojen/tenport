use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};

use crate::client;
use crate::runs::{get, project_of};
use crate::server::TestServer;

const CLICKUP_KEY: &str = "pk_not_a_real_key";

async fn put(server: &TestServer, token: &Token, path: &str, body: Value) -> Response {
    reqwest::Client::new()
        .put(server.url(path))
        .bearer_auth(token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

async fn delete(server: &TestServer, token: &Token, path: &str) -> Response {
    reqwest::Client::new()
        .delete(server.url(path))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
}

fn clickup_tracker() -> Value {
    json!({
        "kind": "clickup",
        "statuses": { "queued": "to do", "in_progress": "in progress", "done": "complete" },
        "list": "901234567",
        "parent": null
    })
}

pub(crate) async fn with_clickup_tracker(server: &TestServer, token: &Token) -> String {
    let project = project_of(server, token).await;
    assert_eq!(
        client::write_tracker(server, token, &project, &clickup_tracker())
            .await
            .status(),
        StatusCode::OK
    );
    let written = client::write_secret(
        server,
        token,
        &project,
        "tracker_api_key",
        &json!({ "value": CLICKUP_KEY }),
    )
    .await;
    assert_eq!(written.status(), StatusCode::OK);
    project
}

async fn with_github_tracker(server: &TestServer, token: &Token) -> String {
    let project = project_of(server, token).await;
    let body = json!({ "kind": "github", "statuses": { "done": "closed" } });
    let written = put(server, token, &format!("/projects/{project}/tracker"), body).await;
    assert_eq!(written.status(), StatusCode::OK);
    project
}

#[tokio::test]
async fn an_admin_sets_the_tracker_and_a_member_reads_it() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let member = server.add_user("Wegobi", "ali", Role::Member).await;
    let project = project_of(&server, &admin).await;
    let path = format!("/projects/{project}/tracker");
    let written = put(&server, &admin, &path, clickup_tracker()).await;
    assert_eq!(written.status(), StatusCode::OK);
    let read = get(&server, &member, &path).await;
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(read.json::<Value>().await.unwrap(), clickup_tracker());
}

#[tokio::test]
async fn a_member_cannot_set_the_tracker() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let member = server.add_user("Wegobi", "ali", Role::Member).await;
    let project = project_of(&server, &admin).await;
    let path = format!("/projects/{project}/tracker");
    let written = put(&server, &member, &path, clickup_tracker()).await;
    assert_eq!(written.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        get(&server, &admin, &path).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_github_tracker_has_open_and_closed_only() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let path = format!("/projects/{project}/tracker");
    for body in [
        json!({ "kind": "github", "statuses": { "done": "complete" } }),
        json!({ "kind": "github", "list": "901234567" }),
        json!({ "kind": "linear" }),
    ] {
        let written = put(&server, &admin, &path, body.clone()).await;
        assert_eq!(written.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    let closed = json!({ "kind": "github", "statuses": { "done": "Closed" } });
    assert_eq!(
        put(&server, &admin, &path, closed).await.status(),
        StatusCode::OK
    );
}

#[tokio::test]
async fn a_deleted_tracker_is_gone() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    let path = format!("/projects/{project}/tracker");
    assert_eq!(
        client::delete_tracker(&server, &admin, &project)
            .await
            .status(),
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        get(&server, &admin, &path).await.status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        delete(&server, &admin, &path).await.status(),
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn a_clickup_task_is_read_with_its_comments_oldest_first() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server.clickup.add_task(
        "86c1abcde",
        json!({
            "id": "86c1abcde",
            "name": "Add the tracker",
            "markdown_description": "**Why**\n\nTenbox needs it.",
            "url": "https://app.clickup.com/t/86c1abcde",
            "status": { "status": "to do" },
            "list": { "id": "901234567" }
        }),
        vec![
            json!({ "comment_text": "second", "user": { "username": "ali" }, "date": "1764669600000" }),
            json!({ "comment_text": "first", "user": { "username": "enojen" }, "date": "1764666000000" }),
        ],
    );
    let read = get(
        &server,
        &admin,
        &format!("/tasks/86c1abcde?project={project}"),
    )
    .await;
    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(
        read.json::<Value>().await.unwrap(),
        json!({
            "id": "86c1abcde",
            "title": "Add the tracker",
            "description": "**Why**\n\nTenbox needs it.",
            "url": "https://app.clickup.com/t/86c1abcde",
            "runs_on": "local",
            "base": null,
            "in_progress": false,
            "comments": [
                { "author": "enojen", "date": "2025-12-02T09:00:00Z", "body": "first" },
                { "author": "ali", "date": "2025-12-02T10:00:00Z", "body": "second" }
            ]
        })
    );
    assert!(
        server
            .clickup
            .authorizations()
            .iter()
            .all(|authorization| authorization == CLICKUP_KEY)
    );
}

#[tokio::test]
async fn a_clickup_task_the_tracker_lacks_is_not_found() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    let read = get(
        &server,
        &admin,
        &format!("/tasks/86c1zzzzz?project={project}"),
    )
    .await;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_clickup_tracker_without_a_key_is_a_conflict() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let path = format!("/projects/{project}/tracker");
    put(&server, &admin, &path, clickup_tracker()).await;
    let read = get(
        &server,
        &admin,
        &format!("/tasks/86c1abcde?project={project}"),
    )
    .await;
    assert_eq!(read.status(), StatusCode::CONFLICT);
    let problem: Value = read.json().await.unwrap();
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains("tracker_api_key"),
        "{problem}"
    );
}

#[tokio::test]
async fn a_project_without_a_tracker_has_no_task_to_read() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let read = get(&server, &admin, &format!("/tasks/7?project={project}")).await;
    assert_eq!(read.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_github_issue_is_read_with_all_its_comments() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    let comments: Vec<Value> = (1..=101)
        .map(|n| {
            json!({
                "user": { "login": "enojen" },
                "created_at": "2026-12-02T09:00:00Z",
                "body": format!("comment {n}")
            })
        })
        .collect();
    server.github.add_issue(
        7,
        json!({
            "number": 7,
            "title": "Add the tracker",
            "body": null,
            "html_url": "https://github.com/enojen/tenport/issues/7",
            "state": "open"
        }),
        comments,
    );
    let read = get(&server, &admin, &format!("/tasks/7?project={project}")).await;
    assert_eq!(read.status(), StatusCode::OK);
    let task: Value = read.json().await.unwrap();
    assert_eq!(task["id"], "7");
    assert_eq!(task["title"], "Add the tracker");
    assert_eq!(task["description"], Value::Null);
    assert_eq!(task["url"], "https://github.com/enojen/tenport/issues/7");
    let comments = task["comments"].as_array().unwrap();
    assert_eq!(comments.len(), 101);
    assert_eq!(comments[0]["body"], "comment 1");
    assert_eq!(comments[100]["body"], "comment 101");
    assert_eq!(comments[0]["author"], "enojen");
}

#[tokio::test]
async fn a_github_task_id_is_an_issue_number() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    let read = get(
        &server,
        &admin,
        &format!("/tasks/TEN-301?project={project}"),
    )
    .await;
    assert_eq!(read.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_github_tracker_needs_the_github_app_on_the_repository() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    let read = get(&server, &admin, &format!("/tasks/7?project={project}")).await;
    assert_eq!(read.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn only_a_member_reads_a_task() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ayse", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    let read = get(&server, &stranger, &format!("/tasks/7?project={project}")).await;
    assert_eq!(read.status(), StatusCode::FORBIDDEN);
}

const STARTED_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40";
const CLOSED_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";

async fn post_event(
    server: &TestServer,
    token: &Token,
    id: &str,
    kind: &str,
    project: &str,
    task: &str,
) {
    let body = json!([{ "id": id, "at": now(), "type": kind, "project": project, "task": task }]);
    let response = reqwest::Client::new()
        .post(server.url("/events"))
        .bearer_auth(token.expose())
        .json(&body)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

fn now() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap()
}

async fn status_change_results(server: &TestServer) -> Vec<Value> {
    let bodies: Vec<String> = sqlx::query_scalar(
        "select body from events where type = 'task.tracker_status_changed' order by rowid",
    )
    .fetch_all(&server.db)
    .await
    .unwrap();
    bodies
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect()
}

async fn waiting_changes(server: &TestServer) -> i64 {
    sqlx::query_scalar("select count(*) from tracker_status_changes")
        .fetch_one(&server.db)
        .await
        .unwrap()
}

async fn results_after_sending(server: &TestServer, expected: usize) -> Vec<Value> {
    for _ in 0..100 {
        let results = status_change_results(server).await;
        if results.len() >= expected {
            return results;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no tracker status change was recorded");
}

async fn wait_for_two_more_failures(server: &TestServer) {
    let target = server.clickup.failures_served() + 2;
    for _ in 0..100 {
        if server.clickup.failures_served() >= target {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("the sender did not try the closed status change twice");
}

fn clickup_task_in_list() -> Value {
    json!({
        "id": "86c1abcde",
        "name": "Add the tracker",
        "markdown_description": null,
        "url": "https://app.clickup.com/t/86c1abcde",
        "status": { "status": "to do" },
        "list": { "id": "901234567" }
    })
}

#[tokio::test]
async fn a_started_task_moves_to_in_progress_in_clickup() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server
        .clickup
        .add_task("86c1abcde", clickup_task_in_list(), vec![]);
    server
        .clickup
        .add_list("901234567", &["to do", "In Progress", "complete"]);
    post_event(
        &server,
        &admin,
        STARTED_ID,
        "task.started",
        &project,
        "86c1abcde",
    )
    .await;
    let results = results_after_sending(&server, 1).await;
    assert_eq!(results[0]["event"], STARTED_ID);
    assert_eq!(results[0]["status"], "in_progress");
    assert_eq!(results[0]["result"], "In Progress");
    assert_eq!(
        server.clickup.status_changes(),
        vec![("86c1abcde".to_owned(), "In Progress".to_owned())]
    );
    assert_eq!(waiting_changes(&server).await, 0);
}

#[tokio::test]
async fn a_tracker_that_answers_503_is_asked_again() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server
        .clickup
        .add_task("86c1abcde", clickup_task_in_list(), vec![]);
    server
        .clickup
        .add_list("901234567", &["to do", "in progress", "complete"]);
    server.clickup.fail_next(2);
    post_event(
        &server,
        &admin,
        STARTED_ID,
        "task.started",
        &project,
        "86c1abcde",
    )
    .await;
    let results = results_after_sending(&server, 1).await;
    assert_eq!(results[0]["result"], "in progress");
    assert_eq!(waiting_changes(&server).await, 0);
}

#[tokio::test]
async fn a_status_the_list_lacks_fails_at_once() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server
        .clickup
        .add_task("86c1abcde", clickup_task_in_list(), vec![]);
    server
        .clickup
        .add_list("901234567", &["to do", "doing", "complete"]);
    post_event(
        &server,
        &admin,
        STARTED_ID,
        "task.started",
        &project,
        "86c1abcde",
    )
    .await;
    let results = results_after_sending(&server, 1).await;
    assert_eq!(
        results[0]["result"],
        "failed: the list has no status in progress; its statuses are: to do, doing, complete"
    );
    assert!(server.clickup.status_changes().is_empty());
    assert_eq!(waiting_changes(&server).await, 0);
}

#[tokio::test]
async fn only_the_last_status_is_sent() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server
        .clickup
        .add_task("86c1abcde", clickup_task_in_list(), vec![]);
    server
        .clickup
        .add_list("901234567", &["to do", "in progress", "complete"]);
    server.clickup.fail_next(usize::MAX);
    post_event(
        &server,
        &admin,
        STARTED_ID,
        "task.started",
        &project,
        "86c1abcde",
    )
    .await;
    post_event(
        &server,
        &admin,
        CLOSED_ID,
        "task.closed",
        &project,
        "86c1abcde",
    )
    .await;
    wait_for_two_more_failures(&server).await;
    server.clickup.fail_next(0);
    let results = results_after_sending(&server, 1).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["event"], CLOSED_ID);
    assert_eq!(results[0]["result"], "complete");
    assert_eq!(
        server.clickup.status_changes(),
        vec![("86c1abcde".to_owned(), "complete".to_owned())]
    );
}

#[tokio::test]
async fn a_closed_task_closes_its_github_issue() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    server.github.add_issue(
        7,
        json!({ "number": 7, "title": "Add", "body": null,
                "html_url": "https://github.com/enojen/tenport/issues/7", "state": "open" }),
        vec![],
    );
    post_event(&server, &admin, STARTED_ID, "task.started", &project, "7").await;
    post_event(&server, &admin, CLOSED_ID, "task.closed", &project, "7").await;
    let results = results_after_sending(&server, 1).await;
    assert_eq!(results[0]["result"], "closed");
    assert_eq!(server.github.issue(7)["state"], "closed");
}

pub(crate) async fn post_task(
    server: &TestServer,
    token: &Token,
    project: &str,
    body: Value,
) -> Response {
    reqwest::Client::new()
        .post(server.url(&format!("/tasks?project={project}")))
        .bearer_auth(token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

fn new_task(from_agent: bool) -> Value {
    json!({
        "title": "Read a task through Tenport",
        "description": "**Why**\n\nTenbox needs it.",
        "labels": ["tenport"],
        "from_agent": from_agent
    })
}

#[tokio::test]
async fn a_member_writes_a_clickup_task_in_the_list_with_the_agent_tag() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let member = server.add_user("Wegobi", "ali", Role::Member).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server.clickup.add_list("901234567", &["to do"]);
    let response = post_task(&server, &member, &project, new_task(true)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({ "id": "86c1new1", "url": "https://app.clickup.com/t/86c1new1" })
    );
    assert_eq!(
        server.clickup.created(),
        vec![(
            "901234567".to_owned(),
            json!({
                "name": "Read a task through Tenport",
                "markdown_description": "**Why**\n\nTenbox needs it.",
                "tags": ["tenport", "agent"]
            })
        )]
    );
}

#[tokio::test]
async fn a_clickup_task_with_a_parent_goes_to_the_parents_list() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    let tracker = json!({ "kind": "clickup", "parent": "86c1abcde", "list": "111" });
    put(
        &server,
        &admin,
        &format!("/projects/{project}/tracker"),
        tracker,
    )
    .await;
    server
        .clickup
        .add_task("86c1abcde", clickup_task_in_list(), vec![]);
    server.clickup.add_list("901234567", &["to do"]);
    let response = post_task(&server, &admin, &project, new_task(false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = server.clickup.created();
    assert_eq!(created[0].0, "901234567");
    assert_eq!(created[0].1["parent"], "86c1abcde");
    assert_eq!(created[0].1["tags"], json!(["tenport"]));
}

#[tokio::test]
async fn a_clickup_tracker_without_list_or_parent_writes_no_task() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    put(
        &server,
        &admin,
        &format!("/projects/{project}/tracker"),
        json!({ "kind": "clickup" }),
    )
    .await;
    let response = post_task(&server, &admin, &project, new_task(false)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert!(
        problem["detail"].as_str().unwrap().contains("list"),
        "{problem}"
    );
}

#[tokio::test]
async fn a_github_issue_is_written_after_its_missing_labels() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    server.github.add_label("tenport");
    let response = post_task(&server, &admin, &project, new_task(true)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({ "id": "101", "url": "https://github.com/enojen/tenport/issues/101" })
    );
    assert_eq!(server.github.created_labels(), vec!["agent".to_owned()]);
    assert_eq!(
        server.github.created_issues(),
        vec![json!({
            "title": "Read a task through Tenport",
            "body": "**Why**\n\nTenbox needs it.",
            "labels": ["tenport", "agent"]
        })]
    );
}

#[tokio::test]
async fn a_label_the_app_may_not_make_is_a_bad_gateway() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    server.github.forbid_labels();
    let response = post_task(&server, &admin, &project, new_task(true)).await;
    assert_eq!(response.status(), StatusCode::BAD_GATEWAY);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "bad-gateway");
    assert!(server.github.created_issues().is_empty());
}

#[tokio::test]
async fn a_github_rate_limit_is_unavailable_with_the_seconds_github_asks_to_wait() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    server.github.rate_limit_labels(37);
    let response = post_task(&server, &admin, &project, new_task(true)).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(response.headers()["retry-after"], "37");
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "github-rate-limited");
    assert!(server.github.created_issues().is_empty());
}

#[tokio::test]
async fn two_new_github_tasks_use_one_token_of_the_repository() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    let first = post_task(&server, &admin, &project, new_task(false)).await;
    let second = post_task(&server, &admin, &project, new_task(false)).await;
    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(second.status(), StatusCode::CREATED);
    assert_eq!(server.github.mints().len(), 1);
}

#[tokio::test]
async fn a_new_task_needs_a_member_and_valid_labels() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ayse", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    let forbidden = post_task(&server, &stranger, &project, new_task(false)).await;
    assert_eq!(forbidden.status(), StatusCode::FORBIDDEN);
    let bad = json!({ "title": "x", "description": "", "labels": ["a".repeat(51)] });
    let refused = post_task(&server, &admin, &project, bad).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_github_task_that_was_written_can_be_read_back() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    server.github.add_label("tenport");
    let written: Value = post_task(&server, &admin, &project, new_task(true))
        .await
        .json()
        .await
        .unwrap();
    let id = written["id"].as_str().unwrap();
    let read = get(&server, &admin, &format!("/tasks/{id}?project={project}")).await;
    assert_eq!(read.status(), StatusCode::OK);
    let task: Value = read.json().await.unwrap();
    assert_eq!(task["title"], "Read a task through Tenport");
    assert_eq!(task["description"], "**Why**\n\nTenbox needs it.");
    assert_eq!(task["url"], written["url"]);
}

#[tokio::test]
async fn a_github_task_that_was_never_written_is_not_found() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_github_tracker(&server, &admin).await;
    server.github.install("enojen/tenport");
    let read = get(&server, &admin, &format!("/tasks/999999?project={project}")).await;
    assert_eq!(read.status(), StatusCode::NOT_FOUND);
}
