use std::collections::HashSet;

use tokio::sync::Mutex;

use super::applying::TASK_IN_PROGRESS;
use super::error::TasksError;
use super::model::{
    CheckFinished, Reported, TaskClosed, TaskCreated, TaskDeleted, TaskId, TasksEvent,
};
use super::reading::{ALL_EVENTS, positioned_reported};
use super::{check_outcomes, model, readable_events, review_messages, state, store};
use crate::accounts::UserId;
use crate::db::Db;
use crate::events::{self, Actor, Appended, Entry, Event, EventId, EventsError};
use crate::projects::{self, ProjectId};
use crate::runs::{RunCaller, Runs};

const CHECK_OUTPUT_LIMIT_BYTES: usize = 65536;
pub(super) static CHECKING_AND_WRITING: Mutex<()> = Mutex::const_new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    pub stored: usize,
    pub skipped: usize,
}

pub async fn delete_task(
    db: &Db,
    runs: &Runs,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
) -> Result<(), TasksError> {
    let project = projects::require_member(db, user, project).await?;
    let _idle = runs.lock_idle_task(&project, task, None).await?;
    let deleted = TaskDeleted {
        project: project.id,
        task: task.clone(),
    };
    let event = Event::Tasks(TasksEvent::TaskDeleted(deleted));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(())
}

pub async fn record_created(
    db: &Db,
    user: &UserId,
    created: TaskCreated,
) -> Result<(), TasksError> {
    let event = Event::Tasks(TasksEvent::TaskCreated(created));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(())
}

pub async fn record_events(
    db: &Db,
    user: &UserId,
    reported: Vec<Reported>,
) -> Result<Recorded, TasksError> {
    let sender = Sender {
        user,
        actor: Actor::User(user.clone()),
    };
    record_events_of(db, sender, reported).await
}

pub async fn record_events_of_run(
    db: &Db,
    caller: &RunCaller,
    reported: Vec<Reported>,
) -> Result<Recorded, TasksError> {
    for reported in &reported {
        caller.require_task(reported.event.project(), reported.event.task())?;
    }
    let sender = Sender {
        user: &caller.user,
        actor: Actor::Run(caller.run.clone()),
    };
    record_events_of(db, sender, reported).await
}

struct Sender<'a> {
    user: &'a UserId,
    actor: Actor,
}

async fn record_events_of(
    db: &Db,
    sender: Sender<'_>,
    reported: Vec<Reported>,
) -> Result<Recorded, TasksError> {
    require_allowed_events(&reported)?;
    require_member_of_all(db, sender.user, &reported).await?;
    let reported = judged_all(reported);
    readable_events::require_readable_events(&reported)?;
    let _checking_and_writing = CHECKING_AND_WRITING.lock().await;
    require_try_rules(db, &reported).await?;
    let entries: Vec<Entry> = reported
        .into_iter()
        .map(|reported| Entry {
            id: reported.id,
            at: reported.at,
            actor: sender.actor.clone(),
            event: Event::Tasks(reported.event),
        })
        .collect();
    let appended = match events::append_entries(db, &entries).await {
        Err(EventsError::Refused { id, reason }) if reason == TASK_IN_PROGRESS => {
            return Err(task_in_progress(db, &entries, id).await);
        }
        appended => appended?,
    };
    let stored = appended.iter().filter(|a| **a == Appended::New).count();
    Ok(Recorded {
        stored,
        skipped: appended.len() - stored,
    })
}

fn judged_all(reported: Vec<Reported>) -> Vec<Reported> {
    reported
        .into_iter()
        .map(|reported| Reported {
            event: judged(reported.event),
            ..reported
        })
        .collect()
}

fn judged(event: TasksEvent) -> TasksEvent {
    match event {
        TasksEvent::CheckFinished(check) => {
            TasksEvent::CheckFinished(check_outcomes::judged(check))
        }
        TasksEvent::ReviewFinished(review) => {
            TasksEvent::ReviewFinished(review_messages::parsed(review))
        }
        other => other,
    }
}

async fn task_in_progress(db: &Db, entries: &[Entry], id: EventId) -> TasksError {
    let started = entries.iter().find_map(|entry| match &entry.event {
        Event::Tasks(TasksEvent::TaskStarted(started)) if entry.id == id => Some(started),
        _ => None,
    });
    let Some(started) = started else {
        return TasksError::Events(EventsError::Refused {
            id,
            reason: TASK_IN_PROGRESS.to_owned(),
        });
    };
    match store::find_task(db, &started.project, &started.task).await {
        Ok(found) => TasksError::TaskInProgress {
            task: started.task.clone(),
            branch: found.and_then(|task| task.branch),
        },
        Err(error) => TasksError::Database(error),
    }
}

async fn require_try_rules(db: &Db, reported: &[Reported]) -> Result<(), TasksError> {
    let mut checked = HashSet::new();
    for sent in reported.iter().filter(|sent| sent.event.has_try_rules()) {
        let subject = subject_of(sent);
        if checked.insert(subject.clone()) {
            require_try_rules_of_task(db, &subject, reported).await?;
        }
    }
    Ok(())
}

async fn require_try_rules_of_task(
    db: &Db,
    subject: &str,
    reported: &[Reported],
) -> Result<(), TasksError> {
    let stored: Vec<Reported> = events::list_of_subject(db, subject, None, ALL_EVENTS)
        .await?
        .into_iter()
        .filter_map(positioned_reported)
        .map(|positioned| positioned.value)
        .collect();
    let stored_ids: HashSet<EventId> = stored.iter().map(|event| event.id).collect();
    let mut state = state::fold(&stored);
    let new_of_task = reported
        .iter()
        .filter(|sent| subject_of(sent) == subject && !stored_ids.contains(&sent.id));
    for sent in new_of_task {
        if let Some(refusal) = state.try_refusal(&sent.event) {
            return Err(TasksError::of_try_refusal(sent.event.task(), refusal));
        }
        state.apply(sent);
    }
    Ok(())
}

fn subject_of(reported: &Reported) -> String {
    model::task_subject(reported.event.project(), reported.event.task())
}

pub async fn close_of_issue(db: &Db, closed: TaskClosed) -> Result<(), TasksError> {
    let event = Event::Tasks(TasksEvent::TaskClosed(closed));
    match events::append(db, Actor::Server, event).await {
        Err(EventsError::Refused { .. }) => Ok(()),
        appended => appended.map(drop).map_err(TasksError::from),
    }
}

fn require_allowed_events(reported: &[Reported]) -> Result<(), TasksError> {
    reported
        .iter()
        .try_for_each(|reported| require_allowed_event(&reported.event))
}

fn require_allowed_event(event: &TasksEvent) -> Result<(), TasksError> {
    let kind = event.kind();
    match event {
        TasksEvent::TaskDeleted(_) => Err(TasksError::EventNotAllowed { kind }),
        TasksEvent::TrackerStatusChanged(_) => Err(TasksError::TrackerEventNotAllowed { kind }),
        TasksEvent::CommitStatusWritten(_) => Err(TasksError::CommitStatusEventNotAllowed { kind }),
        TasksEvent::PrOpened(_) => Err(TasksError::PullRequestEventNotAllowed { kind }),
        TasksEvent::GatePassed(_) => Err(TasksError::GateEventNotAllowed { kind }),
        TasksEvent::StepRunStarted(_) | TasksEvent::StepRunFailed(_) => {
            Err(TasksError::StepEventNotAllowed { kind })
        }
        TasksEvent::PrChanged(_) => Err(TasksError::ServerEventNotAllowed { kind }),
        TasksEvent::CheckFinished(check) => require_output_within_limit(kind, check),
        _ => Ok(()),
    }
}

fn require_output_within_limit(
    kind: &'static str,
    check: &CheckFinished,
) -> Result<(), TasksError> {
    let raw_lengths = check.checks.iter().flatten().map(|raw| raw.output.len());
    let longest = raw_lengths
        .chain(check.output.as_deref().map(str::len))
        .max()
        .unwrap_or(0);
    if longest > CHECK_OUTPUT_LIMIT_BYTES {
        return Err(TasksError::OutputTooLong {
            kind,
            limit: CHECK_OUTPUT_LIMIT_BYTES,
        });
    }
    Ok(())
}

async fn require_member_of_all(
    db: &Db,
    user: &UserId,
    reported: &[Reported],
) -> Result<(), TasksError> {
    let projects: HashSet<&ProjectId> = reported.iter().map(|r| r.event.project()).collect();
    for project in projects {
        projects::require_member(db, user, project).await?;
    }
    Ok(())
}
