use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{
    AccountsEvent, MemberAdded, OrganizationAdded, OrganizationId, Role, Token, UserId,
};
use tenport_server::events::{Actor, Event, append_all};
use tenport_server::name::Name;
use uuid::Uuid;

use crate::client;
use crate::github_webhooks::post_webhook;
use crate::pull_requests::{HEAD, MERGE_COMMIT, PULL_REQUEST_WORKFLOW, REPO, wanted};
use crate::runs::organization_of;
use crate::server::TestServer;
use crate::stored_events::{TaskScope, stored_events_of_type};
use crate::tracker::with_clickup_tracker;

const LANE: &str = "thin-tenbox";
const AT: &str = "2026-12-08T10:00:00Z";

struct Org {
    token: Token,
    organization: String,
    project: String,
}

async fn org(server: &TestServer, name: &str, github: &str) -> Org {
    let token = server.add_user(name, github, Role::Admin).await;
    let organization = organization_of(server, &token).await;
    let body = json!({ "organization": organization, "name": "Tenport", "repo": "enojen/tenport" });
    let project: Value = client::add_project(server, &token, &body)
        .await
        .json()
        .await
        .unwrap();
    Org {
        token,
        organization,
        project: project["id"].as_str().unwrap().to_owned(),
    }
}

fn event(kind: &str, fields: Value) -> Value {
    let mut event = json!({ "id": Uuid::now_v7().to_string(), "at": AT, "type": kind });
    let object = event.as_object_mut().unwrap();
    object.extend(fields.as_object().unwrap().clone());
    event
}

fn lane_event(org: &Org, kind: &str, fields: Value) -> Value {
    let mut fields = fields;
    let object = fields.as_object_mut().unwrap();
    object.insert("organization".to_owned(), json!(org.organization));
    object.insert("lane".to_owned(), json!(LANE));
    event(kind, fields)
}

fn opened(org: &Org) -> Value {
    lane_event(org, "lane.opened", json!({ "goal": "Tenbox gets thin" }))
}

fn planned(org: &Org, phase: i64) -> Value {
    lane_event(
        org,
        "lane.phase_planned",
        json!({ "phase": phase, "name": format!("Phase {phase}"), "done_when": "The tests pass" }),
    )
}

fn task_added(org: &Org, phase: i64, task: &str) -> Value {
    lane_event(
        org,
        "lane.task_added",
        json!({ "phase": phase, "project": org.project, "task": task }),
    )
}

fn task_scope<'a>(org: &'a Org, task: &'a str) -> TaskScope<'a> {
    TaskScope {
        token: &org.token,
        project: &org.project,
        task,
    }
}

fn task_event(org: &Org, kind: &str, task: &str) -> Value {
    event(kind, json!({ "project": org.project, "task": task }))
}

async fn post_ok(server: &TestServer, org: &Org, events: Vec<Value>) {
    let response = client::record_events(server, &org.token, &json!(events)).await;
    let status = response.status();
    assert_eq!(status, StatusCode::OK, "{}", response.text().await.unwrap());
}

async fn read_lane(server: &TestServer, org: &Org) -> Value {
    let response = client::read_lane(
        server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    response.json().await.unwrap()
}

#[tokio::test]
async fn a_lane_shows_its_phases_in_order_with_the_state_of_each_task() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let phase_started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![
            opened(&org),
            planned(&org, 1),
            planned(&org, 2),
            phase_started,
        ],
    )
    .await;
    let tasks = vec![
        task_added(&org, 1, "TEN-1"),
        task_added(&org, 1, "TEN-2"),
        task_added(&org, 2, "TEN-3"),
    ];
    post_ok(&server, &org, tasks).await;
    let mut with_title = task_event(&org, "task.started", "TEN-1");
    with_title["title"] = json!("Make the lane readable");
    with_title["url"] = json!("https://github.com/enojen/tenport/issues/1");
    let started = vec![with_title, task_event(&org, "task.started", "TEN-2")];
    post_ok(&server, &org, started).await;
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-2")],
    )
    .await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["id"], LANE);
    assert_eq!(lane["goal"], "Tenbox gets thin");
    let phases = lane["phases"].as_array().unwrap();
    assert_eq!(phases.len(), 2);
    assert_eq!(phases[0]["phase"], 1);
    assert_eq!(phases[0]["state"], "started");
    assert_eq!(phases[1]["state"], "planned");
    assert_eq!(
        phases[0]["tasks"],
        json!([
            { "project": org.project, "project_name": "Tenport", "task": "TEN-1", "title": "Make the lane readable", "url": "https://github.com/enojen/tenport/issues/1", "state": "started", "progress": "working", "after": [] },
            { "project": org.project, "project_name": "Tenport", "task": "TEN-2", "title": null, "url": null, "state": "closed", "progress": "closed", "after": [] },
        ])
    );
    assert_eq!(
        phases[1]["tasks"],
        json!([{ "project": org.project, "project_name": "Tenport", "task": "TEN-3", "title": null, "url": null, "state": "not_started", "progress": "not_started", "after": [] }])
    );
}

#[tokio::test]
async fn a_phase_takes_the_next_number_only() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    for phase in [1, 3] {
        let response =
            client::record_events(&server, &org.token, &json!(vec![planned(&org, phase)])).await;
        assert_eq!(response.status(), StatusCode::CONFLICT, "phase {phase}");
    }
}

#[tokio::test]
async fn a_phase_finishes_only_when_its_tasks_are_closed() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let phase_started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![opened(&org), planned(&org, 1), phase_started],
    )
    .await;
    post_ok(&server, &org, vec![task_added(&org, 1, "TEN-1")]).await;
    let finished = || {
        lane_event(
            &org,
            "lane.phase_finished",
            json!({ "phase": 1, "evidence": "PR #12 is merged" }),
        )
    };
    let not_started = client::record_events(&server, &org.token, &json!(vec![finished()])).await;
    assert_eq!(not_started.status(), StatusCode::CONFLICT);
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.started", "TEN-1")],
    )
    .await;
    let open = client::record_events(&server, &org.token, &json!(vec![finished()])).await;
    assert_eq!(open.status(), StatusCode::CONFLICT);
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-1")],
    )
    .await;
    post_ok(&server, &org, vec![finished()]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["phases"][0]["state"], "finished");
    assert_eq!(lane["phases"][0]["evidence"], "PR #12 is merged");
    let late = client::record_events(
        &server,
        &org.token,
        &json!(vec![task_added(&org, 1, "TEN-2")]),
    )
    .await;
    assert_eq!(late.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_phase_starts_once() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let started = || lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![opened(&org), planned(&org, 1), started()],
    )
    .await;
    let again = client::record_events(&server, &org.token, &json!(vec![started()])).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_lane_id_is_taken_once_in_an_organization() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let other = org_in(&server).await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let again = client::record_events(&server, &org.token, &json!(vec![opened(&org)])).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    post_ok(&server, &other, vec![opened(&other)]).await;
}

async fn org_in(server: &TestServer) -> Org {
    org(server, "Other", "ali").await
}

#[tokio::test]
async fn a_task_is_in_one_lane_and_of_the_organization_of_the_lane() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let other = org_in(&server).await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    post_ok(&server, &org, vec![task_added(&org, 1, "TEN-1")]).await;
    let twice = client::record_events(
        &server,
        &org.token,
        &json!(vec![task_added(&org, 1, "TEN-1")]),
    )
    .await;
    assert_eq!(twice.status(), StatusCode::CONFLICT);
    let mut foreign = task_added(&org, 1, "TEN-2");
    foreign["project"] = json!(other.project);
    let response = client::record_events(&server, &org.token, &json!(vec![foreign])).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let no_phase = client::record_events(
        &server,
        &org.token,
        &json!(vec![task_added(&org, 2, "TEN-3")]),
    )
    .await;
    assert_eq!(no_phase.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn an_event_of_a_lane_that_does_not_exist_is_a_conflict() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let response = client::record_events(&server, &org.token, &json!(vec![planned(&org, 1)])).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let missing = client::read_lane(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_stranger_neither_writes_nor_reads_a_lane() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let stranger = org_in(&server).await;
    let written = client::record_events(&server, &stranger.token, &json!(vec![opened(&org)])).await;
    assert_eq!(written.status(), StatusCode::FORBIDDEN);
    post_ok(&server, &org, vec![opened(&org)]).await;
    let query = [("organization", org.organization.as_str())];
    let lane = client::read_lane(&server, &stranger.token, LANE, &query).await;
    let events = client::list_lane_events(&server, &stranger.token, LANE, &query).await;
    assert_eq!(lane.status(), StatusCode::FORBIDDEN);
    assert_eq!(events.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn task_events_and_lane_events_go_in_separate_requests() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let mixed = vec![opened(&org), task_event(&org, "task.started", "TEN-1")];
    let response = client::record_events(&server, &org.token, &json!(mixed)).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_records_of_a_lane_keep_their_fields_in_order() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let records = vec![
        opened(&org),
        lane_event(
            &org,
            "lane.decision_made",
            json!({ "text": "Phases are not steps" }),
        ),
        lane_event(
            &org,
            "lane.note_added",
            json!({ "text": "Tenport goes first" }),
        ),
        lane_event(
            &org,
            "lane.handoff_written",
            json!({ "summary": "Phase 1 is done", "next": "Phase 2", "traps": [], "open_questions": [] }),
        ),
    ];
    post_ok(&server, &org, records).await;
    let response = client::list_lane_events(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    let events: Vec<Value> = response.json().await.unwrap();
    let kinds: Vec<&str> = events.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "lane.opened",
            "lane.decision_made",
            "lane.note_added",
            "lane.handoff_written"
        ]
    );
    assert_eq!(events[0]["position"], 1);
    assert_eq!(events[1]["text"], "Phases are not steps");
    assert_eq!(events[3]["summary"], "Phase 1 is done");
    assert_eq!(events[3]["next"], "Phase 2");
}

fn issue_closed(number: u64) -> Value {
    json!({
        "action": "closed",
        "issue": { "number": number, "title": "Cancel a booking", "html_url": format!("https://github.com/enojen/tenport/issues/{number}") },
        "repository": { "full_name": "enojen/tenport" }
    })
}

async fn set_tracker(server: &TestServer, org: &Org, tracker: Value) {
    let response = client::write_tracker(server, &org.token, &org.project, &tracker).await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn lane_with_task_in_started_phase(server: &TestServer, org: &Org, task: &str) {
    set_tracker(
        server,
        org,
        json!({ "kind": "github", "statuses": { "done": "closed" } }),
    )
    .await;
    let phase_started = lane_event(org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        server,
        org,
        vec![opened(org), planned(org, 1), phase_started],
    )
    .await;
    post_ok(server, org, vec![task_added(org, 1, task)]).await;
}

fn phase_finished(org: &Org) -> Value {
    lane_event(
        org,
        "lane.phase_finished",
        json!({ "phase": 1, "evidence": "issue #7 is closed" }),
    )
}

#[tokio::test]
async fn a_closed_issue_closes_its_task_that_was_never_started() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_with_task_in_started_phase(&server, &org, "7").await;

    post_webhook(&server, "issues", &issue_closed(7)).await;

    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["phases"][0]["tasks"][0]["state"], "closed");
    post_ok(&server, &org, vec![phase_finished(&org)]).await;
}

#[tokio::test]
async fn a_closed_issue_closes_its_started_task() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_with_task_in_started_phase(&server, &org, "7").await;
    post_ok(&server, &org, vec![task_event(&org, "task.started", "7")]).await;

    post_webhook(&server, "issues", &issue_closed(7)).await;

    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["phases"][0]["tasks"][0]["state"], "closed");
    let closed = stored_events_of_type(&server, &task_scope(&org, "7"), "task.closed").await;
    assert_eq!(closed.len(), 1);
    assert_eq!(closed[0]["task"], "7");
}

#[tokio::test]
async fn a_closed_issue_of_a_closed_task_writes_nothing() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_with_task_in_started_phase(&server, &org, "7").await;
    post_ok(&server, &org, vec![task_event(&org, "task.started", "7")]).await;
    post_ok(&server, &org, vec![task_event(&org, "task.closed", "7")]).await;

    post_webhook(&server, "issues", &issue_closed(7)).await;

    let closed = stored_events_of_type(&server, &task_scope(&org, "7"), "task.closed").await;
    assert_eq!(closed.len(), 1);
}

#[tokio::test]
async fn a_closed_issue_of_a_repo_with_no_project_writes_nothing() {
    let server = TestServer::start().await;
    let payload = json!({
        "action": "closed",
        "issue": { "number": 7, "title": "t", "html_url": "https://github.com/enojen/other/issues/7" },
        "repository": { "full_name": "enojen/other" }
    });

    post_webhook(&server, "issues", &payload).await;

    let stored: i64 = sqlx::query_scalar("select count(*) from events where type = 'task.closed'")
        .fetch_one(&server.db)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn a_closed_issue_of_a_project_with_a_clickup_tracker_writes_nothing() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let clickup = json!({
        "kind": "clickup",
        "statuses": { "queued": "to do", "in_progress": "in progress", "done": "complete" },
        "list": "901234567",
        "parent": null
    });
    set_tracker(&server, &org, clickup).await;

    post_webhook(&server, "issues", &issue_closed(7)).await;

    let closed = stored_events_of_type(&server, &task_scope(&org, "7"), "task.closed").await;
    assert!(closed.is_empty());
}

fn phase_skipped(org: &Org, phase: i64) -> Value {
    lane_event(
        org,
        "lane.phase_skipped",
        json!({ "phase": phase, "reason": "The work moved to another lane" }),
    )
}

#[tokio::test]
async fn a_planned_phase_and_a_started_phase_are_skipped_with_a_reason() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let started = lane_event(&org, "lane.phase_started", json!({ "phase": 2 }));
    post_ok(
        &server,
        &org,
        vec![
            opened(&org),
            planned(&org, 1),
            planned(&org, 2),
            planned(&org, 3),
            started,
        ],
    )
    .await;
    post_ok(
        &server,
        &org,
        vec![phase_skipped(&org, 1), phase_skipped(&org, 2)],
    )
    .await;
    let lane = read_lane(&server, &org).await;
    for index in 0..2 {
        assert_eq!(lane["phases"][index]["state"], "skipped");
        assert_eq!(
            lane["phases"][index]["skip_reason"],
            "The work moved to another lane"
        );
    }
    assert_eq!(lane["phases"][2]["state"], "planned");
    assert!(lane["phases"][2]["skip_reason"].is_null());
}

#[tokio::test]
async fn a_skipped_phase_and_a_finished_phase_are_not_skipped() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let started = |phase: i64| lane_event(&org, "lane.phase_started", json!({ "phase": phase }));
    let finished = lane_event(
        &org,
        "lane.phase_finished",
        json!({ "phase": 2, "evidence": "PR #12 is merged" }),
    );
    post_ok(
        &server,
        &org,
        vec![
            opened(&org),
            planned(&org, 1),
            planned(&org, 2),
            started(2),
            finished,
            phase_skipped(&org, 1),
        ],
    )
    .await;
    let again =
        client::record_events(&server, &org.token, &json!(vec![phase_skipped(&org, 1)])).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let after_finish =
        client::record_events(&server, &org.token, &json!(vec![phase_skipped(&org, 2)])).await;
    assert_eq!(after_finish.status(), StatusCode::CONFLICT);
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["phases"][1]["state"], "finished");
}

fn lane_event_named(org: &Org, lane: &str, at: &str, kind: &str, fields: Value) -> Value {
    let mut event = lane_event(org, kind, fields);
    event["lane"] = json!(lane);
    event["at"] = json!(at);
    event
}

async fn list_lanes(server: &TestServer, token: &Token, organization: &str) -> reqwest::Response {
    client::list_lanes(server, token, &[("organization", organization)]).await
}

#[tokio::test]
async fn the_lanes_of_an_organization_are_listed_newest_first_with_their_phases() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let other = org_in(&server).await;
    let day = |n: u32| format!("2026-12-0{n}T10:00:00Z");
    let events = vec![
        lane_event_named(
            &org,
            "old-lane",
            &day(1),
            "lane.opened",
            json!({ "goal": "Old goal" }),
        ),
        lane_event_named(
            &org,
            "new-lane",
            &day(2),
            "lane.opened",
            json!({ "goal": "New goal" }),
        ),
        lane_event_named(
            &org,
            "new-lane",
            &day(3),
            "lane.phase_planned",
            json!({ "phase": 1, "name": "First", "done_when": "Done" }),
        ),
        lane_event_named(
            &org,
            "new-lane",
            &day(4),
            "lane.phase_started",
            json!({ "phase": 1 }),
        ),
    ];
    post_ok(&server, &org, events).await;
    let foreign = lane_event_named(
        &other,
        "other-lane",
        &day(5),
        "lane.opened",
        json!({ "goal": "Not ours" }),
    );
    post_ok(&server, &other, vec![foreign]).await;
    let response = list_lanes(&server, &org.token, &org.organization).await;
    assert_eq!(response.status(), StatusCode::OK);
    let lanes: Value = response.json().await.unwrap();
    assert_eq!(
        lanes,
        json!([
            {
                "lane": "new-lane", "goal": "New goal",
                "opened_at": "2026-12-02T10:00:00Z", "last_event_at": "2026-12-04T10:00:00Z",
                "closed_at": null, "close_reason": null,
                "phases": [{ "phase": 1, "name": "First", "state": "started" }],
            },
            {
                "lane": "old-lane", "goal": "Old goal",
                "opened_at": "2026-12-01T10:00:00Z", "last_event_at": "2026-12-01T10:00:00Z",
                "closed_at": null, "close_reason": null,
                "phases": [],
            },
        ])
    );
}

#[tokio::test]
async fn a_stranger_gets_the_same_answer_listing_lanes_as_reading_one() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let stranger = org_in(&server).await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let read = client::read_lane(
        &server,
        &stranger.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await;
    let list = list_lanes(&server, &stranger.token, &org.organization).await;
    assert_eq!(list.status(), StatusCode::FORBIDDEN);
    assert_eq!(list.status(), read.status());
    assert_eq!(list.text().await.unwrap(), read.text().await.unwrap());
}

async fn org_with_clickup_tracker(server: &TestServer) -> Org {
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = with_clickup_tracker(server, &token).await;
    let organization = organization_of(server, &token).await;
    server.clickup.add_list("901234567", &["to do"]);
    Org {
        token,
        organization,
        project,
    }
}

async fn made_task(server: &TestServer, org: &Org) -> Value {
    let body = json!({ "title": "Made through Tenport", "description": "Why" });
    let response =
        client::create_task(server, &org.token, &[("project", &org.project)], &body).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    response.json().await.unwrap()
}

#[tokio::test]
async fn a_task_made_with_post_tasks_shows_its_title_and_url_in_the_lane_before_it_starts() {
    let server = TestServer::start().await;
    let org = org_with_clickup_tracker(&server).await;
    let made = made_task(&server, &org).await;
    let id = made["id"].as_str().unwrap();
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    post_ok(&server, &org, vec![task_added(&org, 1, id)]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(
        lane["phases"][0]["tasks"],
        json!([{ "project": org.project, "project_name": "Tenport", "task": id, "title": "Made through Tenport", "url": made["url"], "state": "not_started", "progress": "not_started", "after": [] }])
    );
}

#[tokio::test]
async fn a_task_started_after_post_tasks_keeps_its_title_and_url() {
    let server = TestServer::start().await;
    let org = org_with_clickup_tracker(&server).await;
    let made = made_task(&server, &org).await;
    let id = made["id"].as_str().unwrap();
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    post_ok(&server, &org, vec![task_added(&org, 1, id)]).await;
    post_ok(&server, &org, vec![task_event(&org, "task.started", id)]).await;
    let lane = read_lane(&server, &org).await;
    let task = &lane["phases"][0]["tasks"][0];
    assert_eq!(task["state"], "started");
    assert_eq!(task["title"], "Made through Tenport");
    assert_eq!(task["url"], made["url"]);
}

fn started_with_branch(org: &Org, task: &str) -> Value {
    let mut started = task_event(org, "task.started", task);
    started["branch"] = json!(task);
    started["base"] = json!("main");
    started
}

fn check_finished(org: &Org, task: &str, tier: &str) -> Value {
    let mut check = task_event(org, "check.finished", task);
    check["tier"] = json!(tier);
    check["ok"] = json!(true);
    check["sha"] = json!(HEAD);
    check["summary"] = json!("all check(s) pass");
    check
}

fn card_opened(org: &Org, task: &str) -> Value {
    let mut card = task_event(org, "card.opened", task);
    card["question"] = json!("Which name?");
    card["options"] = json!(["a", "b"]);
    card
}

fn card_answered(org: &Org, task: &str, card: &Value) -> Value {
    let mut answered = task_event(org, "card.answered", task);
    answered["card"] = card["id"].clone();
    answered["answer"] = json!("a");
    answered
}

async fn progress_of_first_task(server: &TestServer, org: &Org) -> Value {
    let lane = read_lane(server, org).await;
    lane["phases"][0]["tasks"][0]["progress"].clone()
}

#[tokio::test]
async fn the_progress_of_a_lane_task_follows_its_events_until_the_merge_closes_it() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let phase_started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![opened(&org), planned(&org, 1), phase_started],
    )
    .await;
    post_ok(&server, &org, vec![task_added(&org, 1, "TEN-301")]).await;
    assert_eq!(progress_of_first_task(&server, &org).await, "not_started");

    server.github.add_workflow("ci.yml", PULL_REQUEST_WORKFLOW);
    server.github.install(REPO);
    server.github.push_branch("TEN-301", HEAD);
    let checks = vec![
        started_with_branch(&org, "TEN-301"),
        check_finished(&org, "TEN-301", "fast"),
        check_finished(&org, "TEN-301", "full"),
    ];
    post_ok(&server, &org, checks).await;
    assert_eq!(progress_of_first_task(&server, &org).await, "working");

    let card = card_opened(&org, "TEN-301");
    post_ok(&server, &org, vec![card.clone()]).await;
    assert_eq!(progress_of_first_task(&server, &org).await, "asking");

    post_ok(&server, &org, vec![card_answered(&org, "TEN-301", &card)]).await;
    assert_eq!(progress_of_first_task(&server, &org).await, "working");

    let wanted = wanted(&org.project, false);
    let response = client::open_pull_request(&server, &org.token, &wanted).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    assert_eq!(progress_of_first_task(&server, &org).await, "pr_open");

    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");
    server
        .pull_requests
        .refresh_open_pull_requests(&server.db)
        .await
        .unwrap();
    let lane = read_lane(&server, &org).await;
    let task = &lane["phases"][0]["tasks"][0];
    assert_eq!(task["state"], "closed");
    assert_eq!(task["progress"], "closed");
    let closed = stored_events_of_type(&server, &task_scope(&org, "TEN-301"), "task.closed").await;
    assert_eq!(closed.len(), 1);
}

fn after_event(org: &Org, kind: &str, task: &str, on_task: &str) -> Value {
    lane_event(
        org,
        kind,
        json!({
            "project": org.project,
            "task": task,
            "on_project": org.project,
            "on_task": on_task,
        }),
    )
}

fn after_added(org: &Org, task: &str, on_task: &str) -> Value {
    after_event(org, "lane.task_after_added", task, on_task)
}

fn after_removed(org: &Org, task: &str, on_task: &str) -> Value {
    after_event(org, "lane.task_after_removed", task, on_task)
}

async fn lane_of_tasks(server: &TestServer, org: &Org, tasks: &[&str]) {
    let phase_started = lane_event(org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        server,
        org,
        vec![opened(org), planned(org, 1), phase_started],
    )
    .await;
    let added = tasks.iter().map(|task| task_added(org, 1, task)).collect();
    post_ok(server, org, added).await;
}

async fn refusal_of(server: &TestServer, org: &Org, events: Vec<Value>) -> Value {
    let response = client::record_events(server, &org.token, &json!(events)).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    response.json().await.unwrap()
}

fn task_of<'a>(lane: &'a Value, task: &str) -> &'a Value {
    lane["phases"][0]["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|found| found["task"] == task)
        .unwrap()
}

#[tokio::test]
async fn a_task_that_waits_shows_after_and_the_progress_waiting() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2"]).await;
    assert_eq!(
        task_of(&read_lane(&server, &org).await, "TEN-2")["after"],
        json!([])
    );

    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;
    let lane = read_lane(&server, &org).await;
    let waiting = task_of(&lane, "TEN-2");
    assert_eq!(
        waiting["after"],
        json!([{ "project": org.project, "task": "TEN-1" }])
    );
    assert_eq!(waiting["progress"], "waiting");
    assert_eq!(task_of(&lane, "TEN-1")["progress"], "not_started");
}

#[tokio::test]
async fn an_order_is_refused_for_a_task_outside_the_lane_and_for_a_pair_that_exists() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2"]).await;
    let outside = refusal_of(&server, &org, vec![after_added(&org, "TEN-2", "TEN-9")]).await;
    assert_eq!(outside["code"], "event-refused");
    let outside = refusal_of(&server, &org, vec![after_added(&org, "TEN-9", "TEN-1")]).await;
    assert_eq!(outside["code"], "event-refused");

    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;
    let twice = refusal_of(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;
    assert_eq!(twice["code"], "event-refused");
}

#[tokio::test]
async fn an_order_that_makes_a_cycle_is_refused() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2", "TEN-3"]).await;
    let chain = vec![
        after_added(&org, "TEN-2", "TEN-1"),
        after_added(&org, "TEN-3", "TEN-2"),
    ];
    post_ok(&server, &org, chain).await;
    let own = refusal_of(&server, &org, vec![after_added(&org, "TEN-1", "TEN-1")]).await;
    assert_eq!(own["code"], "event-refused");
    let direct = refusal_of(&server, &org, vec![after_added(&org, "TEN-1", "TEN-2")]).await;
    assert_eq!(direct["code"], "event-refused");
    let long = refusal_of(&server, &org, vec![after_added(&org, "TEN-1", "TEN-3")]).await;
    assert_eq!(long["code"], "event-refused");
}

#[tokio::test]
async fn task_started_is_refused_while_a_task_it_waits_for_is_open_and_accepted_after_it_closes() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2"]).await;
    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;

    let started = task_event(&org, "task.started", "TEN-2");
    let refused = refusal_of(&server, &org, vec![started.clone()]).await;
    assert_eq!(refused["code"], "event-refused");
    let detail = refused["detail"].as_str().unwrap();
    assert!(
        detail.contains(&format!("the task waits for {}/TEN-1", org.project)),
        "{detail}"
    );

    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.started", "TEN-1")],
    )
    .await;
    let still = refusal_of(&server, &org, vec![started.clone()]).await;
    assert_eq!(still["code"], "event-refused");

    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-1")],
    )
    .await;
    post_ok(&server, &org, vec![started]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(task_of(&lane, "TEN-2")["progress"], "working");
}

async fn waits_for_of(server: &TestServer, org: &Org, task: &str) -> Value {
    let query = [("project", &org.project[..]), ("full_checks", "false")];
    let response = client::fold_task(server, &org.token, task, &query).await;
    assert_eq!(response.status(), StatusCode::OK);
    let folded: Value = response.json().await.unwrap();
    folded["waits_for"].clone()
}

#[tokio::test]
async fn the_state_of_a_task_names_the_open_task_it_waits_for_until_that_task_closes() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2"]).await;
    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;

    assert_eq!(
        waits_for_of(&server, &org, "TEN-2").await,
        json!({ "project": org.project, "project_name": "Tenport", "task": "TEN-1" })
    );
    assert_eq!(waits_for_of(&server, &org, "TEN-1").await, Value::Null);

    let started = vec![task_event(&org, "task.started", "TEN-1")];
    post_ok(&server, &org, started).await;
    let closed = vec![task_event(&org, "task.closed", "TEN-1")];
    post_ok(&server, &org, closed).await;
    assert_eq!(waits_for_of(&server, &org, "TEN-2").await, Value::Null);
}

#[tokio::test]
async fn the_state_of_a_task_in_no_lane_has_no_waits_for() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    assert_eq!(waits_for_of(&server, &org, "TEN-9").await, Value::Null);
}

#[tokio::test]
async fn an_order_is_removed_once_and_the_task_starts_after_it() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_of_tasks(&server, &org, &["TEN-1", "TEN-2"]).await;
    let missing = refusal_of(&server, &org, vec![after_removed(&org, "TEN-2", "TEN-1")]).await;
    assert_eq!(missing["code"], "event-refused");

    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;
    post_ok(&server, &org, vec![after_removed(&org, "TEN-2", "TEN-1")]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(task_of(&lane, "TEN-2")["after"], json!([]));
    assert_eq!(task_of(&lane, "TEN-2")["progress"], "not_started");
    let again = refusal_of(&server, &org, vec![after_removed(&org, "TEN-2", "TEN-1")]).await;
    assert_eq!(again["code"], "event-refused");
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.started", "TEN-2")],
    )
    .await;
}

fn at(mut event: Value, time: &str) -> Value {
    event["at"] = json!(time);
    event
}

#[tokio::test]
async fn the_lane_lists_its_decisions_in_time_order() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let phase_started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![opened(&org), planned(&org, 1), phase_started],
    )
    .await;
    post_ok(&server, &org, vec![task_added(&org, 1, "TEN-301")]).await;
    let mut other_task = task_event(&org, "decision.made", "TEN-999");
    other_task["text"] = json!("Not of the lane");
    let mut task_decision = task_event(&org, "decision.made", "TEN-301");
    task_decision["text"] = json!("Use a join");
    let card = card_opened(&org, "TEN-301");
    let answered = card_answered(&org, "TEN-301", &card);
    let lane_decisions = vec![
        at(
            lane_event(
                &org,
                "lane.decision_made",
                json!({ "text": "One lane per goal" }),
            ),
            "2026-12-08T10:01:00Z",
        ),
        at(
            lane_event(
                &org,
                "lane.decision_made",
                json!({ "text": "Phase two waits", "phase": 1 }),
            ),
            "2026-12-08T10:02:00Z",
        ),
    ];
    post_ok(&server, &org, lane_decisions).await;
    let task_events = vec![
        at(task_decision, "2026-12-08T10:03:00Z"),
        at(card, "2026-12-08T10:03:30Z"),
        at(answered, "2026-12-08T10:04:00Z"),
        at(other_task, "2026-12-08T10:05:00Z"),
    ];
    post_ok(&server, &org, task_events).await;
    let lane = read_lane(&server, &org).await;
    let decisions = lane["decisions"].as_array().unwrap();
    assert_eq!(
        *decisions,
        vec![
            json!({ "at": "2026-12-08T10:01:00Z", "text": "One lane per goal", "level": "lane",
                    "phase": null, "project": null, "task": null, "source": "lane.decision_made" }),
            json!({ "at": "2026-12-08T10:02:00Z", "text": "Phase two waits", "level": "phase",
                    "phase": 1, "project": null, "task": null, "source": "lane.decision_made" }),
            json!({ "at": "2026-12-08T10:03:00Z", "text": "Use a join", "level": "task",
                    "phase": null, "project": org.project, "task": "TEN-301", "source": "decision.made" }),
            json!({ "at": "2026-12-08T10:04:00Z", "text": "Question: Which name?\nAnswer: a", "level": "task",
                    "phase": null, "project": org.project, "task": "TEN-301", "source": "card.answered" }),
        ]
    );
}

#[tokio::test]
async fn decisions_with_fractions_of_different_lengths_are_listed_in_time_order() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let decision = |text: &str, time: &str| {
        at(
            lane_event(&org, "lane.decision_made", json!({ "text": text })),
            time,
        )
    };
    let events = vec![
        opened(&org),
        decision("later", "2026-12-08T10:06:00.5Z"),
        decision("earlier", "2026-12-08T10:06:00Z"),
    ];
    post_ok(&server, &org, events).await;
    let lane = read_lane(&server, &org).await;
    let texts: Vec<&str> = lane["decisions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["earlier", "later"]);
}

fn lane_closed(org: &Org) -> Value {
    lane_event(
        org,
        "lane.closed",
        json!({ "reason": "All the work is merged" }),
    )
}

async fn detail_of_refusal(server: &TestServer, org: &Org, events: Vec<Value>) -> String {
    let refused = refusal_of(server, org, events).await;
    assert_eq!(refused["code"], "event-refused");
    refused["detail"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_lane_with_finished_and_skipped_phases_is_closed_with_a_reason() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let started = |phase: i64| lane_event(&org, "lane.phase_started", json!({ "phase": phase }));
    post_ok(
        &server,
        &org,
        vec![
            opened(&org),
            planned(&org, 1),
            planned(&org, 2),
            started(1),
            phase_finished(&org),
            phase_skipped(&org, 2),
        ],
    )
    .await;
    let before = read_lane(&server, &org).await;
    assert!(before["closed_at"].is_null());
    assert!(before["close_reason"].is_null());
    post_ok(&server, &org, vec![lane_closed(&org)]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["closed_at"], AT);
    assert_eq!(lane["close_reason"], "All the work is merged");
    let response = list_lanes(&server, &org.token, &org.organization).await;
    let lanes: Value = response.json().await.unwrap();
    assert_eq!(lanes[0]["closed_at"], AT);
    assert_eq!(lanes[0]["close_reason"], "All the work is merged");
}

#[tokio::test]
async fn a_lane_with_no_phase_is_closed() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), lane_closed(&org)]).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["close_reason"], "All the work is merged");
}

#[tokio::test]
async fn a_lane_is_not_closed_while_a_phase_is_planned_or_started() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    let planned_detail = detail_of_refusal(&server, &org, vec![lane_closed(&org)]).await;
    assert!(
        planned_detail.contains("phase 1 is not finished or skipped"),
        "{planned_detail}"
    );
    let started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(&server, &org, vec![started]).await;
    let started_detail = detail_of_refusal(&server, &org, vec![lane_closed(&org)]).await;
    assert!(
        started_detail.contains("phase 1 is not finished or skipped"),
        "{started_detail}"
    );
    let lane = read_lane(&server, &org).await;
    assert!(lane["closed_at"].is_null());
}

#[tokio::test]
async fn a_closed_lane_is_not_closed_again() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), lane_closed(&org)]).await;
    let detail = detail_of_refusal(&server, &org, vec![lane_closed(&org)]).await;
    assert!(detail.contains("the lane is closed"), "{detail}");
}

#[tokio::test]
async fn every_other_event_of_a_closed_lane_is_refused() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), lane_closed(&org)]).await;
    let note = lane_event(&org, "lane.note_added", json!({ "text": "Late note" }));
    for refused in [planned(&org, 1), task_added(&org, 1, "TEN-1"), note] {
        let detail = detail_of_refusal(&server, &org, vec![refused]).await;
        assert!(detail.contains("the lane is closed"), "{detail}");
    }
}

async fn add_lane_task(server: &TestServer, org: &Org, fields: Value) -> reqwest::Response {
    let mut body =
        json!({ "organization": org.organization, "phase": 1, "project_name": "Tenport" });
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    client::add_lane_task(server, &org.token, LANE, &body).await
}

#[tokio::test]
async fn a_new_lane_task_is_written_in_the_tracker_and_added_to_the_phase_in_one_call() {
    let server = TestServer::start().await;
    let org = org_with_clickup_tracker(&server).await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    let response = add_lane_task(
        &server,
        &org,
        json!({ "title": "Made in the lane", "description": "Why" }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let added: Value = response.json().await.unwrap();
    let lane = read_lane(&server, &org).await;
    let task = &lane["phases"][0]["tasks"][0];
    assert_eq!(server.clickup.created().len(), 1);
    assert_eq!(added["project"], org.project);
    assert_eq!(added["phase"], 1);
    assert_eq!(task["task"], added["task"]);
    assert_eq!(task["title"], "Made in the lane");
    assert_eq!(task["url"], added["url"]);
}

#[tokio::test]
async fn a_task_that_exists_is_added_to_the_phase_by_its_project_name() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    let response = add_lane_task(&server, &org, json!({ "task": "T-7" })).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let added: Value = response.json().await.unwrap();
    let lane = read_lane(&server, &org).await;
    assert_eq!(
        added,
        json!({ "project": org.project, "task": "T-7", "url": null, "phase": 1 })
    );
    assert_eq!(lane["phases"][0]["tasks"][0]["task"], "T-7");
}

#[tokio::test]
async fn a_finished_or_a_missing_phase_writes_nothing_in_the_tracker() {
    let server = TestServer::start().await;
    let org = org_with_clickup_tracker(&server).await;
    let finished = lane_event(
        &org,
        "lane.phase_finished",
        json!({ "phase": 1, "evidence": "done" }),
    );
    let started = lane_event(&org, "lane.phase_started", json!({ "phase": 1 }));
    post_ok(
        &server,
        &org,
        vec![opened(&org), planned(&org, 1), started, finished],
    )
    .await;
    let new_task = json!({ "title": "Too late", "description": "Why" });
    let in_finished = add_lane_task(&server, &org, new_task.clone()).await;
    let mut in_missing = new_task;
    in_missing["phase"] = json!(4);
    let in_missing = add_lane_task(&server, &org, in_missing).await;
    assert_eq!(in_finished.status(), StatusCode::CONFLICT);
    assert!(
        in_finished
            .text()
            .await
            .unwrap()
            .contains("the phase is finished")
    );
    assert_eq!(in_missing.status(), StatusCode::CONFLICT);
    assert!(
        in_missing
            .text()
            .await
            .unwrap()
            .contains("the lane has no such phase")
    );
    assert!(server.clickup.created().is_empty());
}

#[tokio::test]
async fn a_lane_task_with_an_unknown_project_name_or_both_task_and_title_is_a_bad_request() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    let unknown = add_lane_task(
        &server,
        &org,
        json!({ "project_name": "Other", "task": "T-7" }),
    )
    .await;
    let both = add_lane_task(&server, &org, json!({ "task": "T-7", "title": "T" })).await;
    let neither = add_lane_task(&server, &org, json!({})).await;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);
    assert!(
        unknown
            .text()
            .await
            .unwrap()
            .contains("no project named Other")
    );
    assert_eq!(both.status(), StatusCode::BAD_REQUEST);
    assert_eq!(neither.status(), StatusCode::BAD_REQUEST);
}

async fn order(server: &TestServer, org: &Org, fields: Value) -> reqwest::Response {
    let mut body = json!({
        "organization": org.organization,
        "project_name": "Tenport",
        "task": "T-2",
        "on_project_name": "Tenport",
        "on_task": "T-1",
    });
    body.as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    client::order_lane_tasks(server, &org.token, LANE, &body).await
}

#[tokio::test]
async fn a_task_order_is_added_and_removed_by_project_names() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let records = vec![
        opened(&org),
        planned(&org, 1),
        task_added(&org, 1, "T-1"),
        task_added(&org, 1, "T-2"),
    ];
    post_ok(&server, &org, records).await;
    let added = order(&server, &org, json!({})).await;
    assert_eq!(added.status(), StatusCode::OK);
    let added: Value = added.json().await.unwrap();
    let waiting = read_lane(&server, &org).await;
    let removed = order(&server, &org, json!({ "removed": true })).await;
    assert_eq!(removed.status(), StatusCode::OK);
    let after_removal = read_lane(&server, &org).await;
    assert_eq!(
        added,
        json!({ "project": org.project, "task": "T-2", "on_project": org.project, "on_task": "T-1", "removed": false })
    );
    assert_eq!(
        waiting["phases"][0]["tasks"][1]["after"],
        json!([{ "project": org.project, "task": "T-1" }])
    );
    assert_eq!(after_removal["phases"][0]["tasks"][1]["after"], json!([]));
}

#[tokio::test]
async fn a_task_order_with_an_unknown_project_name_is_a_bad_request() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let response = order(&server, &org, json!({ "on_project_name": "Other" })).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_lane_gives_the_fields_of_the_last_handoff_and_none_before_one() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let before: Value = client::read_lane(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await
    .json()
    .await
    .unwrap();
    let handoffs = vec![
        lane_event(
            &org,
            "lane.handoff_written",
            json!({ "summary": "Phase 1 is done", "next": "Phase 2", "traps": [], "open_questions": [] }),
        ),
        lane_event(
            &org,
            "lane.handoff_written",
            json!({ "summary": "Phase 2 is done", "next": "Phase 3", "traps": ["a trap"], "open_questions": [] }),
        ),
    ];
    post_ok(&server, &org, handoffs).await;
    let after: Value = client::read_lane(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(before["handoff"], Value::Null);
    assert_eq!(
        after["handoff"],
        json!({ "summary": "Phase 2 is done", "next": "Phase 3", "traps": ["a trap"], "open_questions": [] })
    );
}

#[tokio::test]
async fn the_lane_gives_each_project_of_its_tasks_once_with_its_repo() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let tenbox_body =
        json!({ "organization": org.organization, "name": "Tenbox", "repo": "enojen/tenbox" });
    let tenbox: Value = client::add_project(&server, &org.token, &tenbox_body)
        .await
        .json()
        .await
        .unwrap();
    let tenbox_task = lane_event(
        &org,
        "lane.task_added",
        json!({ "phase": 1, "project": tenbox["id"], "task": "441" }),
    );
    let records = vec![
        opened(&org),
        planned(&org, 1),
        task_added(&org, 1, "148"),
        task_added(&org, 1, "149"),
        tenbox_task,
    ];
    post_ok(&server, &org, records).await;
    let lane: Value = client::read_lane(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        lane["projects"],
        json!([
            { "id": tenbox["id"], "name": "Tenbox", "repo": "enojen/tenbox" },
            { "id": org.project, "name": "Tenport", "repo": "enojen/tenport" },
        ])
    );
}

async fn plan(server: &TestServer, org: &Org, lane: &str, name: &str) -> reqwest::Response {
    let body =
        json!({ "organization": org.organization, "name": name, "done_when": "The tests pass" });
    client::plan_phase(server, &org.token, lane, &body).await
}

#[tokio::test]
async fn planning_a_phase_gives_it_the_next_number_of_the_lane() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), planned(&org, 1)]).await;
    let response = plan(&server, &org, LANE, "Events").await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let planned: Value = response.json().await.unwrap();
    let lane: Value = client::read_lane(
        &server,
        &org.token,
        LANE,
        &[("organization", &org.organization)],
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(
        planned,
        json!({ "organization": org.organization, "lane": LANE, "phase": 2, "name": "Events", "done_when": "The tests pass" })
    );
    assert_eq!(lane["phases"][1]["phase"], 2);
    assert_eq!(lane["phases"][1]["name"], "Events");
    assert_eq!(lane["phases"][1]["state"], "planned");
}

#[tokio::test]
async fn phases_planned_at_once_get_different_numbers() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let names: Vec<String> = (1..=4).map(|n| format!("Phase {n}")).collect();
    let plans = names.iter().map(|name| plan(&server, &org, LANE, name));
    let responses = futures::future::join_all(plans).await;
    let mut numbers = Vec::new();
    for response in responses {
        assert_eq!(response.status(), StatusCode::CREATED);
        let planned: Value = response.json().await.unwrap();
        numbers.push(planned["phase"].as_i64().unwrap());
    }
    numbers.sort_unstable();
    assert_eq!(numbers, [1, 2, 3, 4]);
}

#[tokio::test]
async fn planning_a_phase_of_a_closed_or_an_unknown_lane_is_refused() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org), lane_closed(&org)]).await;
    let closed = plan(&server, &org, LANE, "Events").await;
    let unknown = plan(&server, &org, "no-such-lane", "Events").await;
    assert_eq!(closed.status(), StatusCode::CONFLICT);
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
}

async fn without_organization(
    server: &TestServer,
    token: &Token,
    method: reqwest::Method,
    path: &str,
    body: Option<Value>,
) -> reqwest::Response {
    let request = reqwest::Client::new()
        .request(method, server.url(path))
        .bearer_auth(token.expose());
    match body {
        Some(body) => request.json(&body).send().await.unwrap(),
        None => request.send().await.unwrap(),
    }
}

#[tokio::test]
async fn a_lane_request_without_organization_uses_the_only_organization_of_the_user() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    post_ok(&server, &org, vec![opened(&org)]).await;
    let token = &org.token;
    let lanes = without_organization(&server, token, reqwest::Method::GET, "/lanes", None).await;
    assert_eq!(lanes.status(), StatusCode::OK);
    let lanes: Value = lanes.json().await.unwrap();
    assert_eq!(lanes[0]["lane"], LANE);
    let path = format!("/lanes/{LANE}");
    let lane = without_organization(&server, token, reqwest::Method::GET, &path, None).await;
    assert_eq!(lane.status(), StatusCode::OK);
    let lane: Value = lane.json().await.unwrap();
    assert_eq!(lane["organization"], org.organization);
    let path = format!("/lanes/{LANE}/events");
    let events = without_organization(&server, token, reqwest::Method::GET, &path, None).await;
    assert_eq!(events.status(), StatusCode::OK);
    let path = format!("/lanes/{LANE}/phases");
    let body = json!({ "name": "Phase 1", "done_when": "The tests pass" });
    let planned =
        without_organization(&server, token, reqwest::Method::POST, &path, Some(body)).await;
    assert_eq!(planned.status(), StatusCode::CREATED);
    let planned: Value = planned.json().await.unwrap();
    assert_eq!(planned["organization"], org.organization);
}

async fn join_second_organization(server: &TestServer, token: &Token, name: &str) -> String {
    let me: Value = reqwest::Client::new()
        .get(server.url("/me"))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let user = UserId::parse(me["id"].as_str().unwrap()).unwrap();
    let organization = OrganizationId::random();
    let added = OrganizationAdded {
        id: organization.clone(),
        name: Name::parse(name).unwrap(),
    };
    let member = MemberAdded {
        organization: organization.clone(),
        user,
        role: Role::Admin,
    };
    let events = vec![
        Event::Accounts(AccountsEvent::OrganizationAdded(added)),
        Event::Accounts(AccountsEvent::MemberAdded(member)),
    ];
    append_all(&server.db, Actor::Server, events).await.unwrap();
    organization.to_string()
}

#[tokio::test]
async fn a_lane_request_without_organization_of_a_user_in_two_organizations_answers_400_with_them()
{
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let second = join_second_organization(&server, &org.token, "Other").await;
    let token = &org.token;
    let list = without_organization(&server, token, reqwest::Method::GET, "/lanes", None).await;
    assert_eq!(list.status(), StatusCode::BAD_REQUEST);
    let problem: Value = list.json().await.unwrap();
    assert_eq!(problem["code"], "bad-request");
    assert_eq!(
        problem["organizations"],
        json!([
            { "id": second, "name": "Other" },
            { "id": org.organization, "name": "Wegobi" },
        ])
    );
    let path = format!("/lanes/{LANE}/phases");
    let body = json!({ "name": "Phase 1", "done_when": "The tests pass" });
    let planned =
        without_organization(&server, token, reqwest::Method::POST, &path, Some(body)).await;
    assert_eq!(planned.status(), StatusCode::BAD_REQUEST);
    let named = client::read_lane(&server, token, LANE, &[("organization", &second)]).await;
    assert_eq!(named.status(), StatusCode::NOT_FOUND);
}

fn without_organization_field(mut event: Value) -> Value {
    event.as_object_mut().unwrap().remove("organization");
    event
}

#[tokio::test]
async fn a_lane_event_without_organization_gets_the_only_organization_of_the_user() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let events = vec![
        without_organization_field(opened(&org)),
        without_organization_field(planned(&org, 1)),
    ];
    post_ok(&server, &org, events).await;
    let lane = read_lane(&server, &org).await;
    assert_eq!(lane["organization"], org.organization);
    assert_eq!(lane["phases"][0]["phase"], 1);
    let query = [("organization", org.organization.as_str())];
    let stored = client::list_lane_events(&server, &org.token, LANE, &query).await;
    let stored: Value = stored.json().await.unwrap();
    assert_eq!(stored[0]["organization"], org.organization);
}

#[tokio::test]
async fn a_lane_event_without_organization_of_a_user_in_two_organizations_answers_400() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    join_second_organization(&server, &org.token, "Other").await;
    let events = json!([without_organization_field(opened(&org))]);
    let response = client::record_events(&server, &org.token, &events).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["organizations"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn an_event_that_is_not_a_lane_event_does_not_become_one_without_organization() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    let events = json!([event("lane.unknown", json!({ "lane": LANE }))]);
    let response = client::record_events(&server, &org.token, &events).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

async fn tracker_changes_of(server: &TestServer) -> i64 {
    sqlx::query_scalar(
        "select (select count(*) from tracker_status_changes)
              + (select count(*) from events where type = 'task.tracker_status_changed')",
    )
    .fetch_one(&server.db)
    .await
    .unwrap()
}

#[tokio::test]
async fn a_task_of_a_lane_that_never_started_closes_like_any_closed_task() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_with_task_in_started_phase(&server, &org, "TEN-1").await;
    post_ok(&server, &org, vec![task_added(&org, 1, "TEN-2")]).await;
    post_ok(&server, &org, vec![after_added(&org, "TEN-2", "TEN-1")]).await;

    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-1")],
    )
    .await;

    let lane = read_lane(&server, &org).await;
    assert_eq!(task_of(&lane, "TEN-1")["state"], "closed");
    assert_eq!(tracker_changes_of(&server).await, 1);
    let state = client::fold_task(
        &server,
        &org.token,
        "TEN-1",
        &[("project", &org.project[..]), ("full_checks", "false")],
    )
    .await;
    assert_eq!(state.status(), StatusCode::OK);
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.started", "TEN-2")],
    )
    .await;
    post_ok(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-2")],
    )
    .await;
    post_ok(&server, &org, vec![phase_finished(&org)]).await;
    let again = refusal_of(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-1")],
    )
    .await;
    assert_eq!(again["code"], "event-refused");
}

#[tokio::test]
async fn a_task_that_tenport_does_not_know_is_not_closed() {
    let server = TestServer::start().await;
    let org = org(&server, "Wegobi", "enojen").await;
    lane_with_task_in_started_phase(&server, &org, "TEN-1").await;
    let refused = refusal_of(
        &server,
        &org,
        vec![task_event(&org, "task.closed", "TEN-9")],
    )
    .await;
    assert_eq!(refused["code"], "event-refused");
    assert_eq!(tracker_changes_of(&server).await, 0);
}
