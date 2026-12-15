#[cfg(test)]
mod tests;

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use utoipa::ToSchema;

use super::Reported;
use super::model::{
    CheckFinished, CheckTier, CommitSha, RunsOn, TaskStarted, TasksEvent, TryCallMade,
    TryCommandRun, TryDbQueried,
};
use super::try_rules::{CallOfLines, log_errors, merged};
use crate::events::EventId;
use crate::runs::Branch;

const MAX_TRY_RUNS: usize = 2;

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
pub struct Intent {
    pub goal: String,
    pub behaviours: Vec<String>,
    pub new_files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Proof {
    pub behaviour: String,
    pub file: String,
    pub test: String,
    pub failure: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LastCheck {
    #[schema(value_type = String)]
    pub sha: CommitSha,
    pub tier: CheckTier,
    pub ok: bool,
    pub summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Review {
    pub items: Vec<ReviewItem>,
    pub new_words: Vec<NewWord>,
    pub findings: Vec<Finding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>)]
    pub sha: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ReviewItem {
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lines: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct NewWord {
    pub word: String,
    pub meaning: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Finding {
    pub title: String,
    pub why: String,
    pub what: String,
    pub done: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Card {
    #[schema(value_type = String)]
    pub card: EventId,
    pub question: String,
    pub options: Vec<String>,
    pub answer: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OpenCard {
    #[schema(value_type = String)]
    pub card: EventId,
    pub question: String,
    pub options: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
#[serde(untagged)]
pub enum TryFailure {
    Run { errors: Vec<String> },
    Runtime { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "kebab-case")]
pub enum GateGap {
    Intent,
    Proof,
    CleanWorktree,
    FastCheck,
    Review,
    Try,
    Note,
}

impl GateGap {
    pub fn is_warning(self) -> bool {
        matches!(self, Self::Intent | Self::Note)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Intent => "intent",
            Self::Proof => "proof",
            Self::CleanWorktree => "clean-worktree",
            Self::FastCheck => "fast-check",
            Self::Review => "review",
            Self::Try => "try",
            Self::Note => "note",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum NextStep {
    #[serde(rename = "worker")]
    Worker,
    #[serde(rename = "check")]
    Check,
    #[serde(rename = "try")]
    Try,
    #[serde(rename = "pr-worker")]
    PrWorker,
    #[serde(rename = "none")]
    None,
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
struct Session {
    session: String,
}

#[derive(Deserialize)]
struct Text {
    text: String,
}

#[derive(Deserialize)]
struct WrittenTry {
    #[serde(default)]
    none: bool,
    reason: Option<String>,
    scenarios: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct TryStep {
    started_at: Option<String>,
    scenario: Option<i64>,
    method: Option<String>,
    path: Option<String>,
    #[serde(default)]
    logs: Vec<String>,
}

#[derive(Deserialize)]
struct FinishedTry {
    sha: CommitSha,
    errors: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct FinishedScenario {
    sha: CommitSha,
    scenario: i64,
    errors: Vec<String>,
    #[serde(default)]
    warnings: Vec<String>,
}

#[derive(Deserialize)]
struct CardQuestion {
    question: String,
    options: Vec<String>,
}

#[derive(Deserialize)]
struct CardAnswer {
    card: String,
    answer: String,
}

pub(super) fn read<T: DeserializeOwned>(
    sha: Option<&CommitSha>,
    fields: &Map<String, Value>,
) -> Option<T> {
    let mut all = fields.clone();
    if let Some(sha) = sha {
        all.insert("sha".to_owned(), Value::String(sha.to_string()));
    }
    serde_json::from_value(Value::Object(all)).ok()
}

impl TaskState {
    pub(super) fn apply(&mut self, reported: &Reported) {
        self.keep_worktree(&reported.event);
        if reported.event.ends_a_step() {
            self.started_step = None;
        }
        match &reported.event {
            TasksEvent::TaskStarted(started) => self.start(started),
            TasksEvent::SessionStarted(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::start_session)
            }
            TasksEvent::SessionStopped(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::stop_session)
            }
            TasksEvent::IntentWritten(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::write_intent)
            }
            TasksEvent::DecisionMade(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::make_decision)
            }
            TasksEvent::NoteAdded(e) => self.apply_read(e.sha.as_ref(), &e.fields, Self::add_note),
            TasksEvent::ProofRecorded(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::record_proof)
            }
            TasksEvent::CheckFinished(finished) => self.finish_check(finished),
            TasksEvent::TryWritten(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::write_try)
            }
            TasksEvent::TryFinished(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::finish_try)
            }
            TasksEvent::TryCallMade(TryCallMade { sha, fields, .. })
            | TasksEvent::TryCommandRun(TryCommandRun { sha, fields, .. })
            | TasksEvent::TryDbQueried(TryDbQueried { sha, fields, .. }) => {
                self.apply_read(sha.as_ref(), fields, Self::record_try_step)
            }
            TasksEvent::TryLogsRead(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::read_try_logs)
            }
            TasksEvent::TryScenarioFinished(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::finish_scenario)
            }
            TasksEvent::RuntimeFailed(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::fail_runtime)
            }
            TasksEvent::ReviewFinished(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::finish_review)
            }
            TasksEvent::GatePassed(e) => self.pass_gate(e.sha.as_ref()),
            TasksEvent::CardOpened(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, |state, question| {
                    state.add_card(reported.id, question)
                })
            }
            TasksEvent::CardAnswered(e) => {
                self.apply_read(e.sha.as_ref(), &e.fields, Self::answer_card)
            }
            TasksEvent::PrOpened(_) => self.since_gate.pull_request_since_gate = true,
            TasksEvent::StepRunStarted(started) => self.started_step = Some(started.step),
            _ => {}
        }
    }

    fn keep_worktree(&mut self, event: &TasksEvent) {
        if let Some(worktree) = event.fields().and_then(|fields| read(None, fields)) {
            self.worktree = Some(worktree);
        }
    }

    fn apply_read<T: DeserializeOwned>(
        &mut self,
        sha: Option<&CommitSha>,
        fields: &Map<String, Value>,
        change: impl FnOnce(&mut Self, T),
    ) {
        if let Some(value) = read(sha, fields) {
            change(self, value);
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

    fn write_intent(&mut self, intent: Intent) {
        self.intent = Some(intent);
    }

    fn make_decision(&mut self, decision: Text) {
        self.decisions.push(decision.text);
    }

    fn add_note(&mut self, note: Text) {
        self.last_note = Some(note.text);
    }

    fn record_proof(&mut self, proof: Proof) {
        self.proofs.push(proof);
    }

    fn finish_check(&mut self, finished: &CheckFinished) {
        let Some(check) = LastCheck::of(finished) else {
            return;
        };
        match check.tier {
            CheckTier::Fast => self.last_fast_check = Some(check.clone()),
            CheckTier::Full => {
                self.last_full_check = Some(check.clone());
                self.since_gate.full_check_since_gate = Some(check.clone());
            }
        }
        self.last_check = Some(check);
    }

    fn write_try(&mut self, written: WrittenTry) {
        if let Some(record) = written.record() {
            self.try_record = Some(record);
            self.try_written_since_last_run = true;
            self.since_gate.scenario_reports_since_gate.clear();
        }
    }

    fn finish_try(&mut self, finished: FinishedTry) {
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

    fn record_try_step(&mut self, step: TryStep) {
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

    fn read_try_logs(&mut self, step: TryStep) {
        self.record_scenario(step.scenario);
    }

    fn record_scenario(&mut self, scenario: Option<i64>) {
        if let Some(scenario) = scenario {
            self.since_gate.recorded_scenarios_since_gate.push(scenario);
        }
    }

    fn finish_scenario(&mut self, finished: FinishedScenario) {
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

    fn fail_runtime(&mut self, failure: RuntimeFailure) {
        self.runtime_failures.push(failure.clone());
        self.since_gate.runtime_failures_since_gate.push(failure);
    }

    fn finish_review(&mut self, review: Review) {
        self.keep_review(review);
        self.since_gate.review_since_gate = true;
    }

    fn keep_review(&mut self, review: Review) {
        let kept = review.agent.as_ref().and_then(|agent| {
            self.reviews
                .iter()
                .position(|kept| kept.agent.as_ref() == Some(agent))
        });
        let Some(index) = kept else {
            self.reviews.push(review);
            return;
        };
        if self.reviews[index].has_report() && !review.has_report() {
            return;
        }
        self.reviews[index] = review;
    }

    fn pass_gate(&mut self, sha: Option<&CommitSha>) {
        if let Some(sha) = sha {
            self.gates.push(sha.clone());
            self.since_gate = SinceGate::default();
        }
    }

    fn add_card(&mut self, card: EventId, question: CardQuestion) {
        self.cards.push(Card {
            card,
            question: question.question,
            options: question.options,
            answer: None,
        });
    }

    fn answer_card(&mut self, answered: CardAnswer) {
        for card in &mut self.cards {
            if card.card.to_string() == answered.card {
                card.answer = Some(answered.answer.clone());
            }
        }
    }
}

impl LastCheck {
    fn of(finished: &CheckFinished) -> Option<Self> {
        Some(Self {
            sha: finished.sha.clone()?,
            tier: finished.tier?,
            ok: finished.ok?,
            summary: finished.summary.clone()?,
            output: finished.output.clone(),
        })
    }

    fn is_green_fast_at(&self, head: &CommitSha) -> bool {
        self.tier == CheckTier::Fast && self.ok && self.sha == *head
    }
}

impl WrittenTry {
    fn record(self) -> Option<TryRecord> {
        match (self.none, self.reason, self.scenarios) {
            (true, Some(reason), _) => Some(TryRecord::NoTry { none: true, reason }),
            (_, _, Some(scenarios)) => Some(TryRecord::Scenarios { scenarios }),
            _ => None,
        }
    }
}

impl Review {
    fn has_report(&self) -> bool {
        self.text.is_none()
    }
}

impl NextStep {
    pub fn name(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::Check => "check",
            Self::Try => "try",
            Self::PrWorker => "pr-worker",
            Self::None => "none",
        }
    }
}

impl TaskState {
    pub fn open_card(&self) -> Option<OpenCard> {
        let open = self.cards.iter().rev().find(|card| card.answer.is_none())?;
        Some(OpenCard {
            card: open.card,
            question: open.question.clone(),
            options: open.options.clone(),
        })
    }

    pub fn gate_gaps(&self, worktree: &WorktreeHead) -> Vec<GateGap> {
        self.gaps_at(Some(worktree))
    }

    pub fn gaps_at(&self, worktree: Option<&WorktreeHead>) -> Vec<GateGap> {
        let at_head = |judge: fn(&Self, &CommitSha) -> bool| {
            worktree.is_some_and(|worktree| judge(self, &worktree.head))
        };
        let open = [
            (GateGap::Intent, self.intent.is_none()),
            (GateGap::Proof, !self.unproved_behaviours().is_empty()),
            (
                GateGap::CleanWorktree,
                worktree.is_some_and(|worktree| !worktree.clean),
            ),
            (GateGap::FastCheck, !at_head(Self::has_green_fast_check_at)),
            (GateGap::Review, !at_head(Self::has_review_for)),
            (GateGap::Try, self.try_record.is_none()),
            (GateGap::Note, self.last_note.is_none()),
        ];
        open.into_iter()
            .filter(|(_, missing)| *missing)
            .map(|(gap, _)| gap)
            .collect()
    }

    pub fn unproved_behaviours(&self) -> Vec<String> {
        let Some(intent) = &self.intent else {
            return Vec::new();
        };
        intent
            .behaviours
            .iter()
            .filter(|behaviour| !self.is_proved(behaviour))
            .cloned()
            .collect()
    }

    fn is_proved(&self, behaviour: &str) -> bool {
        self.proofs.iter().any(|proof| proof.behaviour == behaviour)
    }

    fn has_green_fast_check_at(&self, head: &CommitSha) -> bool {
        self.last_fast_check
            .as_ref()
            .is_some_and(|check| check.is_green_fast_at(head))
    }

    fn has_review_for(&self, head: &CommitSha) -> bool {
        self.since_gate.review_since_gate
            || self
                .reviews
                .iter()
                .any(|review| review.sha.as_ref() == Some(head))
    }

    pub fn next_step(&self, full_checks: bool) -> NextStep {
        if self.open_card().is_some() {
            return NextStep::None;
        }
        let Some(gate) = self.gates.last() else {
            return NextStep::Worker;
        };
        if self.since_gate.pull_request_since_gate {
            return NextStep::None;
        }
        if !full_checks {
            return self.try_step(gate);
        }
        self.full_check_step(gate)
    }

    fn full_check_step(&self, gate: &CommitSha) -> NextStep {
        let at_gate = self
            .last_full_check
            .as_ref()
            .filter(|full| full.sha == *gate);
        let Some(full) = at_gate else {
            return NextStep::Check;
        };
        if !full.ok {
            return self.step_after_red_full_check();
        }
        self.try_step(gate)
    }

    fn try_step(&self, gate: &CommitSha) -> NextStep {
        if self.try_failure_at_gate().is_some() {
            return NextStep::Worker;
        }
        if self.needs_try(gate) {
            NextStep::Try
        } else {
            NextStep::PrWorker
        }
    }

    fn step_after_red_full_check(&self) -> NextStep {
        if self.since_gate.full_check_since_gate.is_none() {
            NextStep::Check
        } else {
            NextStep::Worker
        }
    }

    fn try_failure_at_gate(&self) -> Option<TryFailure> {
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

    fn needs_try(&self, gate: &CommitSha) -> bool {
        let has_scenarios = self.has_try_scenarios();
        let ran_at_gate = !self.try_written_since_last_run
            && self
                .since_gate
                .try_runs_since_gate
                .iter()
                .any(|run| run.sha == *gate);
        has_scenarios && self.try_runs.len() < MAX_TRY_RUNS && !ran_at_gate
    }

    pub fn step_sha(&self, step: NextStep) -> Option<&CommitSha> {
        let works_on_gate = matches!(step, NextStep::Check | NextStep::Try | NextStep::PrWorker);
        self.gates.last().filter(|_| works_on_gate)
    }

    pub fn failed_full_check(&self, worktree: Option<&WorktreeHead>) -> Option<&LastCheck> {
        let full = self.since_gate.full_check_since_gate.as_ref()?;
        let red_at_gate = !full.ok && Some(&full.sha) == self.gates.last();
        (red_at_gate && self.is_at_gate(worktree)).then_some(full)
    }

    pub fn try_failure(&self, worktree: Option<&WorktreeHead>) -> Option<TryFailure> {
        if !self.is_at_gate(worktree) {
            return None;
        }
        self.try_failure_at_gate()
    }

    fn is_at_gate(&self, worktree: Option<&WorktreeHead>) -> bool {
        worktree.is_some_and(|worktree| worktree.clean && self.gates.last() == Some(&worktree.head))
    }
}
