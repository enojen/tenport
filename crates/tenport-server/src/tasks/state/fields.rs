use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::Session;
use super::cards::{CardAnswer, CardQuestion};
use super::intent::{Intent, Proof, Text};
use super::reviews::Review;
use super::tries::{FinishedScenario, FinishedTry, RuntimeFailure, TryRecord, TryStep, WrittenTry};
use crate::tasks::model::{CommitSha, TasksEvent, TryCallMade, TryCommandRun, TryDbQueried};

pub(in crate::tasks) enum TaskFields {
    SessionStarted(Session),
    SessionStopped(Session),
    IntentWritten(Intent),
    DecisionMade(Text),
    NoteAdded(Text),
    ProofRecorded(Proof),
    TryWritten(TryRecord),
    TryFinished(FinishedTry),
    TryStep(TryStep),
    TryLogsRead(TryStep),
    TryScenarioFinished(FinishedScenario),
    RuntimeFailed(RuntimeFailure),
    ReviewFinished(Review),
    CardOpened(CardQuestion),
    CardAnswered(CardAnswer),
}

#[derive(Debug, thiserror::Error)]
pub(in crate::tasks) enum TaskFieldsError {
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error("needs `none` true with `reason`, or `scenarios`")]
    NoTryRecord,
}

impl TaskFields {
    pub(in crate::tasks) fn read(event: &TasksEvent) -> Result<Option<Self>, TaskFieldsError> {
        match event {
            TasksEvent::SessionStarted(e) => {
                read_as(e.sha.as_ref(), &e.fields, Self::SessionStarted)
            }
            TasksEvent::SessionStopped(e) => {
                read_as(e.sha.as_ref(), &e.fields, Self::SessionStopped)
            }
            TasksEvent::IntentWritten(e) => read_as(e.sha.as_ref(), &e.fields, Self::IntentWritten),
            TasksEvent::DecisionMade(e) => read_as(e.sha.as_ref(), &e.fields, Self::DecisionMade),
            TasksEvent::NoteAdded(e) => read_as(e.sha.as_ref(), &e.fields, Self::NoteAdded),
            TasksEvent::ProofRecorded(e) => read_as(e.sha.as_ref(), &e.fields, Self::ProofRecorded),
            TasksEvent::TryWritten(e) => read_try_record(e.sha.as_ref(), &e.fields),
            TasksEvent::TryFinished(e) => read_as(e.sha.as_ref(), &e.fields, Self::TryFinished),
            TasksEvent::TryCallMade(TryCallMade { sha, fields, .. })
            | TasksEvent::TryCommandRun(TryCommandRun { sha, fields, .. })
            | TasksEvent::TryDbQueried(TryDbQueried { sha, fields, .. }) => {
                read_as(sha.as_ref(), fields, Self::TryStep)
            }
            TasksEvent::TryLogsRead(e) => read_as(e.sha.as_ref(), &e.fields, Self::TryLogsRead),
            TasksEvent::TryScenarioFinished(e) => {
                read_as(e.sha.as_ref(), &e.fields, Self::TryScenarioFinished)
            }
            TasksEvent::RuntimeFailed(e) => read_as(e.sha.as_ref(), &e.fields, Self::RuntimeFailed),
            TasksEvent::ReviewFinished(e) => {
                read_as(e.sha.as_ref(), &e.fields, Self::ReviewFinished)
            }
            TasksEvent::CardOpened(e) => read_as(e.sha.as_ref(), &e.fields, Self::CardOpened),
            TasksEvent::CardAnswered(e) => read_as(e.sha.as_ref(), &e.fields, Self::CardAnswered),
            TasksEvent::TaskCreated(_)
            | TasksEvent::StepRunStarted(_)
            | TasksEvent::StepRunFailed(_)
            | TasksEvent::TaskStarted(_)
            | TasksEvent::TaskClosed(_)
            | TasksEvent::TaskDeleted(_)
            | TasksEvent::CheckFinished(_)
            | TasksEvent::GatePassed(_)
            | TasksEvent::PrOpened(_)
            | TasksEvent::PrChanged(_)
            | TasksEvent::CardExpired(_)
            | TasksEvent::TrackerStatusChanged(_)
            | TasksEvent::CommitStatusWritten(_) => Ok(None),
        }
    }
}

fn read_as<T: DeserializeOwned>(
    sha: Option<&CommitSha>,
    fields: &Map<String, Value>,
    variant: impl FnOnce(T) -> TaskFields,
) -> Result<Option<TaskFields>, TaskFieldsError> {
    Ok(Some(variant(try_read(sha, fields)?)))
}

fn read_try_record(
    sha: Option<&CommitSha>,
    fields: &Map<String, Value>,
) -> Result<Option<TaskFields>, TaskFieldsError> {
    let written: WrittenTry = try_read(sha, fields)?;
    let record = written.record().ok_or(TaskFieldsError::NoTryRecord)?;
    Ok(Some(TaskFields::TryWritten(record)))
}

pub(in crate::tasks) fn read<T: DeserializeOwned>(
    sha: Option<&CommitSha>,
    fields: &Map<String, Value>,
) -> Option<T> {
    try_read(sha, fields).ok()
}

fn try_read<T: DeserializeOwned>(
    sha: Option<&CommitSha>,
    fields: &Map<String, Value>,
) -> Result<T, serde_json::Error> {
    let mut all = fields.clone();
    if let Some(sha) = sha {
        all.insert("sha".to_owned(), Value::String(sha.to_string()));
    }
    serde_json::from_value(Value::Object(all))
}
