use sqlx::SqliteConnection;

use super::model::{TaskClosed, TasksEvent};
use super::store;
use crate::events::{ApplyError, Stamp};
use crate::lanes;
use crate::pull_requests;
use crate::tracker::{self, TrackerTaskStatus};

pub(super) const TASK_IN_PROGRESS: &str = "the task is in progress";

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
            tracker::queue_status_change(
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
            tracker::queue_status_change(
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
        TasksEvent::PrChanged(changed) => pull_requests::apply_changed(conn, changed).await,
        TasksEvent::TrackerStatusChanged(changed) => {
            tracker::apply_status_changed(conn, changed).await
        }
        TasksEvent::CommitStatusWritten(written) => {
            pull_requests::apply_commit_status_written(conn, written).await
        }
    }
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

fn refuse_unless(done: bool, reason: &'static str) -> Result<(), ApplyError> {
    if done {
        Ok(())
    } else {
        Err(ApplyError::Refused(reason.to_owned()))
    }
}
