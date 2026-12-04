use serde_json::Map;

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
