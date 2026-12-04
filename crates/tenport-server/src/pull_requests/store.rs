use sqlx::{SqliteConnection, SqliteExecutor};

use super::model::{CiResult, PullRequest, PullRequestNumber, PullRequestState};
use crate::events::Stamp;
use crate::projects::ProjectId;
use crate::tasks::{PrCiFinished, PrClosed, PrMerged, TaskId};

pub async fn insert_pull_request(
    conn: &mut SqliteConnection,
    opened: &PullRequest,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into pull_requests
             (project_id, number, task_id, url, draft, state, head_sha, ci, opened_at, opened_by)
         values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
         on conflict (project_id, number) do nothing",
        opened.project,
        opened.number,
        opened.task,
        opened.url,
        opened.draft,
        opened.state,
        opened.head_sha,
        opened.ci,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_pull_request_ready(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    number: PullRequestNumber,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set draft = 0 where project_id = ? and number = ?",
        project,
        number,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_pull_request_ci(
    conn: &mut SqliteConnection,
    finished: &PrCiFinished,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set head_sha = ?, ci = ? where project_id = ? and number = ?",
        finished.sha,
        finished.ci,
        finished.project,
        finished.number,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_pull_request_merged(
    conn: &mut SqliteConnection,
    merged: &PrMerged,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set state = 'merged', merge_commit_sha = ?, head_in_base = ?
         where project_id = ? and number = ?",
        merged.merge_commit_sha,
        merged.head_in_base,
        merged.project,
        merged.number,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_pull_request_closed(
    conn: &mut SqliteConnection,
    closed: &PrClosed,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set state = 'closed' where project_id = ? and number = ?",
        closed.project,
        closed.number,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn find_pull_request(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    number: PullRequestNumber,
) -> Result<Option<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select project_id as "project: _", task_id as "task: _", number as "number: _",
                  url, draft as "draft: _", state as "state: PullRequestState",
                  head_sha as "head_sha: _", ci as "ci: CiResult",
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _"
           from pull_requests where project_id = ? and number = ?"#,
        project,
        number,
    )
    .fetch_optional(executor)
    .await
}

pub async fn list_pull_requests_of_task(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    task: &TaskId,
    after: Option<PullRequestNumber>,
    limit: i64,
) -> Result<Vec<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select project_id as "project: _", task_id as "task: _", number as "number: _",
                  url, draft as "draft: _", state as "state: PullRequestState",
                  head_sha as "head_sha: _", ci as "ci: CiResult",
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _"
           from pull_requests
           where project_id = ? and task_id = ? and (? is null or number < ?)
           order by number desc
           limit ?"#,
        project,
        task,
        after,
        after,
        limit,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_open_pull_requests(
    executor: impl SqliteExecutor<'_>,
) -> Result<Vec<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select project_id as "project: _", task_id as "task: _", number as "number: _",
                  url, draft as "draft: _", state as "state: PullRequestState",
                  head_sha as "head_sha: _", ci as "ci: CiResult",
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _"
           from pull_requests
           where state = 'open'
           order by project_id, number"#,
    )
    .fetch_all(executor)
    .await
}
