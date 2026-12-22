use sqlx::{SqliteConnection, SqliteExecutor};
use time::OffsetDateTime;

use super::model::{TrackerStatusChange, TrackerStatusChanged, TrackerTaskStatus};
use crate::events::{EventId, Stamp};
use crate::projects::ProjectId;
use crate::tasks::TaskId;

pub async fn insert_tracker_status_change(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    task: &TaskId,
    status: TrackerTaskStatus,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into tracker_status_changes (project_id, task_id, status, event_id)
         values (?, ?, ?, ?)
         on conflict (project_id, task_id)
         do update set status = excluded.status, event_id = excluded.event_id",
        project,
        task,
        status,
        stamp.id,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn delete_tracker_status_change(
    conn: &mut SqliteConnection,
    changed: &TrackerStatusChanged,
) -> Result<(), sqlx::Error> {
    let event = changed.event.to_string();
    sqlx::query!(
        "delete from tracker_status_changes where project_id = ? and task_id = ? and event_id = ?",
        changed.project,
        changed.task,
        event,
    )
    .execute(conn)
    .await?;
    Ok(())
}

struct TrackerStatusChangeRow {
    project: ProjectId,
    task: TaskId,
    status: TrackerTaskStatus,
    event: String,
    at: OffsetDateTime,
}

pub async fn list_tracker_status_changes(
    executor: impl SqliteExecutor<'_>,
) -> Result<Vec<TrackerStatusChange>, sqlx::Error> {
    let rows = sqlx::query_as!(
        TrackerStatusChangeRow,
        r#"select changes.project_id as "project: _", changes.task_id as "task: _",
                  changes.status as "status: _", changes.event_id as "event!",
                  events.at as "at: _"
           from tracker_status_changes as changes join events on events.id = changes.event_id
           order by events.at"#,
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter().map(tracker_status_change).collect()
}

fn tracker_status_change(row: TrackerStatusChangeRow) -> Result<TrackerStatusChange, sqlx::Error> {
    let event = EventId::parse(&row.event).map_err(|error| sqlx::Error::Decode(Box::new(error)))?;
    Ok(TrackerStatusChange {
        project: row.project,
        task: row.task,
        status: row.status,
        event,
        at: row.at,
    })
}

#[cfg(test)]
pub async fn count_tracker_status_changes(
    executor: impl SqliteExecutor<'_>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!("select count(*) from tracker_status_changes")
        .fetch_one(executor)
        .await
}
