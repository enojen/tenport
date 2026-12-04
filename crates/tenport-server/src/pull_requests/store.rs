use sqlx::{SqliteConnection, SqliteExecutor};

use super::model::{CiResult, PullRequest, PullRequestNumber, PullRequestState};
use crate::events::Stamp;
use crate::projects::{ProjectId, Repo};
use crate::runs::Branch;
use crate::tasks::{
    CommitSha, PrCiFinished, PrClosed, PrMergeableChanged, PrMerged, PrSynchronized, TaskId,
};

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

pub async fn update_pull_request_draft(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    number: PullRequestNumber,
    draft: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set draft = ? where project_id = ? and number = ?",
        draft,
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

pub async fn update_pull_request_head(
    conn: &mut SqliteConnection,
    synchronized: &PrSynchronized,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set head_sha = ?, ci = 'pending' where project_id = ? and number = ?",
        synchronized.head_sha,
        synchronized.project,
        synchronized.number,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_pull_request_mergeable(
    conn: &mut SqliteConnection,
    changed: &PrMergeableChanged,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "update pull_requests set mergeable = ?, mergeable_state = ?
         where project_id = ? and number = ?",
        changed.mergeable,
        changed.mergeable_state,
        changed.project,
        changed.number,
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
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _",
                  mergeable as "mergeable: _", mergeable_state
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
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _",
                  mergeable as "mergeable: _", mergeable_state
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
                  merge_commit_sha as "merge_commit_sha: _", head_in_base as "head_in_base: _",
                  mergeable as "mergeable: _", mergeable_state
           from pull_requests
           where state = 'open'
           order by project_id, number"#,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_pull_requests_of_repo_and_number(
    executor: impl SqliteExecutor<'_>,
    repo: &Repo,
    number: PullRequestNumber,
) -> Result<Vec<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select pull_requests.project_id as "project: _", pull_requests.task_id as "task: _",
                  pull_requests.number as "number: _", pull_requests.url,
                  pull_requests.draft as "draft: _", pull_requests.state as "state: PullRequestState",
                  pull_requests.head_sha as "head_sha: _", pull_requests.ci as "ci: CiResult",
                  pull_requests.merge_commit_sha as "merge_commit_sha: _",
                  pull_requests.head_in_base as "head_in_base: _",
                  pull_requests.mergeable as "mergeable: _", pull_requests.mergeable_state
           from pull_requests join projects on projects.id = pull_requests.project_id
           where projects.repo = ? collate nocase and pull_requests.number = ?
           order by pull_requests.project_id"#,
        repo,
        number,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_pull_requests_of_repo_at_sha(
    executor: impl SqliteExecutor<'_>,
    repo: &Repo,
    sha: &CommitSha,
) -> Result<Vec<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select pull_requests.project_id as "project: _", pull_requests.task_id as "task: _",
                  pull_requests.number as "number: _", pull_requests.url,
                  pull_requests.draft as "draft: _", pull_requests.state as "state: PullRequestState",
                  pull_requests.head_sha as "head_sha: _", pull_requests.ci as "ci: CiResult",
                  pull_requests.merge_commit_sha as "merge_commit_sha: _",
                  pull_requests.head_in_base as "head_in_base: _",
                  pull_requests.mergeable as "mergeable: _", pull_requests.mergeable_state
           from pull_requests join projects on projects.id = pull_requests.project_id
           where projects.repo = ? collate nocase and pull_requests.head_sha = ?
           order by pull_requests.project_id, pull_requests.number"#,
        repo,
        sha,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_open_pull_requests_of_repo_and_base(
    executor: impl SqliteExecutor<'_>,
    repo: &Repo,
    base: &Branch,
) -> Result<Vec<PullRequest>, sqlx::Error> {
    sqlx::query_as!(
        PullRequest,
        r#"select pull_requests.project_id as "project: _", pull_requests.task_id as "task: _",
                  pull_requests.number as "number: _", pull_requests.url,
                  pull_requests.draft as "draft: _", pull_requests.state as "state: PullRequestState",
                  pull_requests.head_sha as "head_sha: _", pull_requests.ci as "ci: CiResult",
                  pull_requests.merge_commit_sha as "merge_commit_sha: _",
                  pull_requests.head_in_base as "head_in_base: _",
                  pull_requests.mergeable as "mergeable: _", pull_requests.mergeable_state
           from pull_requests
           join projects on projects.id = pull_requests.project_id
           join tasks on tasks.project_id = pull_requests.project_id
                     and tasks.id = pull_requests.task_id
           where projects.repo = ? collate nocase and pull_requests.state = 'open'
                 and tasks.base = ?
           order by pull_requests.project_id, pull_requests.number"#,
        repo,
        base,
    )
    .fetch_all(executor)
    .await
}
