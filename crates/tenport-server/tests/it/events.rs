use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::events::Event;

use crate::server::TestServer;

async fn add_project(server: &TestServer, token: &Token) -> String {
    let client = reqwest::Client::new();
    let me: Value = client
        .get(server.url("/me"))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let project: Value = client
        .post(server.url("/projects"))
        .bearer_auth(token.expose())
        .json(&json!({
            "organization": me["organizations"][0]["id"],
            "name": "Tenport",
            "repo": "enojen/tenport"
        }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    project["id"].as_str().unwrap().to_owned()
}

async fn post_events(server: &TestServer, token: &Token, body: Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(server.url("/events"))
        .bearer_auth(token.expose())
        .json(&body)
        .send()
        .await
        .unwrap()
}

fn task_started(id: &str, project: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-11-16T10:00:00Z",
        "type": "task.started",
        "project": project,
        "task": "TEN-1",
        "title": "Add projects",
        "url": "https://github.com/enojen/tenport/issues/7"
    })
}

const FIRST_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40";

#[tokio::test]
async fn events_are_stored_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let body = json!([task_started(FIRST_ID, &project)]);
    let first = post_events(&server, &token, body.clone()).await;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(
        first.json::<Value>().await.unwrap(),
        json!({ "stored": 1, "skipped": 0 })
    );
    let again: Value = post_events(&server, &token, body)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(again, json!({ "stored": 0, "skipped": 1 }));
}

#[tokio::test]
async fn the_same_id_with_other_content_is_a_conflict() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    post_events(&server, &token, json!([task_started(FIRST_ID, &project)])).await;
    let mut changed = task_started(FIRST_ID, &project);
    changed["title"] = json!("Another title");
    let response = post_events(&server, &token, json!([changed])).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "event-conflict");
}

#[tokio::test]
async fn a_second_start_of_an_open_task_is_refused() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    post_events(&server, &token, json!([task_started(FIRST_ID, &project)])).await;
    let second_id = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";
    let response = post_events(&server, &token, json!([task_started(second_id, &project)])).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "task-in-progress");
}

#[tokio::test]
async fn a_stranger_is_forbidden() {
    let server = TestServer::start().await;
    let owner = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ali", Role::Admin).await;
    let project = add_project(&server, &owner).await;
    let response = post_events(
        &server,
        &stranger,
        json!([task_started(FIRST_ID, &project)]),
    )
    .await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_unknown_type_is_a_bad_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut event = task_started(FIRST_ID, &project);
    event["type"] = json!("task.renamed");
    let response = post_events(&server, &token, json!([event])).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

const TASK_EVENT_TYPES_WITH_FIELDS: [&str; 18] = [
    "session.started",
    "session.stopped",
    "intent.written",
    "decision.made",
    "note.added",
    "check.finished",
    "proof.recorded",
    "review.finished",
    "try.written",
    "try.finished",
    "try.call_made",
    "try.command_run",
    "try.db_queried",
    "try.logs_read",
    "try.scenario_finished",
    "runtime.failed",
    "card.opened",
    "card.answered",
];

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn task_event_with_fields(id: &str, kind: &str, project: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-12-02T10:00:00Z",
        "type": kind,
        "project": project,
        "task": "TEN-1",
        "sha": SHA,
        "text": "any shape",
        "session": "s-1",
        "goal": "a goal",
        "behaviours": ["b"],
        "new_files": [],
        "behaviour": "b",
        "file": "f.rs",
        "test": "t",
        "failure": "f",
        "tier": "fast",
        "ok": true,
        "summary": "all 1 check(s) pass",
        "scenarios": [],
        "errors": [],
        "scenario": 1,
        "reason": "r",
        "items": [],
        "new_words": [],
        "findings": [],
        "question": "Which one?",
        "options": ["a", "b"],
        "card": "c-1",
        "answer": "a"
    })
}

fn event_id(n: usize) -> String {
    format!("019a8f2e-7c4b-7d21-9a3e-{n:012}")
}

async fn stored_body(server: &TestServer, id: &str) -> String {
    sqlx::query_scalar("select body from events where id = ?")
        .bind(id)
        .fetch_one(&server.db)
        .await
        .unwrap()
}

#[tokio::test]
async fn each_task_event_with_fields_is_stored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let events: Vec<Value> = TASK_EVENT_TYPES_WITH_FIELDS
        .iter()
        .enumerate()
        .map(|(n, kind)| task_event_with_fields(&event_id(n), kind, &project))
        .collect();
    let response = post_events(&server, &token, Value::Array(events)).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        response.json::<Value>().await.unwrap(),
        json!({ "stored": TASK_EVENT_TYPES_WITH_FIELDS.len(), "skipped": 0 })
    );
}

#[tokio::test]
async fn the_fields_of_an_event_are_stored_and_read_back_as_sent() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let event = task_event_with_fields(FIRST_ID, "card.opened", &project);
    let response = post_events(&server, &token, json!([event.clone()])).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = stored_body(&server, FIRST_ID).await;
    let mut expected = event;
    for sent_beside_the_body in ["id", "at"] {
        expected
            .as_object_mut()
            .unwrap()
            .remove(sent_beside_the_body);
    }
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), expected);
    assert_eq!(body.matches("\"type\"").count(), 1, "{body}");
    let read_back: Event = serde_json::from_str(&body).unwrap();
    assert_eq!(serde_json::to_string(&read_back).unwrap(), body);
}

#[tokio::test]
async fn the_same_event_with_the_same_fields_is_skipped() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let event = task_event_with_fields(FIRST_ID, "note.added", &project);
    post_events(&server, &token, json!([event.clone()])).await;
    let again: Value = post_events(&server, &token, json!([event]))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(again, json!({ "stored": 0, "skipped": 1 }));
}

#[tokio::test]
async fn a_task_event_without_a_sha_is_stored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut event = task_event_with_fields(FIRST_ID, "note.added", &project);
    event.as_object_mut().unwrap().remove("sha");
    let response = post_events(&server, &token, json!([event])).await;
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_wrong_shape_is_a_bad_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let event = task_event_with_fields(FIRST_ID, "decision.made", &project);
    let mut short_sha = event.clone();
    short_sha["sha"] = json!("4b825dc");
    let mut sha_not_text = event.clone();
    sha_not_text["sha"] = json!(42);
    let mut no_project = event.clone();
    no_project.as_object_mut().unwrap().remove("project");
    let mut no_task = event;
    no_task.as_object_mut().unwrap().remove("task");
    for wrong in [short_sha, sha_not_text, no_project, no_task] {
        let response = post_events(&server, &token, json!([wrong])).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{wrong}");
    }
}

fn check_finished(id: &str, project: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-12-04T10:00:00Z",
        "type": "check.finished",
        "project": project,
        "task": "TEN-1",
        "sha": SHA,
        "tier": "fast",
        "ok": false,
        "summary": "lint: failed with exit 1, log .tenbox/logs/lint.log",
        "checks": [{ "name": "lint", "command": "cargo clippy", "exit_code": 1, "rerun_exit_code": null, "timed_out": false, "duration_ms": 1200, "log": ".tenbox/logs/lint.log", "output": "" }]
    })
}

async fn events_of_ten_1(server: &TestServer, token: &Token, project: &str) -> Value {
    let response = reqwest::Client::new()
        .get(server.url(&format!("/tasks/TEN-1/events?project={project}")))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

#[tokio::test]
async fn a_check_finished_keeps_its_tier_ok_and_summary() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let response = post_events(&server, &token, json!([check_finished(FIRST_ID, &project)])).await;
    assert_eq!(response.status(), StatusCode::OK);

    let events = events_of_ten_1(&server, &token, &project).await;

    assert_eq!(events[0]["type"], "check.finished");
    assert_eq!(events[0]["tier"], "fast");
    assert_eq!(events[0]["ok"], false);
    assert_eq!(
        events[0]["summary"],
        "lint: failed with exit 1, log .tenbox/logs/lint.log"
    );
    assert_eq!(
        events[0]["checks"],
        json!([{ "name": "lint", "command": "cargo clippy", "exit_code": 1, "rerun_exit_code": null, "timed_out": false, "duration_ms": 1200, "log": ".tenbox/logs/lint.log", "output": "" }])
    );
}

#[tokio::test]
async fn a_check_finished_without_summary_and_checks_is_a_bad_request_and_stores_nothing() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut event = check_finished(FIRST_ID, &project);
    for field in ["summary", "checks"] {
        event.as_object_mut().unwrap().remove(field);
    }
    let response = post_events(&server, &token, json!([event])).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let body = response.text().await.unwrap();
    assert!(body.contains("check.finished"), "{body}");
    assert!(body.contains("summary"), "{body}");

    let events = events_of_ten_1(&server, &token, &project).await;

    assert_eq!(events, json!([]));
}

#[tokio::test]
async fn a_check_finished_keeps_its_output() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut event = check_finished(FIRST_ID, &project);
    event["output"] = json!("error: test failed\nassertion left == right");
    let response = post_events(&server, &token, json!([event])).await;
    assert_eq!(response.status(), StatusCode::OK);

    let events = events_of_ten_1(&server, &token, &project).await;

    assert_eq!(
        events[0]["output"],
        "error: test failed\nassertion left == right"
    );
}

#[tokio::test]
async fn a_check_finished_without_output_comes_back_without_it() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let response = post_events(&server, &token, json!([check_finished(FIRST_ID, &project)])).await;
    assert_eq!(response.status(), StatusCode::OK);

    let events = events_of_ten_1(&server, &token, &project).await;

    assert!(events[0].get("output").is_none(), "{}", events[0]);
}

#[tokio::test]
async fn a_check_finished_with_an_output_over_64_kb_is_a_bad_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut at_the_limit = check_finished(FIRST_ID, &project);
    at_the_limit["output"] = json!("a".repeat(65536));
    let mut over_the_limit = check_finished("019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41", &project);
    over_the_limit["output"] = json!("a".repeat(65537));

    let accepted = post_events(&server, &token, json!([at_the_limit])).await;
    let refused = post_events(&server, &token, json!([over_the_limit])).await;

    assert_eq!(accepted.status(), StatusCode::OK);
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let body = refused.text().await.unwrap();
    assert!(body.contains("check.finished"), "{body}");
    assert!(body.contains("65536"), "{body}");
}

#[tokio::test]
async fn a_check_finished_with_a_wrong_tier_or_ok_is_a_bad_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut slow = check_finished(FIRST_ID, &project);
    slow["tier"] = json!("slow");
    let mut ok_as_text = check_finished(FIRST_ID, &project);
    ok_as_text["ok"] = json!("yes");
    for wrong in [slow, ok_as_text] {
        let response = post_events(&server, &token, json!([wrong])).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{wrong}");
    }
}

const SECOND_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";

async fn follow_ten_1(server: &TestServer, token: &Token, query: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(server.url(&format!("/tasks/TEN-1/events?follow=true&{query}")))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
}

async fn read_until(response: &mut reqwest::Response, wanted: &str) -> String {
    let mut text = String::new();
    let read = async {
        while !text.contains(wanted) {
            let chunk = response.chunk().await.unwrap().unwrap();
            text.push_str(std::str::from_utf8(&chunk).unwrap());
        }
    };
    tokio::time::timeout(std::time::Duration::from_secs(10), read)
        .await
        .unwrap_or_else(|_| panic!("no {wanted:?} in the stream"));
    text
}

#[tokio::test]
async fn a_followed_event_list_sends_the_stored_events_then_each_new_one_over_sse() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    post_events(&server, &token, json!([check_finished(FIRST_ID, &project)])).await;

    let mut stream = follow_ten_1(&server, &token, &format!("project={project}")).await;

    assert_eq!(stream.status(), StatusCode::OK);
    assert_eq!(stream.headers()["content-type"], "text/event-stream");
    let first = read_until(&mut stream, "\n\n").await;
    assert!(first.starts_with("id: 1\ndata: {"), "{first}");
    assert!(first.contains(&format!("\"id\":\"{FIRST_ID}\"")), "{first}");
    post_events(
        &server,
        &token,
        json!([check_finished(SECOND_ID, &project)]),
    )
    .await;
    let second = read_until(&mut stream, SECOND_ID).await;
    assert!(second.contains("id: 2\ndata: {"), "{second}");
}

#[tokio::test]
async fn a_followed_event_list_starts_after_the_given_position() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let both = json!([
        check_finished(FIRST_ID, &project),
        check_finished(SECOND_ID, &project)
    ]);
    post_events(&server, &token, both).await;

    let mut stream = follow_ten_1(&server, &token, &format!("project={project}&after=1")).await;

    let first = read_until(&mut stream, "\n\n").await;
    assert!(first.starts_with("id: 2\n"), "{first}");
    assert!(!first.contains(FIRST_ID), "{first}");
}

#[tokio::test]
async fn a_followed_event_list_of_a_project_the_user_is_not_in_is_forbidden() {
    let server = TestServer::start().await;
    let owner = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &owner).await;
    let other = server.add_user("Other", "someone", Role::Admin).await;

    let response = follow_ten_1(&server, &other, &format!("project={project}")).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn an_event_that_the_task_state_cannot_read_is_a_bad_request_naming_the_field() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let cases = [
        ("check.finished", "sha", "sha"),
        ("check.finished", "tier", "tier"),
        ("review.finished", "items", "items"),
        ("review.finished", "findings", "findings"),
        ("session.started", "session", "session"),
        ("intent.written", "goal", "goal"),
        ("decision.made", "text", "text"),
        ("proof.recorded", "failure", "failure"),
        ("try.finished", "errors", "errors"),
        ("try.scenario_finished", "scenario", "scenario"),
        ("runtime.failed", "reason", "reason"),
        ("card.opened", "question", "question"),
        ("card.answered", "answer", "answer"),
    ];
    for (kind, removed, named) in cases {
        let mut event = task_event_with_fields(FIRST_ID, kind, &project);
        event.as_object_mut().unwrap().remove(removed);
        let response = post_events(&server, &token, json!([event])).await;
        assert_eq!(
            response.status(),
            StatusCode::BAD_REQUEST,
            "{kind} {removed}"
        );
        let body = response.text().await.unwrap();
        assert!(body.contains(kind), "{body}");
        assert!(body.contains(named), "{body}");
    }
    assert_eq!(events_of_ten_1(&server, &token, &project).await, json!([]));
}

#[tokio::test]
async fn a_try_written_with_no_record_is_a_bad_request() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut event = task_event_with_fields(FIRST_ID, "try.written", &project);
    event.as_object_mut().unwrap().remove("scenarios");
    let response = post_events(&server, &token, json!([event])).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_review_finished_with_a_message_and_a_check_finished_with_checks_are_stored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = add_project(&server, &token).await;
    let mut review = task_event_with_fields(FIRST_ID, "review.finished", &project);
    for field in ["items", "new_words", "findings"] {
        review.as_object_mut().unwrap().remove(field);
    }
    review["message"] = json!("no problems");
    let mut check = check_finished(SECOND_ID, &project);
    for field in ["ok", "summary"] {
        check.as_object_mut().unwrap().remove(field);
    }
    let response = post_events(&server, &token, json!([review, check])).await;
    assert_eq!(response.status(), StatusCode::OK);
}
