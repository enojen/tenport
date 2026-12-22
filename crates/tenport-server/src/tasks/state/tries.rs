use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use super::{TaskState, WorktreeHead};
use crate::tasks::model::CommitSha;
use crate::tasks::try_rules::{CallOfLines, log_errors, merged};

const MAX_TRY_RUNS: usize = 2;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(untagged)]
pub enum TryRecord {
    NoTry { none: bool, reason: String },
    Scenarios { scenarios: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct TryRun {
    #[schema(value_type = String)]
    pub sha: CommitSha,
    #[doc = "True when errors is empty; Tenport sets it, not the ok of try.finished"]
    pub ok: bool,
    #[doc = "The errors of try.finished, then the errors of the last try.scenario_finished of each scenario at its sha, each once"]
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct ScenarioReport {
    #[schema(value_type = String)]
    pub sha: CommitSha,
    pub scenario: i64,
    #[doc = "True when errors is empty; Tenport sets it, not the ok of try.scenario_finished"]
    pub ok: bool,
    #[doc = "The errors of try.scenario_finished, then each ERROR and panic log line of the try.call_made events of its scenario since the last gate.passed, each once"]
    pub errors: Vec<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct RuntimeFailure {
    #[schema(value_type = String)]
    pub sha: CommitSha,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(untagged)]
pub enum TryFailure {
    Run { errors: Vec<String> },
    Runtime { reason: String },
}

#[derive(Deserialize)]
pub(in crate::tasks) struct WrittenTry {
    #[serde(default)]
    none: bool,
    reason: Option<String>,
    scenarios: Option<Vec<String>>,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct TryStep {
    started_at: Option<String>,
    scenario: Option<i64>,
    method: Option<String>,
    path: Option<String>,
    #[serde(default)]
    logs: Vec<String>,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct FinishedTry {
    sha: CommitSha,
    errors: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
pub(in crate::tasks) struct FinishedScenario {
    sha: CommitSha,
    scenario: i64,
    errors: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

impl WrittenTry {
    pub(in crate::tasks) fn record(self) -> Option<TryRecord> {
        match (self.none, self.reason, self.scenarios) {
            (true, Some(reason), _) => Some(TryRecord::NoTry { none: true, reason }),
            (_, _, Some(scenarios)) => Some(TryRecord::Scenarios { scenarios }),
            _ => None,
        }
    }
}

impl TaskState {
    pub(super) fn write_try(&mut self, record: TryRecord) {
        self.try_record = Some(record);
        self.try_written_since_last_run = true;
        self.since_gate.scenario_reports_since_gate.clear();
    }

    pub(super) fn finish_try(&mut self, finished: FinishedTry) {
        let scenario_errors = self.scenario_outcome(&finished.sha).errors;
        let errors = merged(finished.errors, scenario_errors);
        let run = TryRun {
            sha: finished.sha,
            ok: errors.is_empty(),
            errors,
            warnings: finished.warnings,
        };
        self.try_runs.push(run.clone());
        self.try_written_since_last_run = false;
        self.since_gate.try_runs_since_gate.push(run);
    }

    pub(super) fn record_try_step(&mut self, step: TryStep) {
        if let Some(scenario) = step.scenario {
            self.keep_log_errors(scenario, &step);
        }
        if let Some(started_at) = step.started_at {
            self.since_gate.try_record_times_since_gate.push(started_at);
        }
        self.record_scenario(step.scenario);
    }

    fn keep_log_errors(&mut self, scenario: i64, step: &TryStep) {
        let call = CallOfLines {
            method: step.method.as_deref(),
            path: step.path.as_deref(),
        };
        let found = log_errors(&step.logs, &call);
        self.since_gate
            .log_errors_of_scenarios_since_gate
            .entry(scenario)
            .or_default()
            .extend(found);
    }

    pub(super) fn read_try_logs(&mut self, step: TryStep) {
        self.record_scenario(step.scenario);
    }

    fn record_scenario(&mut self, scenario: Option<i64>) {
        if let Some(scenario) = scenario {
            self.since_gate.recorded_scenarios_since_gate.push(scenario);
        }
    }

    pub(super) fn finish_scenario(&mut self, finished: FinishedScenario) {
        let log_errors = self
            .since_gate
            .log_errors_of_scenarios_since_gate
            .get(&finished.scenario)
            .cloned()
            .unwrap_or_default();
        let errors = merged(finished.errors, log_errors);
        let report = ScenarioReport {
            sha: finished.sha,
            scenario: finished.scenario,
            ok: errors.is_empty(),
            errors,
            warnings: finished.warnings,
        };
        self.since_gate.scenario_reports_since_gate.push(report);
    }

    pub(super) fn fail_runtime(&mut self, failure: RuntimeFailure) {
        self.runtime_failures.push(failure.clone());
        self.since_gate.runtime_failures_since_gate.push(failure);
    }

    pub(super) fn try_failure_at_gate(&self) -> Option<TryFailure> {
        let gate = self.gates.last();
        let failed = self
            .since_gate
            .runtime_failures_since_gate
            .iter()
            .find(|failure| Some(&failure.sha) == gate);
        if let Some(failed) = failed {
            return Some(TryFailure::Runtime {
                reason: failed.reason.clone(),
            });
        }
        let run = self
            .since_gate
            .try_runs_since_gate
            .iter()
            .rev()
            .find(|run| Some(&run.sha) == gate)?;
        if self.try_written_since_last_run || run.ok || self.try_runs.len() >= MAX_TRY_RUNS {
            return None;
        }
        Some(TryFailure::Run {
            errors: run.errors.clone(),
        })
    }

    pub fn has_try_scenarios(&self) -> bool {
        matches!(
            &self.try_record,
            Some(TryRecord::Scenarios { scenarios }) if !scenarios.is_empty()
        )
    }

    pub(super) fn needs_try(&self, gate: &CommitSha) -> bool {
        let has_scenarios = self.has_try_scenarios();
        let ran_at_gate = !self.try_written_since_last_run
            && self
                .since_gate
                .try_runs_since_gate
                .iter()
                .any(|run| run.sha == *gate);
        has_scenarios && self.try_runs.len() < MAX_TRY_RUNS && !ran_at_gate
    }

    pub fn try_failure(&self, worktree: Option<&WorktreeHead>) -> Option<TryFailure> {
        if !self.is_at_gate(worktree) {
            return None;
        }
        self.try_failure_at_gate()
    }
}
