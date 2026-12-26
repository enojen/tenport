use serde_json::{Value, json};
use time::OffsetDateTime;

use super::*;
use crate::events::EventId;
use crate::tasks::model::CheckTier;

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const OTHER: &str = "1111111111111111111111111111111111111111";
const THIRD: &str = "2222222222222222222222222222222222222222";
const NEW_COMMIT: &str = "3333333333333333333333333333333333333333";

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

fn worktree(head: &str, clean: bool) -> WorktreeHead {
    WorktreeHead {
        head: sha(head),
        clean,
    }
}

fn intent(behaviours: &[&str]) -> Reported {
    event(
        "intent.written",
        json!({ "goal": "g", "behaviours": behaviours, "new_files": ["a.ts"] }),
    )
}

fn proof(behaviour: &str) -> Reported {
    event(
        "proof.recorded",
        json!({ "behaviour": behaviour, "file": "a.test.ts", "test": "t1", "failure": "f1" }),
    )
}

fn check(tier: &str, ok: bool, at: &str) -> Reported {
    event(
        "check.finished",
        json!({ "sha": at, "tier": tier, "ok": ok, "summary": "s" }),
    )
}

fn made_before(mut reported: Reported, minutes: i64) -> Reported {
    reported.at -= time::Duration::minutes(minutes);
    reported
}

fn full_check(ok: bool, at: &str) -> Reported {
    check("full", ok, at)
}

fn note(text: &str) -> Reported {
    event("note.added", json!({ "text": text }))
}

fn decision(text: &str) -> Reported {
    event("decision.made", json!({ "text": text }))
}

fn no_try() -> Reported {
    event("try.written", json!({ "none": true, "reason": "a CLI" }))
}

fn scenarios(scenarios: &[&str]) -> Reported {
    event("try.written", json!({ "scenarios": scenarios }))
}

fn review() -> Reported {
    event(
        "review.finished",
        json!({ "items": [], "new_words": [], "findings": [] }),
    )
}

fn review_at(at: &str) -> Reported {
    event(
        "review.finished",
        json!({ "items": [], "new_words": [], "findings": [], "sha": at }),
    )
}

fn agent_review(agent: &str, report: Value) -> Reported {
    let mut fields = json!({ "new_words": [], "findings": [], "agent": agent });
    let report = report.as_object().unwrap().clone();
    fields.as_object_mut().unwrap().extend(report);
    event("review.finished", fields)
}

fn gate(at: &str) -> Reported {
    event("gate.passed", json!({ "sha": at }))
}

fn pull_request() -> Reported {
    event("pr.opened", json!({ "number": 7 }))
}

fn try_run(at: &str, ok: bool, errors: &[&str]) -> Reported {
    event(
        "try.finished",
        json!({ "sha": at, "ok": ok, "errors": errors }),
    )
}

fn runtime_failure(at: &str, reason: &str) -> Reported {
    event("runtime.failed", json!({ "sha": at, "reason": reason }))
}

fn card_opened() -> Reported {
    event(
        "card.opened",
        json!({ "question": "q?", "options": ["a", "b"] }),
    )
}

fn card_answered(card: &Reported) -> Reported {
    event(
        "card.answered",
        json!({ "card": card.id.to_string(), "answer": "a" }),
    )
}

fn session_started(session: &str) -> Reported {
    event(
        "session.started",
        json!({ "session": session, "source": "startup" }),
    )
}

fn session_stopped(session: &str) -> Reported {
    event(
        "session.stopped",
        json!({ "session": session, "reason": "other" }),
    )
}

fn ready_events() -> Vec<Reported> {
    vec![
        intent(&["b1", "b2"]),
        proof("b1"),
        proof("b2"),
        check("fast", true, SHA),
        review(),
        no_try(),
        note("n"),
    ]
}

fn with(events: &[Reported], more: &[Reported]) -> Vec<Reported> {
    events.iter().chain(more).cloned().collect()
}

fn step_of(events: &[Reported]) -> NextStep {
    fold(events).next_step(true)
}

#[test]
fn the_fold_of_no_events_is_empty_and_names_every_field_in_snake_case() {
    let state = fold(&[]);
    assert_eq!(
        serde_json::to_value(&state).unwrap(),
        json!({
            "intent": null,
            "decisions": [],
            "proofs": [],
            "last_check": null,
            "last_fast_check": null,
            "last_full_check": null,
            "full_check_since_gate": null,
            "last_note": null,
            "try_record": null,
            "try_runs": [],
            "runtime_failures": [],
            "try_runs_since_gate": [],
            "scenario_reports_since_gate": [],
            "try_record_times_since_gate": [],
            "recorded_scenarios_since_gate": [],
            "runtime_failures_since_gate": [],
            "reviews": [],
            "gates": [],
            "cards": [],
            "running_sessions": [],
            "review_since_gate": false,
            "pull_request_since_gate": false,
            "runs_on": "local",
            "base": null,
            "worktree": null
        })
    );
}

#[test]
fn the_fold_keeps_the_last_intent_every_decision_and_proof_the_last_check_and_note_try_and_every_gate()
 {
    let old_intent = event(
        "intent.written",
        json!({ "goal": "old", "behaviours": [], "new_files": [] }),
    );
    let events = [
        old_intent,
        intent(&["b1", "b2"]),
        decision("d1"),
        proof("b1"),
        decision("d2"),
        check("fast", false, SHA),
        check("fast", true, SHA),
        note("n1"),
        note("n2"),
        no_try(),
        review(),
        gate(OTHER),
        gate(SHA),
    ];
    let state = serde_json::to_value(fold(&events)).unwrap();
    let green = json!({ "sha": SHA, "tier": "fast", "ok": true, "summary": "s" });
    assert_eq!(
        state["intent"],
        json!({ "goal": "g", "behaviours": ["b1", "b2"], "new_files": ["a.ts"] })
    );
    assert_eq!(state["decisions"], json!(["d1", "d2"]));
    assert_eq!(
        state["proofs"],
        json!([{ "behaviour": "b1", "file": "a.test.ts", "test": "t1", "failure": "f1" }])
    );
    assert_eq!(state["last_check"], green);
    assert_eq!(state["last_fast_check"], green);
    assert_eq!(state["last_note"], json!("n2"));
    assert_eq!(
        state["try_record"],
        json!({ "none": true, "reason": "a CLI" })
    );
    assert_eq!(
        state["reviews"],
        json!([{ "items": [], "new_words": [], "findings": [] }])
    );
    assert_eq!(state["gates"], json!([OTHER, SHA]));
    assert_eq!(state["review_since_gate"], json!(false));
}

#[test]
fn a_review_finished_and_a_pr_opened_count_since_the_last_gate_passed_only() {
    let since = |events: &[Reported]| {
        let state = fold(events);
        (
            state.since_gate.review_since_gate,
            state.since_gate.pull_request_since_gate,
        )
    };
    assert_eq!(since(&[review()]), (true, false));
    assert_eq!(since(&[review(), gate(SHA)]), (false, false));
    assert_eq!(since(&[review(), gate(SHA), pull_request()]), (false, true));
}

#[test]
fn the_fold_keeps_every_review_with_its_items_words_findings_text_and_sha() {
    let first = event(
        "review.finished",
        json!({
            "items": [{ "file": "a.ts", "lines": "3-4", "reason": "returns the old slot" }],
            "new_words": [{ "word": "slot", "meaning": "a free time of a room" }],
            "findings": []
        }),
    );
    let second = event(
        "review.finished",
        json!({
            "items": [],
            "new_words": [],
            "findings": [{ "title": "t", "why": "w", "what": "x", "done": "d" }],
            "text": "t",
            "sha": SHA
        }),
    );
    let state = serde_json::to_value(fold(&[first, second])).unwrap();
    assert_eq!(
        state["reviews"],
        json!([
            {
                "items": [{ "file": "a.ts", "lines": "3-4", "reason": "returns the old slot" }],
                "new_words": [{ "word": "slot", "meaning": "a free time of a room" }],
                "findings": []
            },
            {
                "items": [],
                "new_words": [],
                "findings": [{ "title": "t", "why": "w", "what": "x", "done": "d" }],
                "text": "t",
                "sha": SHA
            }
        ])
    );
}

#[test]
fn the_gate_has_no_gap_when_every_record_is_there_the_worktree_is_clean_and_the_fast_check_is_green_at_head()
 {
    let state = fold(&ready_events());
    assert_eq!(state.gate_gaps(&worktree(SHA, true)), vec![]);
}

#[test]
fn the_gaps_of_the_gate_come_in_the_order_of_the_work() {
    let gaps = fold(&[]).gate_gaps(&worktree(SHA, false));
    assert_eq!(
        gaps,
        vec![
            GateGap::Intent,
            GateGap::CleanWorktree,
            GateGap::FastCheck,
            GateGap::Review,
            GateGap::Try,
            GateGap::Note
        ]
    );
    assert_eq!(
        serde_json::to_value(&gaps).unwrap(),
        json!([
            "intent",
            "clean-worktree",
            "fast-check",
            "review",
            "try",
            "note"
        ])
    );
}

#[test]
fn a_behaviour_of_the_intent_without_a_proof_is_the_proof_gap() {
    let unproved = fold(&[intent(&["b1", "b2"]), proof("b1")]);
    assert!(
        unproved
            .gate_gaps(&worktree(SHA, true))
            .contains(&GateGap::Proof)
    );
    let proved = fold(&[intent(&["b1"]), proof("b1")]);
    assert!(
        !proved
            .gate_gaps(&worktree(SHA, true))
            .contains(&GateGap::Proof)
    );
}

#[test]
fn a_last_fast_check_that_is_red_of_another_sha_or_missing_is_the_fast_check_gap() {
    let without_fast_check: Vec<Reported> = ready_events()
        .into_iter()
        .filter(|reported| reported.event.kind() != "check.finished")
        .collect();
    let red = with(&without_fast_check, &[check("fast", false, SHA)]);
    let old = with(&without_fast_check, &[check("fast", true, OTHER)]);
    for events in [red, old, without_fast_check] {
        assert_eq!(
            fold(&events).gate_gaps(&worktree(SHA, true)),
            vec![GateGap::FastCheck]
        );
    }
}

#[test]
fn a_check_that_comes_late_does_not_take_the_place_of_a_check_made_after_it() {
    let late_fast = made_before(check("fast", false, SHA), 5);
    let late_full = made_before(full_check(true, SHA), 5);
    let events = with(
        &ready_events(),
        &[full_check(false, SHA), late_fast, late_full],
    );
    let state = fold(&events);
    assert!(state.last_fast_check.as_ref().unwrap().ok);
    assert!(!state.last_full_check.as_ref().unwrap().ok);
    assert!(!state.since_gate.full_check_since_gate.as_ref().unwrap().ok);
    let last = state.last_check.as_ref().unwrap();
    assert_eq!((last.tier, last.ok), (CheckTier::Full, false));
    assert_eq!(state.gate_gaps(&worktree(SHA, true)), vec![]);
}

#[test]
fn a_full_check_after_a_green_fast_check_at_head_is_the_last_check_and_the_fast_check_still_counts()
{
    let state = fold(&with(&ready_events(), &[full_check(false, SHA)]));
    let last = state.last_check.as_ref().unwrap();
    assert_eq!((last.tier, last.ok), (CheckTier::Full, false));
    let fast = state.last_fast_check.as_ref().unwrap();
    assert_eq!((fast.tier, fast.ok), (CheckTier::Fast, true));
    assert_eq!(state.gate_gaps(&worktree(SHA, true)), vec![]);
}

#[test]
fn a_gate_passed_takes_the_review_away_the_next_gate_needs_a_new_review_finished() {
    let gated = fold(&with(&ready_events(), &[gate(SHA)]));
    assert_eq!(
        gated.gate_gaps(&worktree(NEW_COMMIT, true)),
        vec![GateGap::FastCheck, GateGap::Review]
    );
}

#[test]
fn after_a_gate_passed_a_review_of_the_same_head_still_counts() {
    let mut events = ready_events();
    events[4] = review_at(SHA);
    let gated = fold(&with(&events, &[gate(SHA)]));
    assert_eq!(gated.gate_gaps(&worktree(SHA, true)), vec![]);
    assert_eq!(
        gated.gate_gaps(&worktree(NEW_COMMIT, true)),
        vec![GateGap::FastCheck, GateGap::Review]
    );
}

#[test]
fn after_a_gate_passed_a_review_with_no_sha_does_not_count() {
    let gated = fold(&with(&ready_events(), &[gate(SHA)]));
    assert_eq!(gated.gate_gaps(&worktree(SHA, true)), vec![GateGap::Review]);
}

#[test]
fn the_next_step_is_the_worker_before_a_gate_check_after_it_then_pr_worker_or_none() {
    let green = full_check(true, SHA);
    assert_eq!(step_of(&[]), NextStep::Worker);
    assert_eq!(step_of(&[review()]), NextStep::Worker);
    assert_eq!(step_of(&[gate(SHA)]), NextStep::Check);
    assert_eq!(
        step_of(&[gate(SHA), full_check(true, OTHER)]),
        NextStep::Check
    );
    assert_eq!(step_of(&[gate(SHA), green.clone()]), NextStep::PrWorker);
    assert_eq!(step_of(&[green.clone(), gate(SHA)]), NextStep::PrWorker);
    assert_eq!(
        step_of(&[gate(SHA), full_check(false, SHA)]),
        NextStep::Worker
    );
    assert_eq!(
        step_of(&[gate(SHA), green.clone(), pull_request()]),
        NextStep::None
    );
    assert_eq!(
        step_of(&[gate(SHA), green, pull_request(), gate(OTHER)]),
        NextStep::Check
    );
}

#[test]
fn the_names_of_the_steps_are_the_names_tenbox_uses() {
    let steps = [
        NextStep::Worker,
        NextStep::Check,
        NextStep::Try,
        NextStep::PrWorker,
        NextStep::None,
    ];
    assert_eq!(
        serde_json::to_value(steps).unwrap(),
        json!(["worker", "check", "try", "pr-worker", "none"])
    );
}

#[test]
fn a_gate_at_the_same_sha_after_a_red_full_check_gives_check_then_the_step_after_a_green_one() {
    let red = [gate(SHA), full_check(false, SHA)];
    assert_eq!(step_of(&red), NextStep::Worker);
    assert_eq!(step_of(&with(&red, &[gate(SHA)])), NextStep::Check);
    assert_eq!(
        step_of(&with(&red, &[gate(SHA), full_check(true, SHA)])),
        NextStep::PrWorker
    );
    assert_eq!(
        step_of(&with(&red, &[gate(SHA), full_check(false, SHA)])),
        NextStep::Worker
    );
    assert_eq!(
        step_of(&with(
            &red,
            &[gate(SHA), full_check(true, SHA), pull_request()]
        )),
        NextStep::None
    );
}

#[test]
fn a_green_full_check_before_the_gate_still_skips_check_a_red_one_before_the_gate_does_not() {
    assert_eq!(
        step_of(&[full_check(true, SHA), gate(SHA)]),
        NextStep::PrWorker
    );
    assert_eq!(
        step_of(&[full_check(false, SHA), gate(SHA)]),
        NextStep::Check
    );
}

#[test]
fn a_red_full_check_is_the_failed_full_check_only_after_the_last_gate_at_a_clean_head() {
    let failed = fold(&[gate(SHA), full_check(false, SHA)]);
    let found = failed
        .failed_full_check(Some(&worktree(SHA, true)))
        .unwrap();
    assert_eq!((found.sha.as_str(), found.ok), (SHA, false));
    assert!(
        failed
            .failed_full_check(Some(&worktree(SHA, false)))
            .is_none()
    );
    assert!(
        failed
            .failed_full_check(Some(&worktree(NEW_COMMIT, true)))
            .is_none()
    );
    let gated_again = fold(&[gate(SHA), full_check(false, SHA), gate(SHA)]);
    assert!(
        gated_again
            .failed_full_check(Some(&worktree(SHA, true)))
            .is_none()
    );
}

#[test]
fn without_a_full_check_in_the_manifest_a_gate_leads_to_pr_worker_not_check() {
    assert_eq!(fold(&[gate(SHA)]).next_step(false), NextStep::PrWorker);
    assert_eq!(fold(&[gate(SHA)]).next_step(true), NextStep::Check);
    assert_eq!(fold(&[]).next_step(false), NextStep::Worker);
    assert_eq!(
        fold(&[gate(SHA), pull_request()]).next_step(false),
        NextStep::None
    );
}

#[test]
fn the_next_step_is_none_while_a_decision_card_is_open_and_the_worker_again_after_its_answer() {
    let opened = card_opened();
    let answered = card_answered(&opened);
    assert_eq!(step_of(std::slice::from_ref(&opened)), NextStep::None);
    assert_eq!(
        step_of(&[opened.clone(), answered.clone()]),
        NextStep::Worker
    );
    assert_eq!(step_of(&[gate(SHA), opened.clone()]), NextStep::None);
    assert_eq!(step_of(&[gate(SHA), opened, answered]), NextStep::Check);
}

#[test]
fn the_open_card_is_the_last_card_opened_without_a_card_answered() {
    let opened = card_opened();
    let answered = card_answered(&opened);
    assert_eq!(fold(&[]).open_card(), None);
    assert_eq!(
        fold(std::slice::from_ref(&opened)).open_card(),
        Some(OpenCard {
            card: opened.id,
            question: "q?".to_owned(),
            options: vec!["a".to_owned(), "b".to_owned()],
        })
    );
    assert_eq!(fold(&[opened, answered]).open_card(), None);
}

#[test]
fn a_card_answered_is_kept_as_the_answer_of_its_card() {
    let opened = card_opened();
    let answered = card_answered(&opened);
    let state = serde_json::to_value(fold(&[opened.clone(), answered])).unwrap();
    assert_eq!(
        state["cards"],
        json!([{ "card": opened.id.to_string(), "question": "q?", "options": ["a", "b"], "answer": "a" }])
    );
}

#[test]
fn the_fold_keeps_one_review_per_agent_the_last_with_a_json_report_else_the_last() {
    let item = json!([{ "file": "a.ts", "reason": "r" }]);
    let report = agent_review("a1", json!({ "items": item }));
    let empty = agent_review("a1", json!({ "items": [], "text": "" }));
    let later = agent_review("a1", json!({ "items": [] }));
    let text_only = agent_review("a2", json!({ "items": [], "text": "first" }));
    let text_later = agent_review("a2", json!({ "items": [], "text": "second" }));
    let state =
        serde_json::to_value(fold(&[report.clone(), empty, text_only, text_later])).unwrap();
    assert_eq!(
        state["reviews"],
        json!([
            { "items": item, "new_words": [], "findings": [], "agent": "a1" },
            { "items": [], "new_words": [], "findings": [], "text": "second", "agent": "a2" }
        ])
    );
    let replaced = serde_json::to_value(fold(&[report, later])).unwrap();
    assert_eq!(
        replaced["reviews"],
        json!([{ "items": [], "new_words": [], "findings": [], "agent": "a1" }])
    );
}

#[test]
fn reviews_without_an_agent_each_count() {
    assert_eq!(fold(&[review(), review()]).reviews.len(), 2);
}

#[test]
fn the_fold_keeps_the_sessions_that_started_and_did_not_stop() {
    let events = [
        session_started("s-1"),
        session_started("s-2"),
        session_started("s-1"),
        session_stopped("s-1"),
        session_started("s-3"),
    ];
    assert_eq!(fold(&events).running_sessions, vec!["s-2", "s-3"]);
}

#[test]
fn the_fold_keeps_the_scenarios_of_the_last_try_written_and_the_try_runs_per_sha() {
    let events = [
        no_try(),
        scenarios(&["list the items", "add an item"]),
        try_run(OTHER, false, &["POST /items gives 500"]),
        try_run(SHA, true, &[]),
    ];
    let state = serde_json::to_value(fold(&events)).unwrap();
    assert_eq!(
        state["try_record"],
        json!({ "scenarios": ["list the items", "add an item"] })
    );
    assert_eq!(
        state["try_runs"],
        json!([
            { "sha": OTHER, "ok": false, "errors": ["POST /items gives 500"], "warnings": [] },
            { "sha": SHA, "ok": true, "errors": [], "warnings": [] }
        ])
    );
}

#[test]
fn the_fold_keeps_the_scenario_reports_and_the_try_records_since_the_last_gate() {
    let report = event(
        "try.scenario_finished",
        json!({ "sha": SHA, "scenario": 1, "text": "t", "ok": false, "errors": ["e"] }),
    );
    let call = event(
        "try.call_made",
        json!({
            "sha": SHA, "method": "GET", "path": "/items", "body": null, "status": 200,
            "answer": "[]", "started_at": "2026-12-09T10:00:00Z", "duration_ms": 3, "scenario": 1
        }),
    );
    let logs = event(
        "try.logs_read",
        json!({ "sha": SHA, "since": null, "lines": [], "scenario": 2 }),
    );
    let state = serde_json::to_value(fold(&[report.clone(), call.clone(), logs.clone()])).unwrap();
    assert_eq!(
        state["scenario_reports_since_gate"],
        json!([{ "sha": SHA, "scenario": 1, "ok": false, "errors": ["e"], "warnings": [] }])
    );
    assert_eq!(
        state["try_record_times_since_gate"],
        json!(["2026-12-09T10:00:00Z"])
    );
    assert_eq!(state["recorded_scenarios_since_gate"], json!([1, 2]));
    let gated = fold(&[report, call, logs, gate(SHA)]);
    assert_eq!(gated.since_gate, SinceGate::default());
}

#[test]
fn the_fold_keeps_the_scenario_and_the_start_of_a_command_run_since_the_last_gate() {
    let command = event(
        "try.command_run",
        json!({
            "sha": SHA, "command": "kubectl diff -f app.yaml", "exit_code": 0,
            "output": "no diff", "truncated": false,
            "started_at": "2026-12-09T10:00:00Z", "duration_ms": 120, "scenario": 3
        }),
    );
    let state = serde_json::to_value(fold(std::slice::from_ref(&command))).unwrap();
    assert_eq!(state["recorded_scenarios_since_gate"], json!([3]));
    assert_eq!(
        state["try_record_times_since_gate"],
        json!(["2026-12-09T10:00:00Z"])
    );
    assert_eq!(fold(&[command, gate(SHA)]).since_gate, SinceGate::default());
}

#[test]
fn the_next_step_is_try_after_a_green_full_check_with_scenarios_until_a_try_run_of_this_sha() {
    let green = full_check(true, SHA);
    let written = scenarios(&["s"]);
    assert_eq!(
        step_of(&[gate(SHA), green.clone(), written.clone()]),
        NextStep::Try
    );
    assert_eq!(
        step_of(&[written.clone(), gate(SHA), green.clone()]),
        NextStep::Try
    );
    assert_eq!(
        step_of(&[gate(SHA), green.clone(), no_try()]),
        NextStep::PrWorker
    );
    assert_eq!(
        step_of(&[gate(SHA), full_check(false, SHA), written.clone()]),
        NextStep::Worker
    );
    assert_eq!(step_of(&[gate(SHA), written.clone()]), NextStep::Check);
    assert_eq!(
        step_of(&[gate(SHA), green, written, try_run(SHA, true, &[])]),
        NextStep::PrWorker
    );
}

#[test]
fn without_a_full_check_the_try_rules_follow_the_gate() {
    let written = scenarios(&["s"]);
    let next = |events: &[Reported]| fold(events).next_step(false);
    assert_eq!(next(&[gate(SHA), written.clone()]), NextStep::Try);
    assert_eq!(next(&[written.clone(), gate(SHA)]), NextStep::Try);
    assert_eq!(next(&[gate(SHA), no_try()]), NextStep::PrWorker);
    assert_eq!(next(&[gate(SHA)]), NextStep::PrWorker);
    let red = [gate(SHA), written.clone(), try_run(SHA, false, &["e"])];
    assert_eq!(next(&red), NextStep::Worker);
    let green = [gate(SHA), written.clone(), try_run(SHA, true, &[])];
    assert_eq!(next(&green), NextStep::PrWorker);
    let second = [
        gate(SHA),
        written.clone(),
        try_run(SHA, false, &["e"]),
        gate(OTHER),
    ];
    assert_eq!(next(&second), NextStep::Try);
    let second_red = with(&second, &[try_run(OTHER, false, &["e"])]);
    assert_eq!(next(&second_red), NextStep::PrWorker);
}

#[test]
fn the_next_step_is_worker_after_a_first_red_try_run_at_the_gate_sha() {
    let first = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, false, &["e"]),
    ];
    assert_eq!(step_of(&first), NextStep::Worker);
    assert_eq!(step_of(&with(&first, &[pull_request()])), NextStep::None);
}

#[test]
fn the_next_step_is_pr_worker_after_a_second_red_try_run_and_after_a_green_one() {
    let second_run = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, false, &["e1"]),
        gate(OTHER),
        full_check(true, OTHER),
        try_run(OTHER, false, &["e2"]),
    ];
    assert_eq!(step_of(&second_run), NextStep::PrWorker);
    let green = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, true, &[]),
    ];
    assert_eq!(step_of(&green), NextStep::PrWorker);
}

#[test]
fn a_second_gate_gets_a_second_try_run_and_a_third_never_starts() {
    let second = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, false, &["e"]),
        gate(OTHER),
        full_check(true, OTHER),
    ];
    assert_eq!(step_of(&second), NextStep::Try);
    let second_run = with(&second, &[try_run(OTHER, false, &["e"])]);
    assert_eq!(step_of(&second_run), NextStep::PrWorker);
    let third = with(&second_run, &[gate(THIRD), full_check(true, THIRD)]);
    assert_eq!(step_of(&third), NextStep::PrWorker);
}

#[test]
fn the_fold_keeps_each_runtime_failed_with_its_sha_and_reason_and_it_is_no_try_run() {
    let state = fold(&[runtime_failure(OTHER, "r1"), runtime_failure(SHA, "r2")]);
    assert_eq!(
        serde_json::to_value(&state.runtime_failures).unwrap(),
        json!([{ "sha": OTHER, "reason": "r1" }, { "sha": SHA, "reason": "r2" }])
    );
    assert!(state.try_runs.is_empty());
}

#[test]
fn the_next_step_is_worker_after_a_runtime_failed_at_the_gate_sha_and_try_after_a_new_gate() {
    let failed = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        runtime_failure(SHA, "docker is not running"),
    ];
    assert_eq!(step_of(&failed), NextStep::Worker);
    assert_eq!(
        step_of(&with(&failed, &[gate(OTHER), full_check(true, OTHER)])),
        NextStep::Try
    );
    assert_eq!(
        step_of(&with(&failed, &[runtime_failure(THIRD, "r")])),
        NextStep::Worker
    );
}

#[test]
fn a_gate_at_the_same_sha_after_a_red_try_run_gives_a_second_try_and_a_second_red_run_gives_pr_worker()
 {
    let first = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, false, &["e1"]),
    ];
    assert_eq!(step_of(&first), NextStep::Worker);
    assert_eq!(step_of(&with(&first, &[gate(SHA)])), NextStep::Try);
    assert_eq!(
        step_of(&with(&first, &[gate(SHA), try_run(SHA, false, &["e2"])])),
        NextStep::PrWorker
    );
    assert_eq!(
        step_of(&with(&first, &[gate(SHA), try_run(SHA, true, &[])])),
        NextStep::PrWorker
    );
}

#[test]
fn a_gate_at_the_same_sha_after_a_runtime_failed_gives_try() {
    let failed = [
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        runtime_failure(SHA, "r"),
    ];
    assert_eq!(step_of(&failed), NextStep::Worker);
    assert_eq!(step_of(&with(&failed, &[gate(SHA)])), NextStep::Try);
}

#[test]
fn the_try_failure_is_the_errors_of_a_red_try_run_or_the_reason_of_a_runtime_failed_at_a_clean_gate_head()
 {
    let red = fold(&[
        gate(SHA),
        full_check(true, SHA),
        scenarios(&["s"]),
        try_run(SHA, false, &["e1"]),
    ]);
    assert_eq!(
        serde_json::to_value(red.try_failure(Some(&worktree(SHA, true)))).unwrap(),
        json!({ "errors": ["e1"] })
    );
    assert_eq!(red.try_failure(Some(&worktree(SHA, false))), None);
    assert_eq!(red.try_failure(Some(&worktree(NEW_COMMIT, true))), None);
    let failed = fold(&[gate(SHA), runtime_failure(SHA, "docker is not running")]);
    assert_eq!(
        serde_json::to_value(failed.try_failure(Some(&worktree(SHA, true)))).unwrap(),
        json!({ "reason": "docker is not running" })
    );
}

#[test]
fn the_sha_of_the_step_is_the_gate_sha_for_check_try_and_pr_worker() {
    let checked = fold(&[gate(SHA)]);
    assert_eq!(checked.step_sha(NextStep::Check), Some(&sha(SHA)));
    assert_eq!(checked.step_sha(NextStep::Try), Some(&sha(SHA)));
    assert_eq!(checked.step_sha(NextStep::PrWorker), Some(&sha(SHA)));
    assert_eq!(checked.step_sha(NextStep::Worker), None);
    assert_eq!(checked.step_sha(NextStep::None), None);
}

#[test]
fn the_fold_says_a_task_runs_on_the_cluster_only_when_task_started_says_runs_on_cluster() {
    let local = event(
        "task.started",
        json!({ "branch": "feat/T-1", "base": "main" }),
    );
    let cluster = event(
        "task.started",
        json!({ "branch": "feat/T-1", "base": "main", "runs_on": "cluster" }),
    );
    assert_eq!(fold(&[local]).runs_on, RunsOn::Local);
    let state = fold(&[cluster]);
    assert_eq!(state.runs_on, RunsOn::Cluster);
    assert_eq!(state.base.map(String::from), Some("main".to_owned()));
}

#[test]
fn the_last_check_keeps_the_output_of_a_check_finished() {
    let ready = ready_events();
    let full = event(
        "check.finished",
        json!({
            "sha": SHA, "tier": "full", "ok": false, "summary": "e2e: failed",
            "output": "check e2e: exit 3\nboom"
        }),
    );
    let state = fold(&with(&ready, &[full]));
    assert_eq!(
        state.last_check.unwrap().output.as_deref(),
        Some("check e2e: exit 3\nboom")
    );
    assert_eq!(state.last_fast_check.unwrap().output, None);
}

#[test]
fn an_event_without_the_fields_of_its_type_is_left_out_of_the_fold() {
    let broken = [
        event("intent.written", json!({ "goal": "g" })),
        event("check.finished", json!({ "sha": SHA, "tier": "fast" })),
        event("review.finished", json!({ "items": [{ "file": "a.ts" }] })),
        event("gate.passed", json!({})),
    ];
    assert_eq!(fold(&broken), TaskState::default());
}

fn call_of_scenario(scenario: i64, logs: &[&str]) -> Reported {
    event(
        "try.call_made",
        json!({
            "sha": SHA, "method": "POST", "path": "/items", "body": null, "status": 500,
            "answer": "", "started_at": "2026-12-09T10:00:00Z", "duration_ms": 3,
            "scenario": scenario, "request_id": "r1", "logs": logs
        }),
    )
}

fn scenario_report(at: &str, scenario: i64, ok: bool, errors: &[&str]) -> Reported {
    event(
        "try.scenario_finished",
        json!({ "sha": at, "scenario": scenario, "text": "t", "ok": ok, "errors": errors }),
    )
}

#[test]
fn the_fold_sets_ok_of_a_try_run_from_its_errors_and_not_from_the_client() {
    let state = fold(&[
        try_run(OTHER, true, &["POST /items gives 500"]),
        try_run(SHA, false, &[]),
    ]);
    let ok: Vec<bool> = state.try_runs.iter().map(|run| run.ok).collect();
    assert_eq!(ok, [false, true]);
}

#[test]
fn the_fold_adds_the_error_lines_of_the_calls_of_a_scenario_since_the_gate_to_its_report() {
    let no_message = r#"{"level":"ERROR","fields":{}}"#;
    let events = [
        call_of_scenario(
            1,
            &[r#"{"level":"ERROR","fields":{"message":"before the gate"}}"#],
        ),
        gate(SHA),
        call_of_scenario(
            1,
            &[
                r#"{"level":"ERROR","fields":{"message":"insert failed","error":"disk full"}}"#,
                r#"{"level":"WARN","fields":{"message":"slow"}}"#,
                "thread 'main' panicked at src/main.rs:4:5:",
                "ERROR in text",
                no_message,
            ],
        ),
        call_of_scenario(
            2,
            &[r#"{"level":"ERROR","fields":{"message":"other scenario"}}"#],
        ),
        scenario_report(SHA, 1, true, &["the list is empty"]),
    ];
    let state = fold(&events);
    let report = &state.since_gate.scenario_reports_since_gate[0];
    assert_eq!(
        report.errors,
        [
            "the list is empty".to_owned(),
            "log ERROR in POST /items: insert failed: disk full".to_owned(),
            "panic: thread 'main' panicked at src/main.rs:4:5:".to_owned(),
            format!("log ERROR in POST /items: {no_message}"),
        ]
    );
    assert!(!report.ok);
}

#[test]
fn the_fold_keeps_an_error_line_once_when_the_report_has_it_already() {
    let events = [
        call_of_scenario(
            1,
            &[r#"{"level":"ERROR","fields":{"message":"insert failed"}}"#],
        ),
        scenario_report(SHA, 1, false, &["log ERROR in POST /items: insert failed"]),
    ];
    let state = fold(&events);
    assert_eq!(
        state.since_gate.scenario_reports_since_gate[0].errors,
        ["log ERROR in POST /items: insert failed"]
    );
}

#[test]
fn the_fold_sets_ok_of_a_scenario_report_from_its_errors() {
    let state = fold(&[scenario_report(SHA, 1, false, &[])]);
    assert!(state.since_gate.scenario_reports_since_gate[0].ok);
}

#[test]
fn the_fold_adds_the_errors_of_the_last_report_of_each_scenario_at_its_sha_to_the_try_run() {
    let events = [
        scenarios(&["list the items", "add an item"]),
        gate(SHA),
        scenario_report(SHA, 1, false, &["an old error"]),
        scenario_report(SHA, 1, true, &[]),
        scenario_report(SHA, 2, false, &["POST /items gives 500"]),
        scenario_report(OTHER, 1, false, &["at another sha"]),
        try_run(
            SHA,
            true,
            &[
                "outside every scenario",
                "scenario 2 (add an item): POST /items gives 500",
            ],
        ),
    ];
    let state = fold(&events);
    let run = &state.try_runs[0];
    assert_eq!(
        run.errors,
        [
            "outside every scenario",
            "scenario 2 (add an item): POST /items gives 500"
        ]
    );
    assert!(!run.ok);
    let without_client_errors = fold(&[
        scenarios(&["list the items", "add an item"]),
        scenario_report(SHA, 2, false, &["POST /items gives 500"]),
        try_run(SHA, true, &[]),
    ]);
    assert_eq!(
        without_client_errors.try_runs[0].errors,
        ["scenario 2 (add an item): POST /items gives 500"]
    );
}

#[test]
fn a_task_that_starts_again_after_a_delete_has_none_of_its_old_state() {
    let green = full_check(true, SHA);
    let opened = event(
        "pr.opened",
        json!({ "number": 12, "url": "https://github.com/a/b/pull/12" }),
    );
    let before = [gate(SHA), green, opened];
    assert_eq!(step_of(&before), NextStep::None);

    let deleted = event("task.deleted", json!({}));

    assert_eq!(step_of(&with(&before, &[deleted])), NextStep::Worker);
}

fn run_started(step: &str) -> Reported {
    event(
        "step.run_started",
        json!({ "step": step, "run": "try-ten-1-1" }),
    )
}

#[test]
fn a_second_full_check_keeps_the_started_try_step_and_a_gate_clears_it() {
    let started = [full_check(true, SHA), run_started("try")];

    let second_check = fold(&with(&started, &[full_check(true, SHA)]));
    let new_gate = fold(&with(&started, &[gate(OTHER)]));

    assert_eq!(second_check.started_step, Some(NextStep::Try));
    assert_eq!(new_gate.started_step, None);
}

fn run_failed() -> Reported {
    event(
        "step.run_failed",
        json!({ "step": "worker", "reason": "no agent" }),
    )
}

#[test]
fn worker_runs_in_a_row_count_until_a_gate_or_an_answered_card() {
    let two = [run_started("worker"), run_started("worker")];
    let opened = card_opened();
    let answered = card_answered(&opened);

    assert_eq!(fold(&two).worker_runs_in_a_row, 2);
    assert_eq!(fold(&with(&two, &[gate(SHA)])).worker_runs_in_a_row, 0);
    assert_eq!(
        fold(&with(&two, &[opened, answered])).worker_runs_in_a_row,
        0
    );
    assert_eq!(
        fold(&with(&two, &[run_started("check")])).worker_runs_in_a_row,
        2
    );
}

#[test]
fn a_failed_step_run_is_kept_until_the_next_run_starts() {
    let failed = [run_started("worker"), run_failed()];

    assert!(fold(&failed).step_run_failed);
    assert!(!fold(&with(&failed, &[run_started("worker")])).step_run_failed);
}
