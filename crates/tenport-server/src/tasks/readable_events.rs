use super::model::{CheckFinished, TasksEvent};
use super::state::{LastCheck, TaskFields};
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
        TasksEvent::CheckFinished(finished) => unreadable_check(finished),
        _ => TaskFields::read(event).err().map(|error| error.to_string()),
    }
}

fn unreadable_check(finished: &CheckFinished) -> Option<String> {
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
