use sqlx::{SqliteConnection, SqliteExecutor};
use time::OffsetDateTime;

use super::model::{
    StartedTask, TaskClosed, TaskCreated, TaskDeleted, TaskId, TaskStarted, TrackerStatusChange,
    TrackerStatusChanged, TrackerTaskStatus,
};
use crate::events::{EventId, Stamp};
use crate::projects::ProjectId;

pub async fn insert_created_task(
    conn: &mut SqliteConnection,
    created: &TaskCreated,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into tasks (project_id, id, title, url, created_at, created_by)
         values (?, ?, ?, ?, ?, ?)
         on conflict (project_id, id) do nothing",
        created.project,
        created.task,
        created.title,
        created.url,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn insert_task(
    conn: &mut SqliteConnection,
    started: &TaskStarted,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into tasks (project_id, id, title, url, branch, base, runs_on, created_at, created_by, started_at)
         values (?, ?, ?, ?, ?, ?, coalesce(?, 'local'), ?, ?, ?)
         on conflict (project_id, id) do update set closed_at = null, closed_by = null,
             title = coalesce(excluded.title, tasks.title),
             url = coalesce(excluded.url, tasks.url),
             branch = coalesce(excluded.branch, tasks.branch),
             base = coalesce(excluded.base, tasks.base),
             runs_on = excluded.runs_on,
             started_at = coalesce(tasks.started_at, excluded.started_at)
         where tasks.closed_at is not null or tasks.started_at is null",
        started.project,
        started.task,
        started.title,
        started.url,
        started.branch,
        started.base,
        started.runs_on,
        stamp.at,
        stamp.actor,
        stamp.at,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_task(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<StartedTask>, sqlx::Error> {
    sqlx::query_as!(
        StartedTask,
        r#"select title as "title: _", branch as "branch: _", base as "base: _",
                  runs_on as "runs_on: _", closed_at is null and started_at is not null as "in_progress!: bool"
           from tasks where project_id = ? and id = ?"#,
        project,
        task,
    )
    .fetch_optional(executor)
    .await
}

pub async fn update_task_closed(
    conn: &mut SqliteConnection,
    closed: &TaskClosed,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "update tasks set closed_at = ?, closed_by = ?
         where project_id = ? and id = ? and closed_at is null",
        stamp.at,
        stamp.actor,
        closed.project,
        closed.task,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn insert_or_close_task(
    conn: &mut SqliteConnection,
    closed: &TaskClosed,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into tasks (project_id, id, created_at, created_by, started_at, closed_at, closed_by)
         values (?, ?, ?, ?, ?, ?, ?)
         on conflict (project_id, id) do update set closed_at = excluded.closed_at,
             closed_by = excluded.closed_by
         where tasks.closed_at is null",
        closed.project,
        closed.task,
        stamp.at,
        stamp.actor,
        stamp.at,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn delete_task(
    conn: &mut SqliteConnection,
    deleted: &TaskDeleted,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "delete from tasks where project_id = ? and id = ?",
        deleted.project,
        deleted.task,
    )
    .execute(conn)
    .await?;
    Ok(())
}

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

#[cfg(test)]
pub async fn count_open_tasks(executor: impl sqlx::SqliteExecutor<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!("select count(*) from tasks where closed_at is null")
        .fetch_one(executor)
        .await
}
