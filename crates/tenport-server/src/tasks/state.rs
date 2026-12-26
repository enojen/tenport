mod cards;
mod checks;
mod fields;
mod gate;
mod intent;
mod reviews;
#[cfg(test)]
mod tests;
mod tries;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub use self::cards::{Card, OpenCard};
pub use self::checks::LastCheck;
pub(super) use self::fields::{TaskFields, read};
pub use self::gate::{GateGap, NextStep};
pub use self::intent::{Intent, Proof};
pub use self::reviews::{Finding, NewWord, Review, ReviewItem};
pub use self::tries::{RuntimeFailure, ScenarioReport, TryFailure, TryRecord, TryRun};
use super::Reported;
use super::model::{CommitSha, RunsOn, TaskStarted, TasksEvent};
use crate::events::EventId;
use crate::runs::Branch;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct TaskState {
    pub intent: Option<Intent>,
    pub decisions: Vec<String>,
    pub proofs: Vec<Proof>,
    pub last_check: Option<LastCheck>,
    pub last_fast_check: Option<LastCheck>,
    pub last_full_check: Option<LastCheck>,
    pub last_note: Option<String>,
    pub try_record: Option<TryRecord>,
    pub try_runs: Vec<TryRun>,
    #[serde(skip)]
    pub try_written_since_last_run: bool,
    pub runtime_failures: Vec<RuntimeFailure>,
    pub reviews: Vec<Review>,
    #[schema(value_type = Vec<String>)]
    pub gates: Vec<CommitSha>,
    pub cards: Vec<Card>,
    pub running_sessions: Vec<String>,
    pub runs_on: RunsOn,
    #[schema(value_type = Option<String>)]
    pub base: Option<Branch>,
    pub worktree: Option<WorktreeHead>,
    #[serde(skip)]
    pub started_step: Option<NextStep>,
    #[serde(skip)]
    pub worker_runs_in_a_row: u32,
    #[serde(skip)]
    pub step_run_failed: bool,
    #[serde(flatten)]
    pub since_gate: SinceGate,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, ToSchema)]
pub struct SinceGate {
    pub full_check_since_gate: Option<LastCheck>,
    pub try_runs_since_gate: Vec<TryRun>,
    pub scenario_reports_since_gate: Vec<ScenarioReport>,
    pub try_record_times_since_gate: Vec<String>,
    pub recorded_scenarios_since_gate: Vec<i64>,
    pub runtime_failures_since_gate: Vec<RuntimeFailure>,
    pub review_since_gate: bool,
    pub pull_request_since_gate: bool,
    #[serde(skip)]
    pub log_errors_of_scenarios_since_gate: BTreeMap<i64, Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct WorktreeHead {
    #[schema(value_type = String)]
    pub head: CommitSha,
    pub clean: bool,
}

pub fn fold<'a>(events: impl IntoIterator<Item = &'a Reported>) -> TaskState {
    let mut state = TaskState::default();
    for reported in events {
        state.apply(reported);
    }
    state
}

#[derive(Deserialize)]
pub(super) struct Session {
    session: String,
}

impl TaskState {
    fn event_ends_the_started_step(&self, event: &TasksEvent) -> bool {
        match event {
            TasksEvent::GatePassed(_) => true,
            TasksEvent::TryFinished(_) | TasksEvent::RuntimeFailed(_) => {
                self.started_step == Some(NextStep::Try)
            }
            TasksEvent::CheckFinished(_) if event.ends_a_step() => {
                self.started_step == Some(NextStep::Check)
            }
            _ => false,
        }
    }

    pub(super) fn apply(&mut self, reported: &Reported) {
        self.keep_worktree(&reported.event);
        if self.event_ends_the_started_step(&reported.event) {
            self.started_step = None;
        }
        if matches!(
            reported.event,
            TasksEvent::GatePassed(_) | TasksEvent::CardAnswered(_)
        ) {
            self.worker_runs_in_a_row = 0;
            self.step_run_failed = false;
        }
        match &reported.event {
            TasksEvent::TaskStarted(started) => self.start(started),
            TasksEvent::CheckFinished(finished) => self.finish_check(finished, reported.at),
            TasksEvent::GatePassed(e) => self.pass_gate(e.sha.as_ref()),
            TasksEvent::PrOpened(_) => self.since_gate.pull_request_since_gate = true,
            TasksEvent::StepRunStarted(started) => self.start_step_run(started.step),
            TasksEvent::StepRunFailed(_) => self.step_run_failed = true,
            TasksEvent::TaskDeleted(_) => *self = Self::default(),
            event => {
                if let Ok(Some(fields)) = TaskFields::read(event) {
                    self.apply_fields(reported.id, fields);
                }
            }
        }
    }

    fn start_step_run(&mut self, step: NextStep) {
        self.started_step = Some(step);
        self.step_run_failed = false;
        if step.is_worker_agent() {
            self.worker_runs_in_a_row += 1;
        }
    }

    fn apply_fields(&mut self, event: EventId, fields: TaskFields) {
        match fields {
            TaskFields::SessionStarted(session) => self.start_session(session),
            TaskFields::SessionStopped(session) => self.stop_session(session),
            TaskFields::IntentWritten(intent) => self.write_intent(intent),
            TaskFields::DecisionMade(decision) => self.make_decision(decision),
            TaskFields::NoteAdded(note) => self.add_note(note),
            TaskFields::ProofRecorded(proof) => self.record_proof(proof),
            TaskFields::TryWritten(record) => self.write_try(record),
            TaskFields::TryFinished(finished) => self.finish_try(finished),
            TaskFields::TryStep(step) => self.record_try_step(step),
            TaskFields::TryLogsRead(step) => self.read_try_logs(step),
            TaskFields::TryScenarioFinished(finished) => self.finish_scenario(finished),
            TaskFields::RuntimeFailed(failure) => self.fail_runtime(failure),
            TaskFields::ReviewFinished(review) => self.finish_review(review),
            TaskFields::CardOpened(question) => self.add_card(event, question),
            TaskFields::CardAnswered(answered) => self.answer_card(answered),
        }
    }

    fn keep_worktree(&mut self, event: &TasksEvent) {
        if let Some(worktree) = event.fields().and_then(|fields| read(None, fields)) {
            self.worktree = Some(worktree);
        }
    }

    fn start(&mut self, started: &TaskStarted) {
        self.runs_on = started.runs_on.unwrap_or_default();
        self.base.clone_from(&started.base);
    }

    fn start_session(&mut self, started: Session) {
        if !self.running_sessions.contains(&started.session) {
            self.running_sessions.push(started.session);
        }
    }

    fn stop_session(&mut self, stopped: Session) {
        self.running_sessions
            .retain(|session| *session != stopped.session);
    }
}
