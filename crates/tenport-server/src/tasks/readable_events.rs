use serde::de::DeserializeOwned;

use super::model::{CommitSha, TasksEvent};
use super::state::{
    CardAnswer, CardQuestion, FinishedScenario, FinishedTry, Intent, LastCheck, Proof, Review,
    RuntimeFailure, Session, Text, TryStep, WrittenTry, try_read,
};
use super::{Reported, TasksError};

pub fn require_readable_events(reported: &[Reported]) -> Result<(), TasksError> {
    reported
        .iter()
        .try_for_each(|reported| match unreadable_reason(&reported.event) {
            Some(reason) => Err(TasksError::UnreadableEvent {
                kind: reported.event.kind(),
                reason,
            }),
            None => Ok(()),
        })
}

fn unreadable_reason(event: &TasksEvent) -> Option<String> {
    match event {
        TasksEvent::SessionStarted(e) => reading::<Session>(e.sha.as_ref(), event),
        TasksEvent::SessionStopped(e) => reading::<Session>(e.sha.as_ref(), event),
        TasksEvent::IntentWritten(e) => reading::<Intent>(e.sha.as_ref(), event),
        TasksEvent::DecisionMade(e) => reading::<Text>(e.sha.as_ref(), event),
        TasksEvent::NoteAdded(e) => reading::<Text>(e.sha.as_ref(), event),
        TasksEvent::ProofRecorded(e) => reading::<Proof>(e.sha.as_ref(), event),
        TasksEvent::CheckFinished(_) => unreadable_check(event),
        TasksEvent::TryWritten(e) => unreadable_try_record(e.sha.as_ref(), event),
        TasksEvent::TryFinished(e) => reading::<FinishedTry>(e.sha.as_ref(), event),
        TasksEvent::TryCallMade(e) => reading::<TryStep>(e.sha.as_ref(), event),
        TasksEvent::TryCommandRun(e) => reading::<TryStep>(e.sha.as_ref(), event),
        TasksEvent::TryDbQueried(e) => reading::<TryStep>(e.sha.as_ref(), event),
        TasksEvent::TryLogsRead(e) => reading::<TryStep>(e.sha.as_ref(), event),
        TasksEvent::TryScenarioFinished(e) => reading::<FinishedScenario>(e.sha.as_ref(), event),
        TasksEvent::RuntimeFailed(e) => reading::<RuntimeFailure>(e.sha.as_ref(), event),
        TasksEvent::ReviewFinished(e) => reading::<Review>(e.sha.as_ref(), event),
        TasksEvent::CardOpened(e) => reading::<CardQuestion>(e.sha.as_ref(), event),
        TasksEvent::CardAnswered(e) => reading::<CardAnswer>(e.sha.as_ref(), event),
        _ => None,
    }
}

fn reading<T: DeserializeOwned>(sha: Option<&CommitSha>, event: &TasksEvent) -> Option<String> {
    let fields = event.fields()?;
    try_read::<T>(sha, fields)
        .err()
        .map(|error| error.to_string())
}

fn unreadable_try_record(sha: Option<&CommitSha>, event: &TasksEvent) -> Option<String> {
    let fields = event.fields()?;
    match try_read::<WrittenTry>(sha, fields) {
        Err(error) => Some(error.to_string()),
        Ok(written) => written
            .record()
            .is_none()
            .then(|| "needs `none` true with `reason`, or `scenarios`".to_owned()),
    }
}

fn unreadable_check(event: &TasksEvent) -> Option<String> {
    let TasksEvent::CheckFinished(finished) = event else {
        return None;
    };
    if LastCheck::of(finished).is_some() {
        return None;
    }
    let missing = [
        ("sha", finished.sha.is_none()),
        ("tier", finished.tier.is_none()),
        ("ok", finished.ok.is_none()),
        ("summary", finished.summary.is_none()),
    ]
    .into_iter()
    .filter(|(_, absent)| *absent)
    .map(|(field, _)| format!("`{field}`"))
    .collect::<Vec<_>>();
    Some(format!(
        "missing {}, or `checks` to write them from",
        missing.join(", ")
    ))
}
