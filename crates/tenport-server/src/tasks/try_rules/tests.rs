use serde_json::{Value, json};
use time::OffsetDateTime;

use super::*;
use crate::events::EventId;
use crate::tasks::Reported;
use crate::tasks::state::fold;

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const OTHER: &str = "1111111111111111111111111111111111111111";

fn event(kind: &str, fields: Value) -> Reported {
    let mut body = json!({ "type": kind, "project": "k7f3qa", "task": "TEN-1" });
    let fields = fields.as_object().unwrap().clone();
    body.as_object_mut().unwrap().extend(fields);
    Reported {
        id: EventId::now(),
        at: OffsetDateTime::now_utc(),
        event: serde_json::from_value(body).unwrap(),
    }
}

fn sha(raw: &str) -> CommitSha {
    CommitSha::parse(raw).unwrap()
}

fn scenarios(texts: &[&str]) -> Reported {
    event("try.written", json!({ "scenarios": texts }))
}

fn gate(at: &str) -> Reported {
    event("gate.passed", json!({ "sha": at }))
}

fn call_of_scenario(scenario: i64) -> Reported {
    event(
        "try.call_made",
        json!({
            "sha": SHA, "method": "GET", "path": "/items", "body": null, "status": 200,
            "answer": "[]", "started_at": "2026-12-09T10:00:00Z", "duration_ms": 3,
            "scenario": scenario
        }),
    )
}

fn logs_of_scenario(scenario: i64) -> Reported {
    event(
        "try.logs_read",
        json!({ "sha": SHA, "since": null, "lines": [], "scenario": scenario }),
    )
}

fn scenario_report(at: &str, scenario: i64) -> Reported {
    event(
        "try.scenario_finished",
        json!({ "sha": at, "scenario": scenario, "text": "t", "ok": true, "errors": [] }),
    )
}

fn try_run(at: &str) -> Reported {
    event(
        "try.finished",
        json!({ "sha": at, "ok": true, "errors": [] }),
    )
}

fn refusal(before: &[Reported], sent: &Reported) -> Option<TryRefusal> {
    fold(before).try_refusal(&sent.event)
}

#[test]
fn a_scenario_report_needs_a_record_of_its_scenario_since_the_last_gate() {
    let before = [
        scenarios(&["list the items"]),
        call_of_scenario(1),
        gate(SHA),
        call_of_scenario(2),
    ];
    assert_eq!(
        refusal(&before, &scenario_report(SHA, 1)),
        Some(TryRefusal::ScenarioWithoutRecords { scenario: 1 })
    );
    let with_logs = [gate(SHA), logs_of_scenario(1)];
    assert_eq!(refusal(&with_logs, &scenario_report(SHA, 1)), None);
    let with_call = [gate(SHA), call_of_scenario(1)];
    assert_eq!(refusal(&with_call, &scenario_report(SHA, 1)), None);
}

#[test]
fn a_try_run_needs_a_report_of_each_scenario_at_its_sha() {
    let before = [
        scenarios(&["list the items", "add an item", "remove an item"]),
        gate(SHA),
        scenario_report(SHA, 1),
        scenario_report(OTHER, 2),
    ];
    assert_eq!(
        refusal(&before, &try_run(SHA)),
        Some(TryRefusal::UnreportedScenarios {
            sha: sha(SHA),
            scenarios: vec![2, 3],
        })
    );
    let reported = [
        scenarios(&["list the items"]),
        gate(SHA),
        scenario_report(SHA, 1),
    ];
    assert_eq!(refusal(&reported, &try_run(SHA)), None);
}

#[test]
fn a_second_try_run_for_one_sha_is_refused() {
    let before = [try_run(SHA)];
    assert_eq!(
        refusal(&before, &try_run(SHA)),
        Some(TryRefusal::TryFinished { sha: sha(SHA) })
    );
    assert_eq!(refusal(&before, &try_run(OTHER)), None);
}

#[test]
fn an_event_without_the_fields_of_a_rule_and_other_events_pass() {
    let no_scenario = event("try.scenario_finished", json!({ "sha": SHA, "text": "t" }));
    assert_eq!(refusal(&[], &no_scenario), None);
    assert_eq!(refusal(&[], &gate(SHA)), None);
    assert_eq!(refusal(&[], &call_of_scenario(1)), None);
}
