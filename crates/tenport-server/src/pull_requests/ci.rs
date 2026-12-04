use serde::Deserialize;

use super::model::CiResult;

#[derive(Debug, Default, Deserialize)]
pub struct CheckRuns {
    #[serde(default)]
    pub check_runs: Vec<CheckRun>,
}

#[derive(Debug, Deserialize)]
pub struct CheckRun {
    pub status: String,
    pub conclusion: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct CommitStatus {
    #[serde(default)]
    pub statuses: Vec<StatusContext>,
}

#[derive(Debug, Deserialize)]
pub struct StatusContext {
    pub state: String,
    #[serde(default)]
    pub context: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckOutcome {
    Pass,
    Fail,
    Pending,
}

const COMPLETED: &str = "completed";
const PASSING_CONCLUSIONS: [&str; 3] = ["success", "neutral", "skipped"];
const FAILING_CONCLUSIONS: [&str; 5] = [
    "failure",
    "cancelled",
    "timed_out",
    "action_required",
    "startup_failure",
];
const FAILING_STATES: [&str; 2] = ["failure", "error"];
const PASSING_STATE: &str = "success";
const TENBOX_CONTEXT_PREFIX: &str = "tenbox/";

pub fn outcome_of_check_run(run: &CheckRun) -> CheckOutcome {
    if run.status != COMPLETED {
        return CheckOutcome::Pending;
    }
    let conclusion = run.conclusion.as_deref().unwrap_or_default();
    if PASSING_CONCLUSIONS.contains(&conclusion) {
        CheckOutcome::Pass
    } else if FAILING_CONCLUSIONS.contains(&conclusion) {
        CheckOutcome::Fail
    } else {
        CheckOutcome::Pending
    }
}

pub fn outcome_of_status(status: &StatusContext) -> CheckOutcome {
    if status.state == PASSING_STATE {
        CheckOutcome::Pass
    } else if FAILING_STATES.contains(&status.state.as_str()) {
        CheckOutcome::Fail
    } else {
        CheckOutcome::Pending
    }
}

pub fn outcomes(runs: &CheckRuns, status: &CommitStatus) -> Vec<CheckOutcome> {
    let of_runs = runs.check_runs.iter().map(outcome_of_check_run);
    let of_statuses = status
        .statuses
        .iter()
        .filter(|status| is_outside_ci(status))
        .map(outcome_of_status);
    of_runs.chain(of_statuses).collect()
}

pub fn ci_of(outcomes: &[CheckOutcome]) -> CiResult {
    if outcomes.is_empty() {
        CiResult::None
    } else if outcomes.contains(&CheckOutcome::Fail) {
        CiResult::Fail
    } else if outcomes.contains(&CheckOutcome::Pending) {
        CiResult::Pending
    } else {
        CiResult::Pass
    }
}

fn is_outside_ci(status: &StatusContext) -> bool {
    !is_tenbox_context(&status.context)
}

pub fn is_tenbox_context(context: &str) -> bool {
    context.starts_with(TENBOX_CONTEXT_PREFIX)
}
