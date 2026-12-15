mod check_outcomes;
mod model;
mod review_messages;
mod state;
mod store;
mod try_rules;

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::accounts::UserId;
use crate::db::Db;
use crate::events::{
    self, Actor, Appended, ApplyError, Entry, Event, EventId, EventsError, Positioned, Stamp,
};
use crate::lanes;
use crate::projects::{self, ProjectId, ProjectsError};
use crate::pull_requests;
use crate::runs::{Branch, RunCaller, Runs, RunsError};

pub use model::{
    CheckFinished, CheckTier, CommitSha, CommitStatusWritten, GatePassed, LastChecks, PrCiFinished,
    PrClosed, PrConvertedToDraft, PrMergeableChanged, PrMerged, PrOpened, PrReadyForReview,
    PrSynchronized, RunsOn, RuntimeFailed, StartedTask, StepRunFailed, StepRunStarted, TaskClosed,
    TaskCreated, TaskDeleted, TaskId, TaskIdError, TaskStarted, TasksEvent, TrackerStatusChange,
    TrackerStatusChanged, TrackerTaskStatus,
};
pub use state::{
    Card, Finding, GateGap, Intent, LastCheck, NewWord, NextStep, OpenCard, Proof, Review,
    ReviewItem, RuntimeFailure, ScenarioReport, SinceGate, TaskState, TryFailure, TryRecord,
    TryRun, WorktreeHead,
};
pub use try_rules::TryRefusal;

const CHECK_FINISHED: &str = "check.finished";
const TASK_STARTED: &str = "task.started";
const CHECK_OUTPUT_LIMIT_BYTES: usize = 65536;
const ALL_EVENTS: i64 = i64::MAX;
const TASK_IN_PROGRESS: &str = "the task is in progress";

#[derive(Debug, thiserror::Error)]
pub enum TasksError {
    #[error("only Tenport writes {kind}: send DELETE /tasks/{{task}}?project=<id>")]
    EventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it changes the status in the tracker")]
    TrackerEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}: send POST /pull-requests")]
    PullRequestEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}: send POST /tasks/{{task}}/gate")]
    GateEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it reads the pull request on GitHub")]
    ServerEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, when it starts the run of a step")]
    StepEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it writes the commit status on GitHub")]
    CommitStatusEventNotAllowed { kind: &'static str },
    #[error("the gate refuses {task}: missing {}", named_gaps(missing, unproved))]
    GateRefused {
        task: TaskId,
        missing: Vec<GateGap>,
        unproved: Vec<String>,
    },
    #[error(
        "scenario {scenario} of {task} has no call, query or log read of its own since the last gate.passed"
    )]
    ScenarioWithoutRecords { task: TaskId, scenario: i64 },
    #[error("scenario {} of {task} has no report at {sha}", joined(scenarios))]
    UnreportedScenarios {
        task: TaskId,
        sha: CommitSha,
        scenarios: Vec<i64>,
    },
    #[error(
        "{task} has a Try run at {sha} for its last Try record already; write a new Try record or make a new commit"
    )]
    TryFinished { task: TaskId, sha: CommitSha },
    #[error("{task} is in progress: it has a task.started and no task.closed after it")]
    TaskInProgress {
        task: TaskId,
        branch: Option<Branch>,
    },
    #[error("{kind}: output is longer than {limit} bytes")]
    OutputTooLong { kind: &'static str, limit: usize },
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Runs(#[from] RunsError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read the tasks: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct Reported {
    pub id: EventId,
    pub at: OffsetDateTime,
    pub event: TasksEvent,
}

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
    require_try_rules(db, &reported).await?;
    let entries: Vec<Entry> = reported
        .into_iter()
        .map(|reported| Entry {
            id: reported.id,
            at: reported.at,
            actor: sender.actor.clone(),
            event: Event::Tasks(judged(reported.event)),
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

pub async fn list_events(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Positioned<Reported>>, TasksError> {
    projects::require_member(db, user, project).await?;
    let subject = model::task_subject(project, task);
    let entries = events::list_of_subject(db, &subject, after, limit).await?;
    Ok(entries
        .into_iter()
        .filter_map(positioned_reported)
        .collect())
}

pub async fn fold_task(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
) -> Result<TaskState, TasksError> {
    projects::require_member(db, user, project).await?;
    fold_task_of_server(db, project, task).await
}

pub async fn fold_task_of_server(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<TaskState, TasksError> {
    let subject = model::task_subject(project, task);
    let entries = events::list_of_subject(db, &subject, None, ALL_EVENTS).await?;
    let reported: Vec<Reported> = entries
        .into_iter()
        .filter_map(positioned_reported)
        .map(|positioned| positioned.value)
        .collect();
    Ok(state::fold(&reported))
}

pub async fn find_user_who_started(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<UserId>, TasksError> {
    let subject = model::task_subject(project, task);
    let started = events::list_of_subject_and_kind(db, &subject, TASK_STARTED).await?;
    Ok(started.last().and_then(|entry| match &entry.actor {
        Actor::User(user) => Some(user.clone()),
        _ => None,
    }))
}

pub fn worktree_of(state: &TaskState, given: Option<WorktreeHead>) -> Option<WorktreeHead> {
    given.or_else(|| state.worktree.clone())
}

pub async fn pass_gate(
    db: &Db,
    sender: GateSender<'_>,
    project: &ProjectId,
    task: &TaskId,
    worktree: &WorktreeHead,
) -> Result<PassedGate, TasksError> {
    let state = fold_task(db, sender.user, project, task).await?;
    let gaps = state.gate_gaps(worktree);
    let (warnings, missing): (Vec<GateGap>, Vec<GateGap>) =
        gaps.into_iter().partition(|gap| gap.is_warning());
    if !missing.is_empty() {
        return Err(TasksError::GateRefused {
            task: task.clone(),
            missing,
            unproved: state.unproved_behaviours(),
        });
    }
    let passed = GatePassed {
        project: project.clone(),
        task: task.clone(),
        sha: Some(worktree.head.clone()),
        fields: serde_json::Map::new(),
    };
    let event = Event::Tasks(TasksEvent::GatePassed(passed));
    events::append(db, sender.actor, event).await?;
    let state = fold_task(db, sender.user, project, task).await?;
    Ok(PassedGate { warnings, state })
}

pub struct GateSender<'a> {
    pub user: &'a UserId,
    pub actor: Actor,
}

pub struct PassedGate {
    pub warnings: Vec<GateGap>,
    pub state: TaskState,
}

fn joined(scenarios: &[i64]) -> String {
    let named: Vec<String> = scenarios.iter().map(i64::to_string).collect();
    named.join(", ")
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

impl TasksError {
    fn of_try_refusal(task: &TaskId, refusal: TryRefusal) -> Self {
        let task = task.clone();
        match refusal {
            TryRefusal::ScenarioWithoutRecords { scenario } => {
                Self::ScenarioWithoutRecords { task, scenario }
            }
            TryRefusal::UnreportedScenarios { sha, scenarios } => Self::UnreportedScenarios {
                task,
                sha,
                scenarios,
            },
            TryRefusal::TryFinished { sha } => Self::TryFinished { task, sha },
        }
    }
}

fn named_gaps(missing: &[GateGap], unproved: &[String]) -> String {
    let named: Vec<String> = missing
        .iter()
        .map(|gap| named_gap(*gap, unproved))
        .collect();
    named.join(", ")
}

fn named_gap(gap: GateGap, unproved: &[String]) -> String {
    if gap != GateGap::Proof || unproved.is_empty() {
        return gap.name().to_owned();
    }
    let quoted: Vec<String> = unproved
        .iter()
        .map(|behaviour| format!("{behaviour:?}"))
        .collect();
    format!("proof ({})", quoted.join(", "))
}

fn positioned_reported(positioned: Positioned<Entry>) -> Option<Positioned<Reported>> {
    let Positioned { position, value } = positioned;
    match value.event {
        Event::Tasks(event) => Some(Positioned {
            position,
            value: Reported {
                id: value.id,
                at: value.at,
                event,
            },
        }),
        _ => None,
    }
}

pub async fn find_task(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<StartedTask>, TasksError> {
    Ok(store::find_task(db, project, task).await?)
}

pub async fn find_last_checks(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<LastChecks, TasksError> {
    let subject = model::task_subject(project, task);
    let mut entries = events::list_of_subject_and_kind(db, &subject, CHECK_FINISHED).await?;
    entries.sort_by_key(|entry| (entry.at, entry.id));
    Ok(entries.into_iter().fold(LastChecks::default(), with_check))
}

fn with_check(mut last: LastChecks, entry: Entry) -> LastChecks {
    let Event::Tasks(TasksEvent::CheckFinished(check)) = entry.event else {
        return last;
    };
    match check.tier {
        Some(CheckTier::Fast) => last.fast = Some(check),
        Some(CheckTier::Full) => last.full = Some(check),
        None => {}
    }
    last
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &TasksEvent,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    match event {
        TasksEvent::TaskCreated(created) => {
            Ok(store::insert_created_task(conn, created, stamp).await?)
        }
        TasksEvent::TaskStarted(started) => {
            lanes::refuse_task_waiting(conn, &started.project, &started.task).await?;
            refuse_unless(
                store::insert_task(conn, started, stamp).await?,
                TASK_IN_PROGRESS,
            )?;
            queue_status_change(
                conn,
                &started.project,
                &started.task,
                TrackerTaskStatus::InProgress,
                stamp,
            )
            .await
        }
        TasksEvent::TaskClosed(closed) => {
            refuse_unless(
                close_task(conn, closed, stamp).await?,
                "the task is not open",
            )?;
            queue_status_change(
                conn,
                &closed.project,
                &closed.task,
                TrackerTaskStatus::Done,
                stamp,
            )
            .await
        }
        TasksEvent::TaskDeleted(deleted) => Ok(store::delete_task(conn, deleted).await?),
        TasksEvent::CheckFinished(check) => {
            pull_requests::apply_check_finished(conn, check, stamp).await
        }
        TasksEvent::SessionStarted(_)
        | TasksEvent::SessionStopped(_)
        | TasksEvent::IntentWritten(_)
        | TasksEvent::DecisionMade(_)
        | TasksEvent::NoteAdded(_)
        | TasksEvent::ProofRecorded(_)
        | TasksEvent::ReviewFinished(_)
        | TasksEvent::TryWritten(_)
        | TasksEvent::GatePassed(_)
        | TasksEvent::TryFinished(_)
        | TasksEvent::TryCallMade(_)
        | TasksEvent::TryCommandRun(_)
        | TasksEvent::TryDbQueried(_)
        | TasksEvent::TryLogsRead(_)
        | TasksEvent::TryScenarioFinished(_)
        | TasksEvent::RuntimeFailed(_)
        | TasksEvent::StepRunStarted(_)
        | TasksEvent::StepRunFailed(_)
        | TasksEvent::CardOpened(_)
        | TasksEvent::CardAnswered(_)
        | TasksEvent::CardExpired(_) => Ok(()),
        TasksEvent::PrOpened(opened) => pull_requests::apply_opened(conn, opened, stamp).await,
        TasksEvent::PrReadyForReview(ready) => {
            pull_requests::apply_ready_for_review(conn, ready).await
        }
        TasksEvent::PrCiFinished(finished) => {
            pull_requests::apply_ci_finished(conn, finished).await
        }
        TasksEvent::PrMerged(merged) => pull_requests::apply_merged(conn, merged).await,
        TasksEvent::PrClosed(closed) => pull_requests::apply_closed(conn, closed).await,
        TasksEvent::PrSynchronized(synchronized) => {
            pull_requests::apply_synchronized(conn, synchronized).await
        }
        TasksEvent::PrConvertedToDraft(converted) => {
            pull_requests::apply_converted_to_draft(conn, converted).await
        }
        TasksEvent::PrMergeableChanged(changed) => {
            pull_requests::apply_mergeable_changed(conn, changed).await
        }
        TasksEvent::TrackerStatusChanged(changed) => {
            Ok(store::delete_tracker_status_change(conn, changed).await?)
        }
        TasksEvent::CommitStatusWritten(written) => {
            pull_requests::apply_commit_status_written(conn, written).await
        }
    }
}

async fn queue_status_change(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    task: &TaskId,
    status: TrackerTaskStatus,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    let tracker = projects::find_tracker_of_project(&mut *conn, project).await?;
    let named = tracker.is_some_and(|tracker| tracker.statuses.name_of(status).is_some());
    if named {
        store::insert_tracker_status_change(conn, project, task, status, stamp).await?;
    }
    Ok(())
}

async fn close_task(
    conn: &mut SqliteConnection,
    closed: &TaskClosed,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    if stamp.is_server() {
        store::insert_or_close_task(conn, closed, stamp).await
    } else {
        store::update_task_closed(conn, closed, stamp).await
    }
}

pub async fn close_of_issue(db: &Db, closed: TaskClosed) -> Result<(), TasksError> {
    let event = Event::Tasks(TasksEvent::TaskClosed(closed));
    match events::append(db, Actor::Server, event).await {
        Err(EventsError::Refused { .. }) => Ok(()),
        appended => appended.map(drop).map_err(TasksError::from),
    }
}

pub async fn list_tracker_status_changes(db: &Db) -> Result<Vec<TrackerStatusChange>, TasksError> {
    Ok(store::list_tracker_status_changes(db).await?)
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
        TasksEvent::PrOpened(_) | TasksEvent::PrReadyForReview(_) => {
            Err(TasksError::PullRequestEventNotAllowed { kind })
        }
        TasksEvent::GatePassed(_) => Err(TasksError::GateEventNotAllowed { kind }),
        TasksEvent::StepRunStarted(_) | TasksEvent::StepRunFailed(_) => {
            Err(TasksError::StepEventNotAllowed { kind })
        }
        TasksEvent::PrCiFinished(_)
        | TasksEvent::PrMerged(_)
        | TasksEvent::PrClosed(_)
        | TasksEvent::PrSynchronized(_)
        | TasksEvent::PrConvertedToDraft(_)
        | TasksEvent::PrMergeableChanged(_) => Err(TasksError::ServerEventNotAllowed { kind }),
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

fn refuse_unless(done: bool, reason: &'static str) -> Result<(), ApplyError> {
    if done {
        Ok(())
    } else {
        Err(ApplyError::Refused(reason.to_owned()))
    }
}
