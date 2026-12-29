use reqwest::header::LINK;
use reqwest::{Response, StatusCode};
use serde_json::{Map, Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::events::{self, Actor, Event};
use tenport_server::projects::ProjectId;
use tenport_server::tasks::{CommitSha, GatePassed, TaskId, TasksEvent};

use crate::client;
use crate::runs::{build, project_of};
use crate::server::TestServer;
use crate::stored_events::{TaskScope, stored_events};
use crate::tracker::with_clickup_tracker;

const FIRST_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40";
const SECOND_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";
const THIRD_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f42";

pub(crate) async fn write_gate_passed(server: &TestServer, project: &str, sha: &str) {
    let passed = GatePassed {
        project: ProjectId::parse(project).unwrap(),
        task: TaskId::parse("TEN-301").unwrap(),
        sha: Some(CommitSha::parse(sha).unwrap()),
        fields: Map::new(),
    };
    let event = Event::Tasks(TasksEvent::GatePassed(passed));
    events::append(&server.db, Actor::Server, event)
        .await
        .unwrap();
}

fn task_event(id: &str, kind: &str, project: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-11-18T10:00:00Z",
        "type": kind,
        "project": project,
        "task": "TEN-301"
    })
}

async fn event_types(server: &TestServer, token: &Token, project: &str) -> Vec<String> {
    let scope = TaskScope {
        token,
        project,
        task: "TEN-301",
    };
    let events = stored_events(server, &scope).await;
    let types = events.iter().map(|event| event["type"].as_str().unwrap());
    types.map(str::to_owned).collect()
}

#[tokio::test]
async fn a_member_deletes_a_task_and_a_second_delete_is_safe() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Member)
        .await;
    let admin = server
        .add_user_with_agent("Wegobi", "veli", Role::Admin)
        .await;
    let project = project_of(&server, &admin).await;

    let first = client::delete_task(&server, &token, "TEN-301", &[("project", &project)]).await;
    let second = client::delete_task(&server, &token, "TEN-301", &[("project", &project)]).await;

    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(
        first.json::<Value>().await.unwrap(),
        json!({ "project": project, "task": "TEN-301" })
    );
    assert_eq!(second.status(), StatusCode::OK);
    let deleted = event_types(&server, &token, &project)
        .await
        .into_iter()
        .filter(|kind| kind == "task.deleted")
        .count();
    assert_eq!(deleted, 2);
}

#[tokio::test]
async fn a_task_with_a_running_job_is_machine_busy() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    let run = client::start_run(&server, &token, &build(&project)).await;
    assert_eq!(run.status(), StatusCode::CREATED);

    let response = client::delete_task(&server, &token, "TEN-301", &[("project", &project)]).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert_eq!(
        response.json::<Value>().await.unwrap()["code"],
        "machine-busy"
    );
    assert!(
        !event_types(&server, &token, &project)
            .await
            .contains(&"task.deleted".to_owned())
    );
}

#[tokio::test]
async fn a_user_of_another_organization_is_forbidden() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let stranger = server
        .add_user_with_agent("Other", "veli", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;

    let response =
        client::delete_task(&server, &stranger, "TEN-301", &[("project", &project)]).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_deleted_task_can_start_again() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    let started = client::record_events(
        &server,
        &token,
        &json!([task_event(FIRST_ID, "task.started", &project)]),
    )
    .await;
    assert_eq!(started.status(), StatusCode::OK);

    client::delete_task(&server, &token, "TEN-301", &[("project", &project)]).await;
    let again = client::record_events(
        &server,
        &token,
        &json!([task_event(SECOND_ID, "task.started", &project)]),
    )
    .await;

    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(again.json::<Value>().await.unwrap()["stored"], 1);
}

#[tokio::test]
async fn a_client_cannot_send_task_deleted_as_an_event() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;

    let response = client::record_events(
        &server,
        &token,
        &json!([task_event(THIRD_ID, "task.deleted", &project)]),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        !event_types(&server, &token, &project)
            .await
            .contains(&"task.deleted".to_owned())
    );
}

#[tokio::test]
async fn a_client_cannot_send_pr_opened_as_an_event() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;

    let response = client::record_events(
        &server,
        &token,
        &json!([task_event(THIRD_ID, "pr.opened", &project)]),
    )
    .await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        !event_types(&server, &token, &project)
            .await
            .contains(&"pr.opened".to_owned())
    );
}

#[tokio::test]
async fn a_client_cannot_send_gate_passed_as_an_event() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut passed = task_event(THIRD_ID, "gate.passed", &project);
    passed["sha"] = json!(HEAD);

    let response = client::record_events(&server, &token, &json!([passed])).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(
        problem["detail"],
        "only Tenport writes gate.passed: send POST /tasks/{task}/gate"
    );
    assert!(
        !event_types(&server, &token, &project)
            .await
            .contains(&"gate.passed".to_owned())
    );
}

#[tokio::test]
async fn a_task_started_with_a_branch_and_a_base_stores_them() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut started = task_event(FIRST_ID, "task.started", &project);
    started["branch"] = json!("TEN-301");
    started["base"] = json!("main");

    let response = client::record_events(&server, &token, &json!([started])).await;

    assert_eq!(response.status(), StatusCode::OK);
    let stored: (Option<String>, Option<String>) =
        sqlx::query_as("select branch, base from tasks where id = 'TEN-301'")
            .fetch_one(&server.db)
            .await
            .unwrap();
    assert_eq!(
        stored,
        (Some("TEN-301".to_owned()), Some("main".to_owned()))
    );
}

fn started_on(id: &str, project: &str, branch: Option<&str>) -> Value {
    let mut started = task_event(id, "task.started", project);
    if let Some(branch) = branch {
        started["branch"] = json!(branch);
        started["base"] = json!(format!("{branch}-base"));
    }
    started
}

async fn branch_and_base(server: &TestServer) -> (Option<String>, Option<String>) {
    sqlx::query_as("select branch, base from tasks where id = 'TEN-301'")
        .fetch_one(&server.db)
        .await
        .unwrap()
}

fn some_pair(branch: &str) -> (Option<String>, Option<String>) {
    (Some(branch.to_owned()), Some(format!("{branch}-base")))
}

#[tokio::test]
async fn a_task_started_again_takes_a_new_branch_and_keeps_it_when_none_is_sent() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let body = json!([
        started_on(&event_id(1), &project, Some("branch-a")),
        task_event(&event_id(2), "task.closed", &project),
        started_on(&event_id(3), &project, Some("branch-b")),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );
    assert_eq!(branch_and_base(&server).await, some_pair("branch-b"));

    let body = json!([
        task_event(&event_id(4), "task.closed", &project),
        started_on(&event_id(5), &project, None),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );
    assert_eq!(branch_and_base(&server).await, some_pair("branch-b"));
}

fn event_id(n: usize) -> String {
    format!("019a8f2e-7c4b-7d21-9a3e-{n:012}")
}

fn task_started_of(id: &str, project: &str, task: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-11-18T10:00:00Z",
        "type": "task.started",
        "project": project,
        "task": task
    })
}

fn listed(list: &Value) -> Vec<(i64, String, String)> {
    list.as_array()
        .unwrap()
        .iter()
        .map(|event| {
            let field = |name: &str| event[name].as_str().unwrap().to_owned();
            (
                event["position"].as_i64().unwrap(),
                field("id"),
                field("type"),
            )
        })
        .collect()
}

fn item(position: i64, id: &str, kind: &str) -> (i64, String, String) {
    (position, id.to_owned(), kind.to_owned())
}

fn next_page(response: &Response) -> Option<String> {
    let link = response.headers().get(LINK)?.to_str().unwrap();
    let start = link.find('<')? + 1;
    let end = link.find('>')?;
    Some(link[start..end].to_owned())
}

async fn three_events_of_ten_301(server: &TestServer, token: &Token, project: &str) {
    let other_task = task_started_of("019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f39", project, "TEN-302");
    let body = json!([
        other_task,
        task_event(FIRST_ID, "task.started", project),
        task_event(SECOND_ID, "task.closed", project),
        task_event(THIRD_ID, "task.started", project),
    ]);
    let response = client::record_events(server, token, &body).await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn events_after(
    server: &TestServer,
    token: &Token,
    task: &str,
    project: &str,
    after: &str,
) -> Value {
    let query = [("project", project), ("after", after)];
    let response = client::list_task_events(server, token, task, &query).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

#[tokio::test]
async fn the_events_of_a_task_come_by_position_and_only_of_that_task() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Member).await;
    let admin = server.add_user("Wegobi", "veli", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    three_events_of_ten_301(&server, &token, &project).await;

    let response =
        client::list_task_events(&server, &token, "TEN-301", &[("project", &project)]).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get(LINK).is_none());
    let events: Value = response.json().await.unwrap();
    assert_eq!(
        listed(&events),
        [
            item(1, FIRST_ID, "task.started"),
            item(2, SECOND_ID, "task.closed"),
            item(3, THIRD_ID, "task.started"),
        ]
    );
    assert_eq!(events[0]["project"], project);
    assert_eq!(events[0]["task"], "TEN-301");
    assert_eq!(events[0]["at"], "2026-11-18T10:00:00Z");
}

#[tokio::test]
async fn each_task_numbers_its_own_events_from_one() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    three_events_of_ten_301(&server, &token, &project).await;

    let other = events_after(&server, &token, "TEN-302", &project, "0").await;

    assert_eq!(
        listed(&other),
        [item(
            1,
            "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f39",
            "task.started"
        )]
    );
}

#[tokio::test]
async fn a_late_event_with_an_older_id_comes_after_the_last_position_seen() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let body = json!([
        task_event(FIRST_ID, "task.started", &project),
        task_event(THIRD_ID, "task.closed", &project),
    ]);
    client::record_events(&server, &token, &body).await;
    let seen = events_after(&server, &token, "TEN-301", &project, "0").await;
    let last_seen = seen[1]["position"].as_i64().unwrap();

    let late = json!([task_event(SECOND_ID, "task.started", &project)]);
    client::record_events(&server, &token, &late).await;
    let newer = events_after(&server, &token, "TEN-301", &project, &last_seen.to_string()).await;

    assert_eq!(listed(&newer), [item(3, SECOND_ID, "task.started")]);
}

#[tokio::test]
async fn the_events_of_a_task_come_in_pages() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    three_events_of_ten_301(&server, &token, &project).await;

    let first = client::list_task_events(
        &server,
        &token,
        "TEN-301",
        &[("project", &project), ("limit", "2")],
    )
    .await;
    let next = next_page(&first).unwrap();
    let first_events: Value = first.json().await.unwrap();
    let second = client::follow_link(&server, &token, &next).await;

    assert!(next.ends_with("after=2"), "{next}");
    assert_eq!(
        listed(&first_events),
        [
            item(1, FIRST_ID, "task.started"),
            item(2, SECOND_ID, "task.closed")
        ]
    );
    assert!(next_page(&second).is_none());
    let second_events: Value = second.json().await.unwrap();
    assert_eq!(listed(&second_events), [item(3, THIRD_ID, "task.started")]);
}

#[tokio::test]
async fn after_a_position_gives_only_the_later_events() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    three_events_of_ten_301(&server, &token, &project).await;

    let later = events_after(&server, &token, "TEN-301", &project, "1").await;
    let none = events_after(&server, &token, "TEN-301", &project, "3").await;
    let wrong = client::list_task_events(
        &server,
        &token,
        "TEN-301",
        &[("project", &project), ("after", FIRST_ID)],
    )
    .await;

    assert_eq!(
        listed(&later),
        [
            item(2, SECOND_ID, "task.closed"),
            item(3, THIRD_ID, "task.started")
        ]
    );
    assert_eq!(none, json!([]));
    assert_eq!(wrong.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_user_of_another_organization_cannot_read_the_events_of_a_task() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "ali", Role::Admin).await;
    let project = project_of(&server, &token).await;
    three_events_of_ten_301(&server, &token, &project).await;

    let response =
        client::list_task_events(&server, &stranger, "TEN-301", &[("project", &project)]).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_card_expired_is_stored_and_listed_with_its_card_and_seconds() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Member).await;
    let admin = server.add_user("Wegobi", "veli", Role::Admin).await;
    let project = project_of(&server, &admin).await;
    let mut expired = task_event(FIRST_ID, "card.expired", &project);
    expired["card"] = json!("019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f50");
    expired["seconds"] = json!(1800);

    let posted = client::record_events(&server, &token, &json!([expired])).await;
    assert_eq!(posted.status(), StatusCode::OK);

    let response =
        client::list_task_events(&server, &token, "TEN-301", &[("project", &project)]).await;
    assert_eq!(response.status(), StatusCode::OK);
    let events: Value = response.json().await.unwrap();
    assert_eq!(listed(&events), [item(1, FIRST_ID, "card.expired")]);
    assert_eq!(events[0]["card"], "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f50");
    assert_eq!(events[0]["seconds"], 1800);
}

async fn runs_on_after_start(started_extra: Value) -> (StatusCode, Option<String>) {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server.clickup.add_task(
        "86c1abcde",
        json!({
            "id": "86c1abcde",
            "name": "Add the field",
            "url": "https://app.clickup.com/t/86c1abcde",
            "status": { "status": "to do" },
            "list": { "id": "901234567" }
        }),
        vec![],
    );
    let mut started = task_event(FIRST_ID, "task.started", &project);
    started["task"] = json!("86c1abcde");
    started
        .as_object_mut()
        .unwrap()
        .extend(started_extra.as_object().unwrap().clone());
    let posted = client::record_events(&server, &admin, &json!([started])).await;
    if posted.status() != StatusCode::OK {
        return (posted.status(), None);
    }
    let read = client::read_task(&server, &admin, "86c1abcde", &[("project", &project)]).await;
    let body: Value = read.json().await.unwrap();
    (StatusCode::OK, body["runs_on"].as_str().map(str::to_owned))
}

#[tokio::test]
async fn a_task_started_on_the_cluster_is_read_back_as_on_the_cluster() {
    let read = runs_on_after_start(json!({ "runs_on": "cluster" })).await;
    assert_eq!(read, (StatusCode::OK, Some("cluster".to_owned())));
}

#[tokio::test]
async fn a_task_started_without_runs_on_is_read_back_as_local() {
    let read = runs_on_after_start(json!({})).await;
    assert_eq!(read, (StatusCode::OK, Some("local".to_owned())));
}

#[tokio::test]
async fn a_task_started_with_an_unknown_runs_on_is_refused() {
    let read = runs_on_after_start(json!({ "runs_on": "moon" })).await;
    assert_eq!(read, (StatusCode::BAD_REQUEST, None));
}

const HEAD: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

fn task_event_with(id: &str, kind: &str, project: &str, fields: Value) -> Value {
    let mut event = task_event(id, kind, project);
    let fields = fields.as_object().unwrap().clone();
    event.as_object_mut().unwrap().extend(fields);
    event
}

#[tokio::test]
async fn the_state_of_a_task_is_the_fold_of_its_events_with_the_next_step_and_the_gaps() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let full_check = json!({ "sha": HEAD, "tier": "full", "ok": true, "summary": "s" });
    let before_gate = json!([
        task_event_with(
            &event_id(1),
            "task.started",
            &project,
            json!({ "branch": "TEN-301", "base": "main" })
        ),
        task_event_with(
            &event_id(2),
            "try.written",
            &project,
            json!({ "scenarios": ["list the items"] })
        ),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &before_gate)
            .await
            .status(),
        StatusCode::OK
    );
    write_gate_passed(&server, &project, HEAD).await;
    let body = json!([
        task_event_with(&event_id(4), "check.finished", &project, full_check),
        task_event_with(
            &event_id(5),
            "card.opened",
            &project,
            json!({ "question": "q?", "options": ["a"] })
        ),
        task_event_with(
            &event_id(6),
            "card.answered",
            &project,
            json!({ "card": event_id(5), "answer": "a" })
        ),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );

    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(&server, &token, "TEN-301", &query).await;

    assert_eq!(response.status(), StatusCode::OK);
    let folded: Value = response.json().await.unwrap();
    assert_eq!(folded["step"], json!("pr-worker"));
    assert_eq!(folded["sha"], json!(HEAD));
    assert_eq!(
        folded["gaps"],
        json!(["intent", "fast-check", "review", "note"])
    );
    assert_eq!(folded["card"], json!(null));
    assert_eq!(folded["failed_full_check"], json!(null));
    assert_eq!(folded["try_failure"], json!(null));
    assert_eq!(folded["state"]["gates"], json!([HEAD]));
    assert_eq!(folded["state"]["base"], json!("main"));
    assert_eq!(folded["state"]["cards"][0]["answer"], json!("a"));
}

#[tokio::test]
async fn the_state_of_a_task_needs_a_commit_sha_as_head() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;

    let query = [
        ("project", &project[..]),
        ("head", "main"),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(&server, &token, "TEN-301", &query).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_state_of_a_task_gives_the_behaviours_of_the_intent_without_a_proof() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let intent = json!({ "goal": "g", "behaviours": ["b1", "b2"], "new_files": [] });
    let proof = json!({ "behaviour": "b1", "file": "f", "test": "t", "failure": "x" });
    let body = json!([
        task_event_with(&event_id(1), "intent.written", &project, intent),
        task_event_with(&event_id(2), "proof.recorded", &project, proof),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );

    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let folded: Value = client::fold_task(&server, &token, "TEN-301", &query)
        .await
        .json()
        .await
        .unwrap();

    assert_eq!(folded["unproved"], json!(["b2"]));
}

const OTHER_HEAD: &str = "1111111111111111111111111111111111111111";

async fn folded_json(server: &TestServer, token: &Token, query: &[(&str, &str)]) -> Value {
    client::fold_task(server, token, "TEN-301", query)
        .await
        .json()
        .await
        .unwrap()
}

#[tokio::test]
async fn the_state_without_a_head_uses_the_head_of_the_last_event_that_has_one() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let note = json!({ "text": "n", "head": OTHER_HEAD, "clean": true });
    let check = json!({ "sha": HEAD, "tier": "fast", "ok": true, "summary": "s", "head": HEAD, "clean": true });
    let card = json!({ "question": "q", "options": ["a", "b"] });
    let body = json!([
        task_event_with(&event_id(1), "note.added", &project, note),
        task_event_with(&event_id(2), "check.finished", &project, check),
        task_event_with(&event_id(3), "card.opened", &project, card),
    ]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );

    let without_head = folded_json(
        &server,
        &token,
        &[("project", &project), ("full_checks", "true")],
    )
    .await;
    let at_head = folded_json(
        &server,
        &token,
        &[
            ("project", &project),
            ("head", HEAD),
            ("clean", "true"),
            ("full_checks", "true"),
        ],
    )
    .await;
    let at_other_head = folded_json(
        &server,
        &token,
        &[
            ("project", &project),
            ("head", OTHER_HEAD),
            ("clean", "true"),
            ("full_checks", "true"),
        ],
    )
    .await;

    assert_eq!(without_head, at_head);
    assert_ne!(without_head["gaps"], at_other_head["gaps"]);
}

#[tokio::test]
async fn the_state_without_any_head_gives_the_step_and_misses_the_check_and_the_review() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let check = json!({ "sha": HEAD, "tier": "fast", "ok": true, "summary": "s" });
    let body = json!([task_event_with(
        &event_id(1),
        "check.finished",
        &project,
        check
    )]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );

    let response = client::fold_task(
        &server,
        &token,
        "TEN-301",
        &[("project", &project), ("full_checks", "true")],
    )
    .await;

    assert_eq!(response.status(), StatusCode::OK);
    let folded: Value = response.json().await.unwrap();
    assert_eq!(folded["step"], json!("worker"));
    assert_eq!(
        folded["gaps"],
        json!(["intent", "fast-check", "review", "note"])
    );
    assert_eq!(folded["state"]["worktree"], Value::Null);
}

#[tokio::test]
async fn the_state_with_a_head_and_no_clean_is_refused() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;

    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(&server, &token, "TEN-301", &query).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_user_of_another_organization_may_not_read_the_state_of_a_task() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "veli", Role::Admin).await;
    let project = project_of(&server, &token).await;

    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let response = client::fold_task(&server, &stranger, "TEN-301", &query).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

fn ready_for_the_gate(project: &str) -> Value {
    json!([
        task_event_with(
            &event_id(1),
            "proof.recorded",
            project,
            json!({ "behaviour": "b1", "file": "a.rs", "test": "t", "failure": "f" })
        ),
        task_event_with(
            &event_id(2),
            "check.finished",
            project,
            json!({ "sha": HEAD, "tier": "fast", "ok": true, "summary": "s" })
        ),
        task_event_with(
            &event_id(3),
            "review.finished",
            project,
            json!({ "items": [], "new_words": [], "findings": [] })
        ),
        task_event_with(
            &event_id(4),
            "try.written",
            project,
            json!({ "scenarios": ["list the items"] })
        ),
    ])
}

#[tokio::test]
async fn a_gate_with_every_record_writes_gate_passed_and_answers_the_next_step_and_the_warnings() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let posted = client::record_events(&server, &token, &ready_for_the_gate(&project)).await;
    assert_eq!(posted.status(), StatusCode::OK);

    let body = json!({ "head": HEAD, "clean": true, "full_checks": true });
    let response =
        client::pass_gate(&server, &token, "TEN-301", &[("project", &project)], &body).await;

    assert_eq!(response.status(), StatusCode::OK);
    let passed: Value = response.json().await.unwrap();
    assert_eq!(passed["warnings"], json!(["intent", "note"]));
    assert_eq!(passed["step"], json!("check"));
    assert_eq!(passed["sha"], json!(HEAD));
    assert_eq!(passed["state"]["gates"], json!([HEAD]));
    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let folded: Value = client::fold_task(&server, &token, "TEN-301", &query)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(folded["state"]["gates"], json!([HEAD]));
}

#[tokio::test]
async fn a_gate_with_no_try_record_passes() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut events = ready_for_the_gate(&project);
    events.as_array_mut().unwrap().pop();
    let posted = client::record_events(&server, &token, &events).await;
    assert_eq!(posted.status(), StatusCode::OK);

    let body = json!({ "head": HEAD, "clean": true, "full_checks": true });
    let response =
        client::pass_gate(&server, &token, "TEN-301", &[("project", &project)], &body).await;

    assert_eq!(response.status(), StatusCode::OK);
    let passed: Value = response.json().await.unwrap();
    assert_eq!(passed["warnings"], json!(["intent", "note"]));
    assert_eq!(passed["step"], json!("check"));
}

async fn step_after_a_green_full_check(try_events: Vec<(&str, Value)>) -> Value {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let mut body: Vec<Value> = try_events
        .into_iter()
        .enumerate()
        .map(|(n, (kind, fields))| task_event_with(&event_id(n + 1), kind, &project, fields))
        .collect();
    let started = json!({ "branch": "TEN-301", "base": "main" });
    body.push(task_event_with(
        &event_id(20),
        "task.started",
        &project,
        started,
    ));
    let posted = client::record_events(&server, &token, &json!(body)).await;
    assert_eq!(posted.status(), StatusCode::OK);
    write_gate_passed(&server, &project, HEAD).await;
    let full_check = json!({ "sha": HEAD, "tier": "full", "ok": true, "summary": "s" });
    let checked = task_event_with(&event_id(21), "check.finished", &project, full_check);
    let posted = client::record_events(&server, &token, &json!([checked])).await;
    assert_eq!(posted.status(), StatusCode::OK);
    let query = [("project", project.as_str()), ("full_checks", "true")];
    let response = client::fold_task(&server, &token, "TEN-301", &query).await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

#[tokio::test]
async fn the_step_after_a_green_full_check_is_pr_worker_with_no_try_record() {
    let folded = step_after_a_green_full_check(vec![]).await;

    assert_eq!(folded["step"], json!("pr-worker"));
    assert_eq!(folded["sha"], json!(HEAD));
}

#[tokio::test]
async fn the_step_after_a_green_full_check_is_pr_worker_with_try_scenarios() {
    let written = json!({ "scenarios": ["list the items"] });

    let folded = step_after_a_green_full_check(vec![("try.written", written)]).await;

    assert_eq!(folded["step"], json!("pr-worker"));
}

#[tokio::test]
async fn the_step_after_a_green_full_check_is_pr_worker_after_a_red_try_and_a_runtime_failed() {
    let events = vec![
        ("try.written", json!({ "scenarios": ["list the items"] })),
        (
            "try.finished",
            json!({ "sha": HEAD, "ok": false, "errors": ["e"] }),
        ),
        ("runtime.failed", json!({ "sha": HEAD, "reason": "r" })),
    ];

    let folded = step_after_a_green_full_check(events).await;

    assert_eq!(folded["step"], json!("pr-worker"));
    assert_eq!(folded["state"]["try_runs"][0]["errors"], json!(["e"]));
    assert_eq!(folded["state"]["runtime_failures"][0]["reason"], json!("r"));
}

#[tokio::test]
async fn a_gate_with_a_gap_is_refused_with_the_missing_gaps_and_the_unproved_behaviours() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let intent =
        json!({ "goal": "g", "behaviours": ["b1", "a cancel sends no mail"], "new_files": [] });
    let body = json!([task_event_with(
        &event_id(9),
        "intent.written",
        &project,
        intent
    )]);
    assert_eq!(
        client::record_events(&server, &token, &body).await.status(),
        StatusCode::OK
    );

    let body = json!({ "head": HEAD, "clean": false, "full_checks": true });
    let response =
        client::pass_gate(&server, &token, "TEN-301", &[("project", &project)], &body).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], json!("gate-refused"));
    assert_eq!(
        problem["missing"],
        json!(["proof", "clean-worktree", "fast-check", "review"])
    );
    assert_eq!(problem["unproved"], json!(["b1", "a cancel sends no mail"]));
    assert_eq!(
        problem["detail"],
        json!(
            "the gate refuses TEN-301: missing proof (\"b1\", \"a cancel sends no mail\"), clean-worktree, fast-check, review"
        )
    );
    let query = [
        ("project", &project[..]),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    let folded: Value = client::fold_task(&server, &token, "TEN-301", &query)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(folded["state"]["gates"], json!([]));
}

#[tokio::test]
async fn a_user_of_another_organization_may_not_pass_the_gate_of_a_task() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let stranger = server.add_user("Other", "veli", Role::Admin).await;
    let project = project_of(&server, &token).await;

    let body = json!({ "head": HEAD, "clean": true, "full_checks": true });
    let response = client::pass_gate(
        &server,
        &stranger,
        "TEN-301",
        &[("project", &project)],
        &body,
    )
    .await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

async fn read_clickup_task(server: &TestServer, token: &Token, project: &str) -> Value {
    let read = client::read_task(server, token, "86c1abcde", &[("project", project)]).await;
    assert_eq!(read.status(), StatusCode::OK);
    read.json().await.unwrap()
}

fn clickup_task_event(n: usize, kind: &str, project: &str, fields: Value) -> Value {
    let mut event = task_event_with(&event_id(n), kind, project, fields);
    event["task"] = json!("86c1abcde");
    event
}

#[tokio::test]
async fn a_task_gives_its_base_and_whether_it_is_in_progress() {
    let server = TestServer::start().await;
    let admin = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(&server, &admin).await;
    server.clickup.add_task(
        "86c1abcde",
        json!({
            "id": "86c1abcde",
            "name": "Add the field",
            "url": "https://app.clickup.com/t/86c1abcde",
            "status": { "status": "to do" },
            "list": { "id": "901234567" }
        }),
        vec![],
    );

    let never_started = read_clickup_task(&server, &admin, &project).await;
    assert_eq!(never_started["base"], json!(null));
    assert_eq!(never_started["in_progress"], json!(false));

    let started = clickup_task_event(
        1,
        "task.started",
        &project,
        json!({ "branch": "86c1abcde", "base": "main" }),
    );
    let posted = client::record_events(&server, &admin, &json!([started])).await;
    assert_eq!(posted.status(), StatusCode::OK);
    let in_progress = read_clickup_task(&server, &admin, &project).await;
    assert_eq!(in_progress["base"], json!("main"));
    assert_eq!(in_progress["in_progress"], json!(true));

    let closed = clickup_task_event(2, "task.closed", &project, json!({}));
    let posted = client::record_events(&server, &admin, &json!([closed])).await;
    assert_eq!(posted.status(), StatusCode::OK);
    let after_close = read_clickup_task(&server, &admin, &project).await;
    assert_eq!(after_close["base"], json!("main"));
    assert_eq!(after_close["in_progress"], json!(false));
}

#[tokio::test]
async fn a_second_start_of_a_task_in_progress_is_task_in_progress_with_its_branch() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let first = json!([started_on(&event_id(1), &project, Some("TEN-301"))]);
    assert_eq!(
        client::record_events(&server, &token, &first.clone())
            .await
            .status(),
        StatusCode::OK
    );

    let again = client::record_events(&server, &token, &first).await;
    assert_eq!(again.status(), StatusCode::OK);
    assert_eq!(
        again.json::<Value>().await.unwrap(),
        json!({ "stored": 0, "skipped": 1 })
    );

    let second = json!([started_on(&event_id(2), &project, Some("TEN-301-again"))]);
    let response = client::record_events(&server, &token, &second).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], json!("task-in-progress"));
    assert_eq!(problem["branch"], json!("TEN-301"));
    assert_eq!(
        problem["detail"],
        json!("TEN-301 is in progress: it has a task.started and no task.closed after it")
    );
    assert_eq!(branch_and_base(&server).await, some_pair("TEN-301"));
}

fn raw_check(name: &str, exit_code: i64, rerun_exit_code: Option<i64>, output: &str) -> Value {
    json!({
        "name": name,
        "command": format!("run {name}"),
        "exit_code": exit_code,
        "rerun_exit_code": rerun_exit_code,
        "timed_out": false,
        "duration_ms": 10,
        "log": format!(".tenbox/checks/{name}.log"),
        "output": output
    })
}

async fn last_check_of(server: &TestServer, token: &Token, project: &str, checks: Value) -> Value {
    let raw = json!({ "sha": HEAD, "tier": "fast", "checks": checks });
    let body = json!([task_event_with(
        &event_id(1),
        "check.finished",
        project,
        raw
    )]);
    assert_eq!(
        client::record_events(server, token, &body).await.status(),
        StatusCode::OK
    );
    let query = [
        ("project", project),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    folded_json(server, token, &query).await["state"]["last_check"].clone()
}

#[tokio::test]
async fn a_check_finished_with_raw_checks_gets_ok_the_summary_and_the_output_of_tenport() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let checks = json!([
        raw_check("format", 0, None, "formatted\n"),
        raw_check("unit", 1, Some(0), "a flaky test\n"),
        raw_check("lint", 1, Some(1), "warning\nerror: bad name\n"),
    ]);

    let last = last_check_of(&server, &token, &project, checks).await;

    assert_eq!(last["ok"], json!(false));
    assert_eq!(
        last["summary"],
        json!(
            "lint: failed with exit 1, log .tenbox/checks/lint.log\nunit: flaky, failed and then passed on the rerun, log .tenbox/checks/unit.log"
        )
    );
    assert_eq!(
        last["output"],
        json!("check lint: exit 1\nwarning\nerror: bad name")
    );
}

#[tokio::test]
async fn a_check_finished_whose_raw_checks_pass_is_ok_with_no_output() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let checks = json!([
        raw_check("format", 0, None, ""),
        raw_check("unit", 0, None, "")
    ]);

    let last = last_check_of(&server, &token, &project, checks).await;

    assert_eq!(last["ok"], json!(true));
    assert_eq!(last["summary"], json!("all 2 check(s) pass"));
    assert_eq!(last.get("output"), None);
}

#[tokio::test]
async fn the_output_of_a_failed_check_keeps_its_last_200_lines() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let lines: Vec<String> = (1..=250).map(|n| format!("line {n}")).collect();
    let checks = json!([raw_check("unit", 1, Some(1), &lines.join("\n"))]);

    let last = last_check_of(&server, &token, &project, checks).await;

    let output = last["output"].as_str().unwrap();
    assert!(output.starts_with("check unit: exit 1\nline 51\n"));
    assert!(output.ends_with("\nline 250"));
}

#[tokio::test]
async fn a_raw_check_output_over_64_kib_is_refused() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let long = "x".repeat(65537);
    let raw =
        json!({ "sha": HEAD, "tier": "fast", "checks": [raw_check("unit", 1, Some(1), &long)] });
    let body = json!([task_event_with(
        &event_id(1),
        "check.finished",
        &project,
        raw
    )]);

    let response = client::record_events(&server, &token, &body).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

async fn review_of_message(
    server: &TestServer,
    token: &Token,
    project: &str,
    message: &str,
) -> Value {
    let raw = json!({ "sha": HEAD, "agent": "a1", "message": message });
    let body = json!([task_event_with(
        &event_id(1),
        "review.finished",
        project,
        raw
    )]);
    assert_eq!(
        client::record_events(server, token, &body).await.status(),
        StatusCode::OK
    );
    let query = [
        ("project", project),
        ("head", HEAD),
        ("clean", "true"),
        ("full_checks", "true"),
    ];
    folded_json(server, token, &query).await["state"]["reviews"][0].clone()
}

#[tokio::test]
async fn a_review_finished_with_a_message_gets_the_last_json_block_of_the_message() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let message = "First try:\n```json\n{\"items\": [], \"new_words\": [], \"findings\": []}\n```\nThe review:\n```json\n{\"items\": [{\"file\": \"a.rs\", \"lines\": \"3\", \"reason\": \"r\"}], \"new_words\": [{\"word\": \"w\", \"meaning\": \"m\"}], \"findings\": []}\n```\n";

    let review = review_of_message(&server, &token, &project, message).await;

    assert_eq!(
        review["items"],
        json!([{ "file": "a.rs", "lines": "3", "reason": "r" }])
    );
    assert_eq!(
        review["new_words"],
        json!([{ "word": "w", "meaning": "m" }])
    );
    assert_eq!(review["agent"], json!("a1"));
    assert_eq!(review.get("text"), None);
}

#[tokio::test]
async fn a_review_finished_with_a_message_and_no_review_block_keeps_the_message_as_text() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&server, &token).await;
    let message = "No JSON here.\n```json\n{\"items\": 3}\n```";

    let review = review_of_message(&server, &token, &project, message).await;

    assert_eq!(review["items"], json!([]));
    assert_eq!(review["findings"], json!([]));
    assert_eq!(review["text"], json!(message));
}
