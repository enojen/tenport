use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::events::{EventId, event_enum};
use crate::name::{Name, parsed_text};
use crate::projects::ProjectId;
use crate::pull_requests::{CiResult, PullRequestNumber};
use crate::runs::Branch;
use crate::tracker::TrackerUrl;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct TaskId(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a task id starts with a letter or a digit, then has letters, digits, _ and - only")]
pub struct TaskIdError;

pub fn task_subject(project: &ProjectId, task: &TaskId) -> String {
    format!("task:{project}/{task}")
}

impl TaskId {
    pub fn parse(raw: &str) -> Result<Self, TaskIdError> {
        let mut chars = raw.chars();
        let starts_well = chars.next().is_some_and(|c| c.is_ascii_alphanumeric());
        let rest_is_safe = chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if starts_well && rest_is_safe {
            Ok(Self(raw.to_owned()))
        } else {
            Err(TaskIdError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(TaskId, TaskIdError);

event_enum! {
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
    #[serde(tag = "type")]
    pub enum TasksEvent {
        "task.created" => TaskCreated(TaskCreated),
        "task.started" => TaskStarted(TaskStarted),
        "task.closed" => TaskClosed(TaskClosed),
        "task.deleted" => TaskDeleted(TaskDeleted),
        "session.started" => SessionStarted(SessionStarted),
        "session.stopped" => SessionStopped(SessionStopped),
        "intent.written" => IntentWritten(IntentWritten),
        "decision.made" => DecisionMade(DecisionMade),
        "note.added" => NoteAdded(NoteAdded),
        "check.finished" => CheckFinished(CheckFinished),
        "proof.recorded" => ProofRecorded(ProofRecorded),
        "review.finished" => ReviewFinished(ReviewFinished),
        "try.written" => TryWritten(TryWritten),
        "gate.passed" => GatePassed(GatePassed),
        "try.finished" => TryFinished(TryFinished),
        "try.call_made" => TryCallMade(TryCallMade),
        "try.command_run" => TryCommandRun(TryCommandRun),
        "try.db_queried" => TryDbQueried(TryDbQueried),
        "try.logs_read" => TryLogsRead(TryLogsRead),
        "try.scenario_finished" => TryScenarioFinished(TryScenarioFinished),
        "runtime.failed" => RuntimeFailed(RuntimeFailed),
        "pr.opened" => PrOpened(PrOpened),
        "pr.ready_for_review" => PrReadyForReview(PrReadyForReview),
        "pr.ci_finished" => PrCiFinished(PrCiFinished),
        "pr.merged" => PrMerged(PrMerged),
        "pr.closed" => PrClosed(PrClosed),
        "pr.synchronized" => PrSynchronized(PrSynchronized),
        "pr.converted_to_draft" => PrConvertedToDraft(PrConvertedToDraft),
        "pr.mergeable_changed" => PrMergeableChanged(PrMergeableChanged),
        "card.opened" => CardOpened(CardOpened),
        "card.answered" => CardAnswered(CardAnswered),
        "card.expired" => CardExpired(CardExpired),
        "task.tracker_status_changed" => TrackerStatusChanged(TrackerStatusChanged),
        "task.commit_status_written" => CommitStatusWritten(CommitStatusWritten),
    }
}

impl TasksEvent {
    pub fn has_try_rules(&self) -> bool {
        matches!(self, Self::TryScenarioFinished(_) | Self::TryFinished(_))
    }

    pub fn subject(&self) -> String {
        task_subject(self.project(), self.task())
    }

    pub fn project(&self) -> &ProjectId {
        match self {
            Self::TaskCreated(created) => &created.project,
            Self::TaskStarted(started) => &started.project,
            Self::TaskClosed(closed) => &closed.project,
            Self::TaskDeleted(deleted) => &deleted.project,
            Self::SessionStarted(SessionStarted { project, .. })
            | Self::SessionStopped(SessionStopped { project, .. })
            | Self::IntentWritten(IntentWritten { project, .. })
            | Self::DecisionMade(DecisionMade { project, .. })
            | Self::NoteAdded(NoteAdded { project, .. })
            | Self::CheckFinished(CheckFinished { project, .. })
            | Self::ProofRecorded(ProofRecorded { project, .. })
            | Self::ReviewFinished(ReviewFinished { project, .. })
            | Self::TryWritten(TryWritten { project, .. })
            | Self::GatePassed(GatePassed { project, .. })
            | Self::TryFinished(TryFinished { project, .. })
            | Self::TryCallMade(TryCallMade { project, .. })
            | Self::TryCommandRun(TryCommandRun { project, .. })
            | Self::TryDbQueried(TryDbQueried { project, .. })
            | Self::TryLogsRead(TryLogsRead { project, .. })
            | Self::TryScenarioFinished(TryScenarioFinished { project, .. })
            | Self::RuntimeFailed(RuntimeFailed { project, .. })
            | Self::PrOpened(PrOpened { project, .. })
            | Self::PrReadyForReview(PrReadyForReview { project, .. })
            | Self::PrCiFinished(PrCiFinished { project, .. })
            | Self::PrMerged(PrMerged { project, .. })
            | Self::PrClosed(PrClosed { project, .. })
            | Self::PrSynchronized(PrSynchronized { project, .. })
            | Self::PrConvertedToDraft(PrConvertedToDraft { project, .. })
            | Self::PrMergeableChanged(PrMergeableChanged { project, .. })
            | Self::CardOpened(CardOpened { project, .. })
            | Self::CardAnswered(CardAnswered { project, .. })
            | Self::CardExpired(CardExpired { project, .. }) => project,
            Self::TrackerStatusChanged(changed) => &changed.project,
            Self::CommitStatusWritten(written) => &written.project,
        }
    }

    pub fn fields(&self) -> Option<&Map<String, Value>> {
        match self {
            Self::SessionStarted(SessionStarted { fields, .. })
            | Self::SessionStopped(SessionStopped { fields, .. })
            | Self::IntentWritten(IntentWritten { fields, .. })
            | Self::DecisionMade(DecisionMade { fields, .. })
            | Self::NoteAdded(NoteAdded { fields, .. })
            | Self::CheckFinished(CheckFinished { fields, .. })
            | Self::ProofRecorded(ProofRecorded { fields, .. })
            | Self::ReviewFinished(ReviewFinished { fields, .. })
            | Self::TryWritten(TryWritten { fields, .. })
            | Self::GatePassed(GatePassed { fields, .. })
            | Self::TryFinished(TryFinished { fields, .. })
            | Self::TryCallMade(TryCallMade { fields, .. })
            | Self::TryCommandRun(TryCommandRun { fields, .. })
            | Self::TryDbQueried(TryDbQueried { fields, .. })
            | Self::TryLogsRead(TryLogsRead { fields, .. })
            | Self::TryScenarioFinished(TryScenarioFinished { fields, .. })
            | Self::RuntimeFailed(RuntimeFailed { fields, .. })
            | Self::CardOpened(CardOpened { fields, .. })
            | Self::CardAnswered(CardAnswered { fields, .. })
            | Self::CardExpired(CardExpired { fields, .. }) => Some(fields),
            _ => None,
        }
    }

    pub fn task(&self) -> &TaskId {
        match self {
            Self::TaskCreated(created) => &created.task,
            Self::TaskStarted(started) => &started.task,
            Self::TaskClosed(closed) => &closed.task,
            Self::TaskDeleted(deleted) => &deleted.task,
            Self::SessionStarted(SessionStarted { task, .. })
            | Self::SessionStopped(SessionStopped { task, .. })
            | Self::IntentWritten(IntentWritten { task, .. })
            | Self::DecisionMade(DecisionMade { task, .. })
            | Self::NoteAdded(NoteAdded { task, .. })
            | Self::CheckFinished(CheckFinished { task, .. })
            | Self::ProofRecorded(ProofRecorded { task, .. })
            | Self::ReviewFinished(ReviewFinished { task, .. })
            | Self::TryWritten(TryWritten { task, .. })
            | Self::GatePassed(GatePassed { task, .. })
            | Self::TryFinished(TryFinished { task, .. })
            | Self::TryCallMade(TryCallMade { task, .. })
            | Self::TryCommandRun(TryCommandRun { task, .. })
            | Self::TryDbQueried(TryDbQueried { task, .. })
            | Self::TryLogsRead(TryLogsRead { task, .. })
            | Self::TryScenarioFinished(TryScenarioFinished { task, .. })
            | Self::RuntimeFailed(RuntimeFailed { task, .. })
            | Self::PrOpened(PrOpened { task, .. })
            | Self::PrReadyForReview(PrReadyForReview { task, .. })
            | Self::PrCiFinished(PrCiFinished { task, .. })
            | Self::PrMerged(PrMerged { task, .. })
            | Self::PrClosed(PrClosed { task, .. })
            | Self::PrSynchronized(PrSynchronized { task, .. })
            | Self::PrConvertedToDraft(PrConvertedToDraft { task, .. })
            | Self::PrMergeableChanged(PrMergeableChanged { task, .. })
            | Self::CardOpened(CardOpened { task, .. })
            | Self::CardAnswered(CardAnswered { task, .. })
            | Self::CardExpired(CardExpired { task, .. }) => task,
            Self::TrackerStatusChanged(changed) => &changed.task,
            Self::CommitStatusWritten(written) => &written.task,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskCreated {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = String)]
    pub title: Name,
    #[schema(value_type = String)]
    pub url: TrackerUrl,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskStarted {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub title: Option<Name>,
    #[serde(default)]
    #[schema(value_type = Option<String>)]
    pub url: Option<TrackerUrl>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "TEN-301")]
    pub branch: Option<Branch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "main")]
    pub base: Option<Branch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_on: Option<RunsOn>,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum RunsOn {
    #[default]
    Local,
    Cluster,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskClosed {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TaskDeleted {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
}

macro_rules! task_event_with_fields {
    ($($(#[$meta:meta])* $name:ident),+ $(,)?) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
            pub struct $name {
                #[schema(value_type = String)]
                pub project: ProjectId,
                #[schema(value_type = String, example = "TEN-301")]
                pub task: TaskId,
                #[serde(default)]
                #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
                pub sha: Option<CommitSha>,
                #[serde(flatten)]
                pub fields: Map<String, Value>,
            }
        )+
    };
}

task_event_with_fields!(
    #[doc = "Needs `session`."]
    SessionStarted,
    #[doc = "Needs `session`."]
    SessionStopped,
    #[doc = "Needs `goal`, `behaviours` and `new_files`."]
    IntentWritten,
    #[doc = "Needs `text`."]
    DecisionMade,
    #[doc = "Needs `text`."]
    NoteAdded,
    #[doc = "Needs `behaviour`, `file`, `test` and `failure`."]
    ProofRecorded,
    #[doc = "The review of the reviewer: either items, new_words and findings (and text), or message, the raw message of the reviewer. With message and no items, Tenport writes items, new_words and findings from the last json block of the message, or text, the message, when that block is not a review. Without message it needs `items`, `new_words` and `findings`; else it is refused with 400."]
    ReviewFinished,
    #[doc = "Needs `scenarios`, or `none` true with `reason`."]
    TryWritten,
    GatePassed,
    #[doc = "Needs `sha` and `errors`."]
    TryFinished,
    #[doc = "Reads `scenario`, `started_at`, `method`, `path` and `logs`, each optional; a wrong type is refused with 400."]
    TryCallMade,
    #[doc = "One command that the try agent ran in a Try with no service to start. It has command (the command line), exit_code, output (at most 50 lines and 64 KiB, cut like the other Try records), truncated, started_at, duration_ms and scenario. It counts as a record of its scenario, as try.call_made does."]
    TryCommandRun,
    #[doc = "Reads `scenario`, `started_at`, `method`, `path` and `logs`, each optional; a wrong type is refused with 400."]
    TryDbQueried,
    #[doc = "Reads `scenario`, `started_at`, `method`, `path` and `logs`, each optional; a wrong type is refused with 400."]
    TryLogsRead,
    #[doc = "Needs `sha`, `scenario` and `errors`."]
    TryScenarioFinished,
    #[doc = "Needs `sha` and `reason`."]
    RuntimeFailed,
    #[doc = "A question of the worker. It has `question` and `options`, and no `card` field of its own: the card is known by the `id` of this event, which `card.answered` and `card.expired` name in their `card` field."]
    CardOpened,
    #[doc = "The answer to a card. `card` is the `id` of the `card.opened` event that it answers, and `answer` is the answer."]
    CardAnswered,
    #[doc = "The end of the wait for the answer to a card, with no answer. `card` is the `id` of the `card.opened` event, and `seconds` is how long the worker waited."]
    CardExpired,
);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[doc = "Needs `sha`, `tier`, and either `ok` and `summary`, or `checks` to write them from; else it is refused with 400."]
pub struct CheckFinished {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub sha: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tier: Option<CheckTier>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "all 3 check(s) pass")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "error: test failed")]
    #[doc = "The end of the output of the checks that failed: the last 200 lines of each failed check, at most 32 KB in all, written by the check run. Absent when every check passes. A value longer than 64 KB (65536 bytes) is refused with 400."]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[doc = "The raw outcome of each check, as the client ran it. When it is set and ok is absent, Tenport writes ok, summary and output from it before it stores the event."]
    pub checks: Option<Vec<CheckOutcome>>,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CheckOutcome {
    #[schema(example = "unit")]
    pub name: String,
    #[schema(example = "cargo test")]
    pub command: String,
    #[doc = "The exit code of the first run"]
    pub exit_code: i64,
    #[doc = "The exit code of the rerun; null when the first run passed and there was no rerun"]
    pub rerun_exit_code: Option<i64>,
    #[doc = "True when the last run was stopped at its timeout"]
    pub timed_out: bool,
    pub duration_ms: i64,
    #[schema(example = ".tenbox/checks/unit.log")]
    #[doc = "The path of the log of the check, for the reader of the summary"]
    pub log: String,
    #[doc = "The end of the output of the last run, at most 64 KB (65536 bytes); a longer one is refused with 400"]
    pub output: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrOpened {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[serde(default)]
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub sha: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<i64>, example = 12)]
    pub number: Option<PullRequestNumber>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "https://github.com/enojen/tenport/pull/12")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrReadyForReview {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrCiFinished {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
    #[schema(value_type = String, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub sha: CommitSha,
    pub ci: CiResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrMerged {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
    #[schema(value_type = String, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub merge_commit_sha: CommitSha,
    pub head_in_base: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrClosed {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrSynchronized {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
    #[schema(value_type = String, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub head_sha: CommitSha,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrConvertedToDraft {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrMergeableChanged {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
    pub mergeable: bool,
    #[schema(example = "clean")]
    pub mergeable_state: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CheckTier {
    Fast,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct CommitSha(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a commit sha is 40 or 64 lower-case hex digits")]
pub struct CommitShaError;

impl CommitSha {
    pub fn parse(raw: &str) -> Result<Self, CommitShaError> {
        let full_length = raw.len() == 40 || raw.len() == 64;
        let lower_hex = raw
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c));
        if full_length && lower_hex {
            Ok(Self(raw.to_owned()))
        } else {
            Err(CommitShaError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(CommitSha, CommitShaError);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TrackerTaskStatus {
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TrackerStatusChanged {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    pub event: EventId,
    pub status: TrackerTaskStatus,
    #[schema(example = "in progress")]
    pub result: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct CommitStatusWritten {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    pub event: EventId,
    #[schema(value_type = String, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub sha: CommitSha,
    #[schema(example = "tenbox/fast")]
    pub context: String,
    #[schema(example = "success")]
    pub state: String,
    #[schema(example = "success")]
    pub result: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerStatusChange {
    pub project: ProjectId,
    pub task: TaskId,
    pub status: TrackerTaskStatus,
    pub event: EventId,
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartedTask {
    pub title: Option<Name>,
    pub branch: Option<Branch>,
    pub base: Option<Branch>,
    pub runs_on: RunsOn,
    pub in_progress: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LastChecks {
    pub fast: Option<CheckFinished>,
    pub full: Option<CheckFinished>,
}
