use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};

use crate::runs::{get, project_of};
use crate::server::TestServer;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

async fn post(server: &TestServer, token: &Token, path: &str, body: Value) -> Response {
    reqwest::Client::new()
        .post(server.url(path))
        .bearer_auth(token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

fn new_report(project: &str) -> Value {
    json!({
        "title": "tenbox check loses the output of a failed check",
        "why": "The agent cannot see why a check failed.",
        "what": "Keep the output of a failed check.",
        "done": "tenbox check shows the output.",
        "evidence": "$ tenbox check\nfailed: exit 1, no output",
        "labels": ["cli"],
        "repository": "tenbox",
        "project": project,
        "task": "TEN-301",
        "tenbox_sha": COMMIT,
        "from_agent": true
    })
}

async fn file_report(server: &TestServer, token: &Token, body: Value) -> String {
    let response = post(server, token, "/reports", body).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let report: Value = response.json().await.unwrap();
    report["id"].as_str().unwrap().to_owned()
}

async fn dismiss(server: &TestServer, token: &Token, report: &str) -> Response {
    let path = format!("/reports/{report}/dismiss");
    let reason = json!({ "reason": "The evidence shows a network error, not a bug" });
    post(server, token, &path, reason).await
}

async fn open_issue(server: &TestServer, token: &Token, report: &str) -> Response {
    let path = format!("/reports/{report}/issue");
    reqwest::Client::new()
        .post(server.url(&path))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
}

#[tokio::test]
async fn a_filed_report_waits_and_sends_nothing_to_github() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;

    let response = post(&server, &admin, "/reports", new_report(&project)).await;

    assert_eq!(response.status(), StatusCode::CREATED);
    let report: Value = response.json().await.unwrap();
    assert_eq!(report["state"], "new");
    assert_eq!(
        report["evidence"],
        "$ tenbox check\nfailed: exit 1, no output"
    );
    assert_eq!(report["project"], json!(project));
    assert_eq!(report["issue_url"], Value::Null);
    let read = get(
        &server,
        &admin,
        &format!("/reports/{}", report["id"].as_str().unwrap()),
    )
    .await;
    assert_eq!(read.json::<Value>().await.unwrap(), report);
    assert!(server.github.created_issues().is_empty());
    assert!(server.github.mints().is_empty());
}

#[tokio::test]
async fn a_report_with_empty_evidence_is_a_bad_request() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let mut body = new_report(&project_of(&server, &admin).await);
    body["evidence"] = json!("  \n ");

    let response = post(&server, &admin, "/reports", body).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn reports_are_listed_by_state() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let waiting = file_report(&server, &admin, new_report(&project)).await;
    let dismissed = file_report(&server, &admin, new_report(&project)).await;
    assert_eq!(
        dismiss(&server, &admin, &dismissed).await.status(),
        StatusCode::OK
    );

    let new: Vec<Value> = get(&server, &admin, "/reports?state=new")
        .await
        .json()
        .await
        .unwrap();
    let all: Vec<Value> = get(&server, &admin, "/reports").await.json().await.unwrap();

    let ids = |reports: &[Value]| -> Vec<String> {
        reports
            .iter()
            .map(|report| report["id"].as_str().unwrap().to_owned())
            .collect()
    };
    assert_eq!(ids(&new), vec![waiting.clone()]);
    assert_eq!(ids(&all), vec![waiting, dismissed]);
}

#[tokio::test]
async fn an_opened_report_is_an_issue_with_the_house_body_and_no_project() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    server.github.install("enojen/tenbox");
    let report = file_report(&server, &admin, new_report(&project)).await;

    let response = open_issue(&server, &admin, &report).await;

    assert_eq!(response.status(), StatusCode::OK);
    let opened: Value = response.json().await.unwrap();
    assert_eq!(opened["state"], "issue_opened");
    assert_eq!(opened["issue_number"], 101);
    assert_eq!(
        opened["issue_url"],
        "https://github.com/enojen/tenport/issues/101"
    );
    let body = format!(
        "**Why**\n\nThe agent cannot see why a check failed.\n\n\
         **What**\n\nKeep the output of a failed check.\n\n\
         **Done when**\n\ntenbox check shows the output.\n\n\
         **Evidence**\n\n$ tenbox check\nfailed: exit 1, no output\n\n\
         Found by task TEN-301 on tenbox {COMMIT}."
    );
    assert_eq!(
        server.github.created_issues(),
        vec![json!({
            "title": "tenbox check loses the output of a failed check",
            "body": body,
            "labels": ["bug", "cli", "agent"]
        })]
    );
    assert!(!body.contains(&project));
    assert_eq!(server.github.mints()[0]["repositories"], json!(["tenbox"]));
}

#[tokio::test]
async fn a_dismissed_report_keeps_its_reason_and_cannot_be_opened() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    server.github.install("enojen/tenbox");
    let report = file_report(
        &server,
        &admin,
        new_report(&project_of(&server, &admin).await),
    )
    .await;

    let response = dismiss(&server, &admin, &report).await;

    assert_eq!(response.status(), StatusCode::OK);
    let dismissed: Value = response.json().await.unwrap();
    assert_eq!(dismissed["state"], "dismissed");
    assert_eq!(
        dismissed["reason"],
        "The evidence shows a network error, not a bug"
    );
    let opened = open_issue(&server, &admin, &report).await;
    assert_eq!(opened.status(), StatusCode::CONFLICT);
    assert_eq!(
        dismiss(&server, &admin, &report).await.status(),
        StatusCode::CONFLICT
    );
    assert!(server.github.created_issues().is_empty());
}

#[tokio::test]
async fn a_dismissal_needs_a_reason() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let report = file_report(
        &server,
        &admin,
        new_report(&project_of(&server, &admin).await),
    )
    .await;

    let path = format!("/reports/{report}/dismiss");
    let response = post(&server, &admin, &path, json!({ "reason": " " })).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn only_an_admin_opens_or_dismisses_a_report() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let agent = server.add_user("Wegobi", "ali", Role::Member).await;
    server.github.install("enojen/tenbox");
    let project = project_of(&server, &admin).await;
    let report = file_report(&server, &agent, new_report(&project)).await;

    assert_eq!(
        open_issue(&server, &agent, &report).await.status(),
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        dismiss(&server, &agent, &report).await.status(),
        StatusCode::FORBIDDEN
    );
    assert!(server.github.created_issues().is_empty());
}

#[tokio::test]
async fn a_report_of_a_project_is_hidden_from_other_organizations() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ayse", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let report = file_report(&server, &admin, new_report(&project)).await;

    let read = get(&server, &stranger, &format!("/reports/{report}")).await;
    let filed = post(&server, &stranger, "/reports", new_report(&project)).await;

    assert_eq!(read.status(), StatusCode::NOT_FOUND);
    assert_eq!(filed.status(), StatusCode::FORBIDDEN);
    let listed: Vec<Value> = get(&server, &stranger, "/reports")
        .await
        .json()
        .await
        .unwrap();
    assert!(listed.is_empty());
}

#[tokio::test]
async fn a_report_without_a_project_is_seen_by_every_user() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let other = server.add_user("Other", "ayse", Role::Member).await;
    let mut body = new_report("unused");
    body.as_object_mut().unwrap().remove("project");
    let report = file_report(&server, &other, body).await;

    let read = get(&server, &admin, &format!("/reports/{report}")).await;

    assert_eq!(read.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_client_cannot_send_a_report_event() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let mut filed = new_report(&project_of(&server, &admin).await);
    filed["type"] = json!("report.filed");
    filed["id"] = json!("019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40");
    filed["at"] = json!("2026-12-05T10:00:00Z");

    let response = post(&server, &admin, "/events", json!([filed])).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let listed: Vec<Value> = get(&server, &admin, "/reports").await.json().await.unwrap();
    assert!(listed.is_empty());
}

#[tokio::test]
async fn a_report_opened_twice_at_the_same_time_is_one_issue() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    server.github.install("enojen/tenbox");
    let report = file_report(&server, &admin, new_report(&project)).await;

    let (first, second) = tokio::join!(
        open_issue(&server, &admin, &report),
        open_issue(&server, &admin, &report)
    );

    let mut statuses = [first.status(), second.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    assert_eq!(server.github.created_issues().len(), 1);
}
