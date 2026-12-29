use std::collections::BTreeSet;

use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::FakeCluster;
use tenport_server::http::Limits;
use uuid::Uuid;

use crate::client;
use crate::runs::{organization_of, project_of};
use crate::server::TestServer;
use crate::stored_events::{TaskScope, stored_events};

const AT: &str = "2026-12-08T10:00:00Z";
const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const CARD: &str = "$CARD";
const FILLED_IN_BY_TENPORT: &[&str] = &["organization"];
const OPENAPI: &str = include_str!("../../openapi.json");

enum Effect {
    TaskState(&'static str, Value),
    TaskEvents,
    Lane(&'static str, Value),
    LaneEvents,
    Refused,
}

struct Case {
    kind: &'static str,
    before: Vec<(&'static str, Value)>,
    fields: Value,
    shown_only: &'static [&'static str],
    effect: Effect,
}

fn case(kind: &'static str, fields: Value, effect: Effect) -> Case {
    Case {
        kind,
        before: Vec::new(),
        fields,
        shown_only: &[],
        effect,
    }
}

impl Case {
    fn after(mut self, before: Vec<(&'static str, Value)>) -> Self {
        self.before = before;
        self
    }

    fn shown_only(mut self, keys: &'static [&'static str]) -> Self {
        self.shown_only = keys;
        self
    }
}

struct Context {
    token: Token,
    organization: String,
    project: String,
}

fn task_cases() -> Vec<Case> {
    let state = Effect::TaskState;
    let started = vec![("session.started", json!({ "session": "s1" }))];
    let card_opened = vec![(
        "card.opened",
        json!({ "question": "q?", "options": ["a"], "id": CARD }),
    )];
    vec![
        case(
            "task.created",
            json!({ "title": "t", "url": "https://github.com/enojen/tenport/issues/1" }),
            Effect::TaskEvents,
        ),
        case("task.started", json!({}), Effect::TaskEvents),
        case("task.closed", json!({}), Effect::TaskEvents).after(vec![("task.started", json!({}))]),
        case("task.deleted", json!({}), Effect::Refused),
        case(
            "session.started",
            json!({ "session": "s1" }),
            state("/state/running_sessions", json!(["s1"])),
        ),
        case(
            "session.stopped",
            json!({ "session": "s1" }),
            state("/state/running_sessions", json!([])),
        )
        .after(started),
        case(
            "intent.written",
            json!({ "goal": "g", "behaviours": ["b"], "new_files": [] }),
            state("/state/intent/goal", json!("g")),
        ),
        case(
            "decision.made",
            json!({ "text": "d" }),
            state("/state/decisions", json!(["d"])),
        ),
        case(
            "note.added",
            json!({ "text": "n" }),
            state("/state/last_note", json!("n")),
        ),
        case(
            "check.finished",
            json!({ "sha": SHA, "tier": "fast", "ok": true, "summary": "all pass" }),
            state("/state/last_check/summary", json!("all pass")),
        ),
        case(
            "proof.recorded",
            json!({ "behaviour": "b", "file": "f", "test": "t", "failure": "x" }),
            state("/state/proofs/0/behaviour", json!("b")),
        ),
        case(
            "review.finished",
            json!({ "items": [], "new_words": [], "findings": [] }),
            state("/state/reviews/0/items", json!([])),
        ),
        case(
            "try.written",
            json!({ "scenarios": ["s"] }),
            state("/state/try_record/scenarios", json!(["s"])),
        ),
        case("gate.passed", json!({ "sha": SHA }), Effect::Refused),
        case(
            "try.finished",
            json!({ "sha": SHA, "errors": ["e"] }),
            state("/state/try_runs/0/errors", json!(["e"])),
        ),
        case("try.call_made", json!({}), Effect::TaskEvents),
        case("try.command_run", json!({}), Effect::TaskEvents),
        case("try.db_queried", json!({}), Effect::TaskEvents),
        case("try.logs_read", json!({}), Effect::TaskEvents),
        case(
            "try.scenario_finished",
            json!({ "sha": SHA, "scenario": 1, "errors": ["e"] }),
            state("/state/scenario_reports_since_gate/0/errors", json!(["e"])),
        ),
        case(
            "runtime.failed",
            json!({ "sha": SHA, "reason": "r" }),
            state("/state/runtime_failures/0/reason", json!("r")),
        ),
        case(
            "step.run_started",
            json!({ "step": "check", "run": "check-run-1" }),
            Effect::Refused,
        ),
        case(
            "step.run_failed",
            json!({ "step": "check", "reason": "r" }),
            Effect::Refused,
        ),
        case("pr.opened", json!({}), Effect::Refused),
        case("pr.changed", json!({ "number": 1 }), Effect::Refused),
        case(
            "card.opened",
            json!({ "question": "q?", "options": ["a"] }),
            state("/state/cards/0/question", json!("q?")),
        ),
        case(
            "card.answered",
            json!({ "card": CARD, "answer": "a" }),
            state("/state/cards/0/answer", json!("a")),
        )
        .after(card_opened),
        case("card.expired", json!({}), Effect::TaskEvents),
        case(
            "task.tracker_status_changed",
            json!({ "event": CARD, "status": "done", "result": "ok" }),
            Effect::Refused,
        ),
        case(
            "task.commit_status_written",
            json!({
                "event": CARD, "sha": SHA, "context": "c", "state": "success", "result": "ok"
            }),
            Effect::Refused,
        ),
    ]
}

fn lane_cases(project: &str) -> Vec<Case> {
    let opened = ("lane.opened", json!({ "goal": "g" }));
    let planned = (
        "lane.phase_planned",
        json!({ "phase": 1, "name": "n", "done_when": "d" }),
    );
    let phase_started = ("lane.phase_started", json!({ "phase": 1 }));
    let added = |task: &str| {
        (
            "lane.task_added",
            json!({ "phase": 1, "project": project, "task": task }),
        )
    };
    let after = json!({
        "project": project, "task": "$NAME-2", "on_project": project, "on_task": "$NAME-1"
    });
    let two_tasks = vec![
        opened.clone(),
        planned.clone(),
        added("$NAME-1"),
        added("$NAME-2"),
    ];
    let lane = Effect::Lane;
    vec![
        case(
            "lane.opened",
            json!({ "goal": "g" }),
            lane("/goal", json!("g")),
        ),
        case(
            "lane.closed",
            json!({ "reason": "r" }),
            lane("/close_reason", json!("r")),
        )
        .after(vec![opened.clone()]),
        case(
            "lane.phase_planned",
            json!({ "phase": 1, "name": "n", "done_when": "d" }),
            lane("/phases/0/name", json!("n")),
        )
        .after(vec![opened.clone()]),
        case(
            "lane.phase_started",
            json!({ "phase": 1 }),
            lane("/phases/0/state", json!("started")),
        )
        .after(vec![opened.clone(), planned.clone()]),
        case(
            "lane.phase_finished",
            json!({ "phase": 1, "evidence": "e" }),
            lane("/phases/0/state", json!("finished")),
        )
        .after(vec![opened.clone(), planned.clone(), phase_started]),
        case(
            "lane.phase_skipped",
            json!({ "phase": 1, "reason": "r" }),
            lane("/phases/0/state", json!("skipped")),
        )
        .after(vec![opened.clone(), planned.clone()]),
        case(
            "lane.task_added",
            json!({ "phase": 1, "project": project, "task": "$NAME-1" }),
            lane("/phases/0/tasks/0/task", json!("$NAME-1")),
        )
        .after(vec![opened.clone(), planned.clone()]),
        case(
            "lane.task_after_added",
            after.clone(),
            lane("/phases/0/tasks/1/after/0/task", json!("$NAME-1")),
        )
        .after(two_tasks.clone()),
        case(
            "lane.task_after_removed",
            after.clone(),
            lane("/phases/0/tasks/1/after", json!([])),
        )
        .after([two_tasks, vec![("lane.task_after_added", after)]].concat()),
        case(
            "lane.decision_made",
            json!({ "text": "d" }),
            lane("/decisions/0/text", json!("d")),
        )
        .after(vec![opened.clone()]),
        case("lane.note_added", json!({}), Effect::LaneEvents).after(vec![opened.clone()]),
        case(
            "lane.handoff_written",
            json!({ "summary": "s" }),
            lane("/handoff/summary", json!("s")),
        )
        .shown_only(&["summary"])
        .after(vec![opened]),
    ]
}

fn openapi_event_kinds() -> BTreeSet<String> {
    let api: Value = serde_json::from_str(OPENAPI).unwrap();
    let schemas = &api["components"]["schemas"];
    ["TasksEvent", "LanesEvent"]
        .iter()
        .flat_map(|name| schemas[name]["oneOf"].as_array().unwrap())
        .map(|variant| {
            variant["allOf"][1]["properties"]["type"]["enum"][0]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn openapi_required_fields(kind: &str) -> BTreeSet<String> {
    let api: Value = serde_json::from_str(OPENAPI).unwrap();
    let schemas = &api["components"]["schemas"];
    ["TasksEvent", "LanesEvent"]
        .iter()
        .flat_map(|name| schemas[name]["oneOf"].as_array().unwrap())
        .filter(|variant| variant["allOf"][1]["properties"]["type"]["enum"][0] == kind)
        .flat_map(|variant| {
            let reference = variant["allOf"][0]["$ref"].as_str().unwrap();
            let schema = &schemas[reference.rsplit('/').next().unwrap()];
            schema["required"].as_array().unwrap().clone()
        })
        .map(|field| field.as_str().unwrap().to_owned())
        .collect()
}

fn is_lane_kind(kind: &str) -> bool {
    kind.starts_with("lane.")
}

fn scope_fields(ctx: &Context, kind: &str, task: &str, lane: &str) -> Value {
    if is_lane_kind(kind) {
        return json!({ "organization": ctx.organization, "lane": lane });
    }
    json!({ "project": ctx.project, "task": task })
}

fn card_id_of(name: &str) -> String {
    let number = name.bytes().fold(1u128, |acc, byte| {
        acc.wrapping_mul(257).wrapping_add(u128::from(byte))
    });
    Uuid::from_u128(number | (7 << 76) | (2 << 62)).to_string()
}

fn event_of(ctx: &Context, kind: &str, fields: &Value, name: &str) -> Value {
    let mut event = scope_fields(ctx, kind, name, name);
    let object = event.as_object_mut().unwrap();
    object.insert("id".to_owned(), json!(Uuid::now_v7().to_string()));
    object.insert("at".to_owned(), json!(AT));
    object.insert("type".to_owned(), json!(kind));
    object.extend(fields.as_object().unwrap().clone());
    let card = card_id_of(name);
    serde_json::from_str(
        &event
            .to_string()
            .replace(CARD, &card)
            .replace("$NAME", name),
    )
    .unwrap()
}

async fn post(server: &TestServer, ctx: &Context, event: Value) -> StatusCode {
    client::record_events(server, &ctx.token, &json!([event]))
        .await
        .status()
}

async fn stored_count(server: &TestServer, ctx: &Context, kind: &str, name: &str) -> usize {
    if is_lane_kind(kind) {
        let query = [("organization", ctx.organization.as_str())];
        let response = client::list_lane_events(server, &ctx.token, name, &query).await;
        if response.status() != StatusCode::OK {
            return 0;
        }
        let events: Vec<Value> = response.json().await.unwrap();
        return events.len();
    }
    let scope = TaskScope {
        token: &ctx.token,
        project: &ctx.project,
        task: name,
    };
    stored_events(server, &scope).await.len()
}

async fn stored_kinds(server: &TestServer, ctx: &Context, kind: &str, name: &str) -> Vec<String> {
    if is_lane_kind(kind) {
        let query = [("organization", ctx.organization.as_str())];
        let response = client::list_lane_events(server, &ctx.token, name, &query).await;
        let events: Vec<Value> = response.json().await.unwrap();
        return events
            .iter()
            .map(|event| event["type"].as_str().unwrap().to_owned())
            .collect();
    }
    let scope = TaskScope {
        token: &ctx.token,
        project: &ctx.project,
        task: name,
    };
    let events = stored_events(server, &scope).await;
    events
        .iter()
        .map(|event| event["type"].as_str().unwrap().to_owned())
        .collect()
}

async fn read_effect_source(
    server: &TestServer,
    ctx: &Context,
    effect: &Effect,
    name: &str,
) -> Value {
    match effect {
        Effect::TaskState(..) => {
            let query = [
                ("project", ctx.project.as_str()),
                ("head", SHA),
                ("clean", "true"),
                ("full_checks", "true"),
            ];
            let response = client::fold_task(server, &ctx.token, name, &query).await;
            assert_eq!(response.status(), StatusCode::OK);
            response.json().await.unwrap()
        }
        Effect::Lane(..) => {
            let query = [("organization", ctx.organization.as_str())];
            let response = client::read_lane(server, &ctx.token, name, &query).await;
            assert_eq!(response.status(), StatusCode::OK);
            response.json().await.unwrap()
        }
        _ => Value::Null,
    }
}

async fn assert_effect(server: &TestServer, ctx: &Context, case: &Case, name: &str) {
    let kind = case.kind;
    match &case.effect {
        Effect::TaskState(pointer, expected) | Effect::Lane(pointer, expected) => {
            let source = read_effect_source(server, ctx, &case.effect, name).await;
            let expected: Value =
                serde_json::from_str(&expected.to_string().replace("$NAME", name)).unwrap();
            assert_eq!(
                source.pointer(pointer),
                Some(&expected),
                "{kind}: {pointer} in {source}"
            );
        }
        Effect::TaskEvents | Effect::LaneEvents => {
            let kinds = stored_kinds(server, ctx, kind, name).await;
            assert!(
                kinds.iter().any(|stored| stored == kind),
                "{kind}: {kinds:?}"
            );
        }
        Effect::Refused => {}
    }
}

async fn run_case(server: &TestServer, ctx: &Context, case: &Case, name: &str) {
    let kind = case.kind;
    for (before_kind, fields) in &case.before {
        let status = post(server, ctx, event_of(ctx, before_kind, fields, name)).await;
        assert_eq!(status, StatusCode::OK, "{kind}: setup {before_kind}");
    }
    let stored_before = stored_count(server, ctx, kind, name).await;
    let event = event_of(ctx, kind, &case.fields, name);
    if matches!(case.effect, Effect::Refused) {
        let refused = post(server, ctx, event).await;
        assert_eq!(refused, StatusCode::BAD_REQUEST, "{kind} is refused");
        assert_eq!(stored_count(server, ctx, kind, name).await, stored_before);
        return;
    }
    assert_eq!(post(server, ctx, event).await, StatusCode::OK, "{kind}");
    assert_effect(server, ctx, case, name).await;
    let stored_after = stored_count(server, ctx, kind, name).await;
    assert!(stored_after > stored_before, "{kind} is stored");
}

async fn run_without_each_field(server: &TestServer, ctx: &Context, case: &Case, name: &str) {
    let kind = case.kind;
    let full = event_of(ctx, kind, &case.fields, name);
    let needed = full.as_object().unwrap().keys().filter(|key| {
        !["id", "at", "type"].contains(&key.as_str())
            && !FILLED_IN_BY_TENPORT.contains(&key.as_str())
            && !case.shown_only.contains(&key.as_str())
    });
    for field in needed {
        let mut broken = full.clone();
        broken.as_object_mut().unwrap().remove(field);
        let rest = format!("{name}-without-{}", field.replace('_', "-"));
        replace_name(&mut broken, name, &rest);
        for (before_kind, fields) in &case.before {
            let status = post(server, ctx, event_of(ctx, before_kind, fields, &rest)).await;
            assert_eq!(status, StatusCode::OK, "{kind}: setup {before_kind}");
        }
        let stored_before = stored_count(server, ctx, kind, &rest).await;
        let status = post(server, ctx, broken).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{kind} without {field}");
        assert_eq!(
            stored_count(server, ctx, kind, &rest).await,
            stored_before,
            "{kind} without {field} stored something"
        );
    }
}

fn replace_name(event: &mut Value, from: &str, to: &str) {
    let object = event.as_object_mut().unwrap();
    for key in ["task", "lane"] {
        if object.get(key) == Some(&json!(from)) {
            object.insert(key.to_owned(), json!(to));
        }
    }
}

async fn server_for_many_calls() -> TestServer {
    let limits = Limits {
        requests_per_second: 10_000,
        request_burst: 10_000,
        ..Limits::default()
    };
    TestServer::start_with(FakeCluster::default(), limits).await
}

async fn context(server: &TestServer) -> Context {
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = project_of(server, &token).await;
    let organization = organization_of(server, &token).await;
    Context {
        token,
        organization,
        project,
    }
}

fn all_cases(ctx: &Context) -> Vec<Case> {
    let mut cases = task_cases();
    cases.extend(lane_cases(&ctx.project));
    cases
}

fn name_of(index: usize) -> String {
    format!("case-{}", 100 + index)
}

#[tokio::test]
async fn every_event_type_of_openapi_json_has_a_case() {
    let server = server_for_many_calls().await;
    let ctx = context(&server).await;
    let covered: BTreeSet<String> = all_cases(&ctx)
        .iter()
        .map(|case| case.kind.to_owned())
        .collect();
    let missing: Vec<_> = openapi_event_kinds()
        .difference(&covered)
        .cloned()
        .collect();
    assert!(missing.is_empty(), "no case for: {missing:?}");
    let unknown: Vec<_> = covered
        .difference(&openapi_event_kinds())
        .cloned()
        .collect();
    assert!(unknown.is_empty(), "not in openapi.json: {unknown:?}");
}

#[tokio::test]
async fn a_case_sends_every_field_that_openapi_json_marks_as_required() {
    let server = server_for_many_calls().await;
    let ctx = context(&server).await;
    for case in all_cases(&ctx) {
        let sent = event_of(&ctx, case.kind, &case.fields, "$NAME-1");
        let sent: BTreeSet<String> = sent.as_object().unwrap().keys().cloned().collect();
        let required = openapi_required_fields(case.kind);
        let absent: Vec<_> = required.difference(&sent).collect();
        assert!(absent.is_empty(), "{}: sends no {absent:?}", case.kind);
    }
}

#[tokio::test]
async fn an_event_with_only_its_needed_fields_has_its_effect() {
    let server = server_for_many_calls().await;
    let ctx = context(&server).await;
    for (index, case) in all_cases(&ctx).iter().enumerate() {
        run_case(&server, &ctx, case, &name_of(index)).await;
    }
}

#[tokio::test]
async fn an_event_without_a_needed_field_is_refused_and_stores_nothing() {
    let server = server_for_many_calls().await;
    let ctx = context(&server).await;
    for (index, case) in all_cases(&ctx).iter().enumerate() {
        run_without_each_field(&server, &ctx, case, &name_of(index)).await;
    }
}
