use serde_json::Map;

use super::model::commit_status_description;
use super::*;
use crate::tasks::{CheckFinished, CheckTier};

fn check(tier: CheckTier, summary: &str) -> CheckFinished {
    CheckFinished {
        project: ProjectId::random(),
        task: TaskId::parse("TEN-301").unwrap(),
        sha: None,
        tier: Some(tier),
        ok: Some(true),
        summary: Some(summary.to_owned()),
        output: None,
        checks: None,
        fields: Map::new(),
    }
}

fn fast_only() -> LastChecks {
    LastChecks {
        fast: Some(check(CheckTier::Fast, "all 3 check(s) pass")),
        full: None,
    }
}

#[test]
fn the_body_is_the_description_then_the_fast_tier() {
    assert_eq!(
        pull_request_body("Adds the PR.", &fast_only()),
        "Adds the PR.\n\n## Checks\n\n### fast tier\n\nall 3 check(s) pass"
    );
}

#[test]
fn the_body_has_the_full_tier_after_the_fast_tier() {
    let checks = LastChecks {
        full: Some(check(CheckTier::Full, "all 9 check(s) pass")),
        ..fast_only()
    };
    assert_eq!(
        pull_request_body("Adds the PR.", &checks),
        "Adds the PR.\n\n## Checks\n\n### fast tier\n\nall 3 check(s) pass\n\n### full tier\n\nall 9 check(s) pass"
    );
}

#[test]
fn a_description_that_ends_with_newlines_gets_no_extra_blank_lines() {
    assert_eq!(
        pull_request_body("Adds the PR.\n", &fast_only()),
        pull_request_body("Adds the PR.", &fast_only())
    );
    assert_eq!(
        pull_request_body("Adds the PR.\n\n", &fast_only()),
        pull_request_body("Adds the PR.", &fast_only())
    );
}

#[test]
fn an_empty_description_gives_only_the_checks() {
    assert_eq!(
        pull_request_body("", &fast_only()),
        "## Checks\n\n### fast tier\n\nall 3 check(s) pass"
    );
}

fn without_summary(ok: Option<bool>) -> LastChecks {
    LastChecks {
        fast: Some(CheckFinished {
            summary: None,
            output: None,
            checks: None,
            ok,
            ..check(CheckTier::Fast, "")
        }),
        full: None,
    }
}

#[test]
fn a_tier_without_a_summary_is_green_when_ok() {
    assert_eq!(
        pull_request_body("", &without_summary(Some(true))),
        "## Checks\n\n### fast tier\n\ngreen"
    );
}

#[test]
fn a_tier_without_a_summary_is_red_when_not_ok() {
    assert_eq!(
        pull_request_body("", &without_summary(Some(false))),
        "## Checks\n\n### fast tier\n\nred"
    );
}

#[test]
fn a_tier_without_a_summary_or_ok_is_empty() {
    assert_eq!(
        pull_request_body("", &without_summary(None)),
        "## Checks\n\n### fast tier\n\n"
    );
}

use super::ci::{
    CheckOutcome, CheckRun, CheckRuns, CommitStatus, StatusContext, ci_of, outcome_of_check_run,
    outcome_of_status, outcomes,
};

fn run(status: &str, conclusion: Option<&str>) -> CheckRun {
    CheckRun {
        status: status.to_owned(),
        conclusion: conclusion.map(str::to_owned),
    }
}

#[test]
fn a_completed_run_passes_on_success_neutral_or_skipped() {
    for conclusion in ["success", "neutral", "skipped"] {
        assert_eq!(
            outcome_of_check_run(&run("completed", Some(conclusion))),
            CheckOutcome::Pass
        );
    }
}

#[test]
fn a_completed_run_fails_on_failure_cancelled_or_timed_out() {
    for conclusion in ["failure", "cancelled", "timed_out", "action_required"] {
        assert_eq!(
            outcome_of_check_run(&run("completed", Some(conclusion))),
            CheckOutcome::Fail
        );
    }
}

#[test]
fn a_run_that_is_not_completed_is_pending() {
    for status in ["queued", "in_progress", "waiting"] {
        assert_eq!(
            outcome_of_check_run(&run(status, None)),
            CheckOutcome::Pending
        );
    }
}

#[test]
fn a_commit_status_fails_on_failure_or_error() {
    let of = |state: &str| {
        outcome_of_status(&StatusContext {
            state: state.to_owned(),
            context: "ci/build".to_owned(),
        })
    };
    assert_eq!(of("success"), CheckOutcome::Pass);
    assert_eq!(of("failure"), CheckOutcome::Fail);
    assert_eq!(of("error"), CheckOutcome::Fail);
    assert_eq!(of("pending"), CheckOutcome::Pending);
}

#[test]
fn the_ci_fails_first_then_waits_then_passes() {
    use CheckOutcome::{Fail, Pass, Pending};
    assert_eq!(ci_of(&[Pass, Pending, Fail]), CiResult::Fail);
    assert_eq!(ci_of(&[Pass, Pending]), CiResult::Pending);
    assert_eq!(ci_of(&[Pass, Pass]), CiResult::Pass);
    assert_eq!(ci_of(&[]), CiResult::None);
}

#[test]
fn the_ci_takes_the_check_runs_and_the_commit_statuses() {
    let runs = CheckRuns {
        check_runs: vec![run("completed", Some("success"))],
    };
    let status = CommitStatus {
        statuses: vec![StatusContext {
            state: "failure".to_owned(),
            context: "ci/build".to_owned(),
        }],
    };
    assert_eq!(ci_of(&outcomes(&runs, &status)), CiResult::Fail);
}

#[test]
fn the_statuses_of_tenbox_are_not_ci() {
    let status = CommitStatus {
        statuses: vec![
            StatusContext {
                state: "failure".to_owned(),
                context: "tenbox/fast".to_owned(),
            },
            StatusContext {
                state: "success".to_owned(),
                context: "ci/build".to_owned(),
            },
        ],
    };
    assert_eq!(
        ci_of(&outcomes(&CheckRuns::default(), &status)),
        CiResult::Pass
    );
}

use super::expected_ci::{
    BranchRule, FileContent, FileEntry, decoded_text, has_required_status_checks, is_workflow_file,
    runs_on_pull_requests,
};

#[test]
fn a_workflow_runs_on_a_pull_request_named_alone() {
    assert!(runs_on_pull_requests("on: pull_request\njobs: {}\n").unwrap());
    assert!(runs_on_pull_requests("on: pull_request_target\n").unwrap());
}

#[test]
fn a_workflow_runs_on_a_pull_request_in_a_list() {
    assert!(runs_on_pull_requests("on: [push, pull_request]\n").unwrap());
    assert!(runs_on_pull_requests("on:\n  - push\n  - pull_request\n").unwrap());
}

#[test]
fn a_workflow_runs_on_a_pull_request_in_a_map() {
    let workflow = "name: CI\non:\n  push:\n    branches: [main]\n  pull_request:\njobs:\n  test:\n    runs-on: ubuntu-latest\n";
    assert!(runs_on_pull_requests(workflow).unwrap());
    assert!(runs_on_pull_requests("\"on\":\n  pull_request:\n    types: [opened]\n").unwrap());
}

#[test]
fn a_workflow_on_push_or_schedule_only_does_not_run_on_pull_requests() {
    assert!(!runs_on_pull_requests("on: push\n").unwrap());
    assert!(!runs_on_pull_requests("on: [push, workflow_dispatch]\n").unwrap());
    assert!(!runs_on_pull_requests("on:\n  schedule:\n    - cron: '0 3 * * *'\n").unwrap());
    assert!(!runs_on_pull_requests("name: no triggers\n").unwrap());
}

#[test]
fn a_workflow_that_is_not_yaml_is_an_error() {
    assert!(runs_on_pull_requests("on: [push\n").is_err());
}

#[test]
fn only_a_required_status_checks_rule_requires_checks() {
    let rule = |kind: &str| BranchRule {
        kind: kind.to_owned(),
    };
    assert!(has_required_status_checks(&[
        rule("deletion"),
        rule("required_status_checks")
    ]));
    assert!(!has_required_status_checks(&[
        rule("deletion"),
        rule("pull_request")
    ]));
    assert!(!has_required_status_checks(&[]));
}

#[test]
fn only_yaml_files_are_workflows() {
    let entry = |path: &str, kind: &str| FileEntry {
        path: path.to_owned(),
        kind: kind.to_owned(),
    };
    assert!(is_workflow_file(&entry(".github/workflows/ci.yml", "file")));
    assert!(is_workflow_file(&entry(
        ".github/workflows/ci.yaml",
        "file"
    )));
    assert!(!is_workflow_file(&entry(
        ".github/workflows/README.md",
        "file"
    )));
    assert!(!is_workflow_file(&entry(
        ".github/workflows/old.yml",
        "dir"
    )));
}

#[test]
fn a_file_in_base64_lines_is_decoded() {
    let file = FileContent {
        content: "b246IHB1bGxf\ncmVxdWVzdAo=\n".to_owned(),
        encoding: "base64".to_owned(),
    };
    assert_eq!(decoded_text(&file).as_deref(), Some("on: pull_request\n"));
}

#[test]
fn a_short_summary_is_the_whole_commit_status_description() {
    assert_eq!(
        commit_status_description("all 3 check(s) pass"),
        "all 3 check(s) pass"
    );
}

#[test]
fn a_long_summary_is_cut_to_140_characters_with_a_mark() {
    let summary = "ü".repeat(200);
    let description = commit_status_description(&summary);
    assert_eq!(description.chars().count(), 140);
    assert_eq!(description, format!("{}\u{2026}", "ü".repeat(139)));
}

#[test]
fn a_summary_of_140_characters_is_not_cut() {
    let summary = "a".repeat(140);
    assert_eq!(commit_status_description(&summary), summary);
}
