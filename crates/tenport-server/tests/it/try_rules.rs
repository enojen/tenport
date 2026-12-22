use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};

use crate::client;
use crate::runs::project_of;
use crate::server::TestServer;
use crate::stored_events::{TaskScope, stored_events};
use crate::tasks::write_gate_passed;

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn event_id(n: usize) -> String {
    format!("019a8f2e-7c4b-7d21-9a3e-{n:012}")
}

fn task_event(n: usize, kind: &str, project: &str, fields: Value) -> Value {
    let mut event = json!({
        "id": event_id(n),
        "at": "2026-12-09T10:00:00Z",
        "type": kind,
        "project": project,
        "task": "TEN-301"
    });
    event
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    event
}

fn scenarios_written(n: usize, project: &str) -> Value {
    task_event(
        n,
        "try.written",
        project,
        json!({ "scenarios": ["list the items", "add an item"] }),
    )
}

fn call_made(n: usize, project: &str, scenario: i64, logs: &[&str]) -> Value {
    task_event(
        n,
        "try.call_made",
        project,
        json!({
            "sha": SHA, "method": "GET", "path": "/items", "body": null, "status": 200,
            "answer": "[]", "started_at": format!("2026-12-09T10:00:{n:02}Z"), "duration_ms": 3,
            "scenario": scenario, "request_id": format!("r{n}"), "logs": logs
        }),
    )
}

fn command_run(n: usize, project: &str, scenario: i64) -> Value {
    task_event(
        n,
        "try.command_run",
        project,
        json!({
            "sha": SHA, "command": "kubectl diff -f app.yaml", "exit_code": 0,
            "output": "no diff", "truncated": false,
            "started_at": format!("2026-12-09T10:00:{n:02}Z"), "duration_ms": 120,
            "scenario": scenario
        }),
    )
}

fn scenario_finished(n: usize, project: &str, scenario: i64) -> Value {
    task_event(
        n,
        "try.scenario_finished",
        project,
        json!({ "sha": SHA, "scenario": scenario, "text": "t", "ok": true, "errors": [] }),
    )
}

fn try_finished(n: usize, project: &str) -> Value {
    task_event(
        n,
        "try.finished",
        project,
        json!({ "sha": SHA, "ok": true, "errors": [] }),
    )
}

async fn send(server: &TestServer, token: &Token, events: Vec<Value>) -> Response {
    client::record_events(server, token, &Value::Array(events)).await
}

async fn event_types(server: &TestServer, token: &Token, project: &str) -> Vec<String> {
    let scope = TaskScope {
        token,
        project,
        task: "TEN-301",
    };
    let events = stored_events(server, &scope).await;
    let types = events.iter().map(|event| event["type"].as_str().unwrap());
    types
        .filter(|kind| kind.starts_with("try."))
        .map(str::to_owned)
        .collect()
}

async fn refused(response: Response, code: &str) -> Value {
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], json!(code));
    problem
}

async fn folded_state(server: &TestServer, token: &Token, project: &str) -> Value {
    let query = [
        ("project", project),
        ("head", SHA),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(server, token, "TEN-301", &query).await;
    let folded: Value = response.json().await.unwrap();
    folded["state"].clone()
}

#[tokio::test]
async fn a_scenario_report_without_a_record_of_its_scenario_is_refused_and_not_stored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let written = send(&server, &token, vec![scenarios_written(1, &project)]).await;
    assert_eq!(written.status(), StatusCode::OK);
    write_gate_passed(&server, &project, SHA).await;
    let before = vec![call_made(3, &project, 2, &[])];
    assert_eq!(send(&server, &token, before).await.status(), StatusCode::OK);

    let response = send(&server, &token, vec![scenario_finished(4, &project, 1)]).await;

    let problem = refused(response, "scenario-without-records").await;
    assert_eq!(problem["scenario"], json!(1));
    assert_eq!(
        problem["detail"],
        json!(
            "scenario 1 of TEN-301 has no call, query or log read of its own since the last gate.passed"
        )
    );
    assert_eq!(
        event_types(&server, &token, &project).await,
        ["try.written", "try.call_made"]
    );
}

#[tokio::test]
async fn a_try_run_without_a_report_of_each_scenario_at_its_sha_is_refused() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let written = send(&server, &token, vec![scenarios_written(1, &project)]).await;
    assert_eq!(written.status(), StatusCode::OK);
    write_gate_passed(&server, &project, SHA).await;
    let before = vec![
        call_made(3, &project, 1, &[]),
        scenario_finished(4, &project, 1),
    ];
    assert_eq!(send(&server, &token, before).await.status(), StatusCode::OK);

    let response = send(&server, &token, vec![try_finished(5, &project)]).await;

    let problem = refused(response, "unreported-scenarios").await;
    assert_eq!(problem["scenarios"], json!([2]));
    assert_eq!(
        problem["detail"],
        json!(format!("scenario 2 of TEN-301 has no report at {SHA}"))
    );
}

#[tokio::test]
async fn a_second_try_run_for_one_sha_is_refused_and_the_same_event_again_is_skipped() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    write_gate_passed(&server, &project, SHA).await;
    let first = vec![try_finished(2, &project)];
    assert_eq!(send(&server, &token, first).await.status(), StatusCode::OK);

    let again = send(&server, &token, vec![try_finished(2, &project)]).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(
        again.json::<Value>().await.unwrap(),
        json!({ "stored": 0, "skipped": 1 })
    );

    let second = send(&server, &token, vec![try_finished(3, &project)]).await;
    let problem = refused(second, "try-finished").await;
    assert_eq!(
        problem["detail"],
        json!(format!(
            "TEN-301 has a Try run at {SHA} for its last Try record already; write a new Try record or make a new commit"
        ))
    );
}

#[tokio::test]
async fn the_rules_read_the_events_before_them_in_one_request_and_the_state_takes_the_error_lines()
{
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let error_line = r#"{"level":"ERROR","fields":{"message":"boom"}}"#;
    let written = send(&server, &token, vec![scenarios_written(1, &project)]).await;
    assert_eq!(written.status(), StatusCode::OK);
    write_gate_passed(&server, &project, SHA).await;
    let events = vec![
        call_made(3, &project, 1, &[error_line]),
        scenario_finished(4, &project, 1),
        call_made(5, &project, 2, &[]),
        scenario_finished(6, &project, 2),
        try_finished(7, &project),
    ];

    let response = send(&server, &token, events).await;

    assert_eq!(response.status(), StatusCode::OK);
    let state = folded_state(&server, &token, &project).await;
    assert_eq!(
        state["try_runs"],
        json!([{
            "sha": SHA,
            "ok": false,
            "errors": ["scenario 1 (list the items): log ERROR in GET /items: boom"],
            "warnings": []
        }])
    );
    write_gate_passed(&server, &project, SHA).await;

    let report_before_its_call = vec![
        scenario_finished(9, &project, 1),
        call_made(10, &project, 1, &[]),
    ];
    let response = send(&server, &token, report_before_its_call).await;

    refused(response, "scenario-without-records").await;
}

async fn step_of(server: &TestServer, token: &Token, project: &str) -> Value {
    let query = [
        ("project", project),
        ("head", SHA),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(server, token, "TEN-301", &query).await;
    let folded: Value = response.json().await.unwrap();
    folded["step"].clone()
}

#[tokio::test]
async fn a_try_record_after_a_finished_try_run_opens_a_new_try_run_at_the_same_sha() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let written = send(&server, &token, vec![scenarios_written(1, &project)]).await;
    assert_eq!(written.status(), StatusCode::OK);
    write_gate_passed(&server, &project, SHA).await;
    let full_check = json!({ "sha": SHA, "tier": "full", "ok": true, "summary": "s" });
    let failed_run = task_event(
        9,
        "try.finished",
        &project,
        json!({ "sha": SHA, "ok": false, "errors": ["the scenario was vague"] }),
    );
    let first = vec![
        task_event(4, "check.finished", &project, full_check),
        call_made(5, &project, 1, &[]),
        scenario_finished(6, &project, 1),
        call_made(7, &project, 2, &[]),
        scenario_finished(8, &project, 2),
        failed_run,
    ];
    assert_eq!(send(&server, &token, first).await.status(), StatusCode::OK);
    assert_eq!(step_of(&server, &token, &project).await, json!("worker"));

    let rewritten = send(&server, &token, vec![scenarios_written(10, &project)]).await;
    assert_eq!(rewritten.status(), StatusCode::OK);
    assert_eq!(step_of(&server, &token, &project).await, json!("try"));

    let stale = send(&server, &token, vec![try_finished(11, &project)]).await;
    let problem = refused(stale, "unreported-scenarios").await;
    assert_eq!(problem["scenarios"], json!([1, 2]));

    let new_reports = vec![
        scenario_finished(12, &project, 1),
        scenario_finished(13, &project, 2),
    ];
    assert_eq!(
        send(&server, &token, new_reports).await.status(),
        StatusCode::OK
    );
    let passing = send(&server, &token, vec![try_finished(14, &project)]).await;
    assert_eq!(passing.status(), StatusCode::OK);
    let state = folded_state(&server, &token, &project).await;
    assert_eq!(state["try_runs"].as_array().unwrap().len(), 2);
    assert_eq!(state["try_runs"][1]["ok"], json!(true));
    assert_eq!(step_of(&server, &token, &project).await, json!("pr-worker"));

    let again = send(&server, &token, vec![try_finished(15, &project)]).await;
    refused(again, "try-finished").await;
}

#[tokio::test]
async fn a_scenario_report_with_only_a_command_run_of_its_scenario_is_stored() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let written = send(&server, &token, vec![scenarios_written(1, &project)]).await;
    assert_eq!(written.status(), StatusCode::OK);
    write_gate_passed(&server, &project, SHA).await;
    let run = vec![command_run(3, &project, 1)];
    assert_eq!(send(&server, &token, run).await.status(), StatusCode::OK);

    let response = send(&server, &token, vec![scenario_finished(4, &project, 1)]).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        event_types(&server, &token, &project).await,
        ["try.written", "try.command_run", "try.scenario_finished"]
    );
}

#[tokio::test]
async fn try_runs_of_one_sha_sent_at_the_same_time_are_stored_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    write_gate_passed(&server, &project, SHA).await;
    let sends = (2..10).map(|n| send(&server, &token, vec![try_finished(n, &project)]));

    futures::future::join_all(sends).await;

    assert_eq!(
        event_types(&server, &token, &project).await,
        ["try.finished"]
    );
}
