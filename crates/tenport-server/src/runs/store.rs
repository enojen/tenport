use sqlx::{SqliteConnection, SqliteExecutor};
use time::OffsetDateTime;

use super::command::CommandName;
use super::model::{
    ClassName, Finish, FinishedPhase, Run, RunCaller, RunFinished, RunKind, RunName, RunStarted,
    RunTokenAdded,
};
use crate::accounts::TokenHash;
use crate::agents::AgentId;
use crate::events::Stamp;
use crate::projects::ProjectId;
use crate::tasks::TaskId;

struct RunRow {
    name: RunName,
    project: ProjectId,
    task: TaskId,
    kind: RunKind,
    command: Option<CommandName>,
    class: ClassName,
    agent: Option<AgentId>,
    created: OffsetDateTime,
    phase: Option<FinishedPhase>,
    reason: Option<String>,
    exit_code: Option<i32>,
    oom_kill: Option<i64>,
    output: Option<String>,
}

impl RunRow {
    fn into_run(self) -> Result<Run, sqlx::Error> {
        let finished = match self.phase {
            Some(phase) => Some(Finish {
                phase,
                reason: self.reason,
                exit_code: self.exit_code,
                oom_kill: self.oom_kill.and_then(|count| u64::try_from(count).ok()),
                output: parse_output(self.output.as_deref())?,
            }),
            None => None,
        };
        Ok(Run {
            name: self.name,
            project: self.project,
            task: self.task,
            kind: self.kind,
            command: self.command,
            class: self.class,
            agent: self.agent,
            created: self.created,
            finished,
        })
    }
}

fn parse_output(text: Option<&str>) -> Result<Option<serde_json::Value>, sqlx::Error> {
    text.map(serde_json::from_str)
        .transpose()
        .map_err(|error| sqlx::Error::Decode(Box::new(error)))
}

pub async fn insert_run(
    conn: &mut SqliteConnection,
    started: &RunStarted,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    let command = started.command.map(CommandName::as_str);
    sqlx::query!(
        "insert into runs (name, project_id, task_id, kind, command, class, agent_id, build_image, created_at, created_by)
         values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        started.run,
        started.project,
        started.task,
        started.kind,
        command,
        started.class,
        started.agent,
        started.build_image,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn insert_run_token(
    conn: &mut SqliteConnection,
    added: &RunTokenAdded,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "insert into run_tokens (hash, run, project_id, task_id, user_id, created_at, created_by)
         values (?, ?, ?, ?, ?, ?, ?)",
        added.hash,
        added.run,
        added.project,
        added.task,
        added.user,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn find_unfinished_run_caller_by_token_hash(
    executor: impl SqliteExecutor<'_>,
    hash: &TokenHash,
) -> Result<Option<RunCaller>, sqlx::Error> {
    sqlx::query_as!(
        RunCaller,
        r#"select run_tokens.run as "run: _", run_tokens.project_id as "project: _",
                  run_tokens.task_id as "task: _", run_tokens.user_id as "user: _"
           from run_tokens join runs on runs.name = run_tokens.run
           where run_tokens.hash = ? and runs.finished_at is null"#,
        hash,
    )
    .fetch_optional(executor)
    .await
}

pub async fn update_run_finish(
    conn: &mut SqliteConnection,
    finished: &RunFinished,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let finish = &finished.finish;
    let output = finish.output.as_ref().map(serde_json::Value::to_string);
    let oom_kill = finish.oom_kill.and_then(|count| i64::try_from(count).ok());
    let updated = sqlx::query!(
        "update runs set finished_at = ?, phase = ?, reason = ?, exit_code = ?, oom_kill = ?,
                         output = ?
         where name = ? and finished_at is null",
        stamp.at,
        finish.phase,
        finish.reason,
        finish.exit_code,
        oom_kill,
        output,
        finished.run,
    )
    .execute(conn)
    .await?;
    Ok(updated.rows_affected() == 1)
}

pub async fn find_run(
    executor: impl SqliteExecutor<'_>,
    name: &RunName,
) -> Result<Option<Run>, sqlx::Error> {
    let row = sqlx::query_as!(
        RunRow,
        r#"select name as "name: _", project_id as "project: _", task_id as "task: _",
                  kind as "kind: _", command as "command?: _", class as "class: _", agent_id as "agent: _",
                  created_at as "created: _",
                  phase as "phase: _", reason, exit_code as "exit_code: _", oom_kill, output
           from runs
           where name = ?"#,
        name,
    )
    .fetch_optional(executor)
    .await?;
    row.map(RunRow::into_run).transpose()
}

pub async fn list_runs_of_task(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    task: &TaskId,
    after: Option<&RunName>,
    limit: i64,
) -> Result<Vec<Run>, sqlx::Error> {
    let rows = sqlx::query_as!(
        RunRow,
        r#"select name as "name: _", project_id as "project: _", task_id as "task: _",
                  kind as "kind: _", command as "command?: _", class as "class: _", agent_id as "agent: _",
                  created_at as "created: _",
                  phase as "phase: _", reason, exit_code as "exit_code: _", oom_kill, output
           from runs
           where project_id = ? and task_id = ?
             and (? is null
                  or (created_at, name) > (select created_at, name from runs where name = ?))
           order by created_at, name
           limit ?"#,
        project,
        task,
        after,
        after,
        limit,
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter().map(RunRow::into_run).collect()
}

pub async fn list_unfinished_runs(
    executor: impl SqliteExecutor<'_>,
) -> Result<Vec<Run>, sqlx::Error> {
    let rows = sqlx::query_as!(
        RunRow,
        r#"select name as "name: _", project_id as "project: _", task_id as "task: _",
                  kind as "kind: _", command as "command?: _", class as "class: _", agent_id as "agent: _",
                  created_at as "created: _",
                  phase as "phase: _", reason, exit_code as "exit_code: _", oom_kill, output
           from runs
           where finished_at is null
           order by created_at, name"#,
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter().map(RunRow::into_run).collect()
}

pub async fn list_last_worker_agents_ended_since(
    executor: impl SqliteExecutor<'_>,
    since: OffsetDateTime,
    stopped: &str,
) -> Result<Vec<Run>, sqlx::Error> {
    let rows = sqlx::query_as!(
        RunRow,
        r#"select name as "name: _", project_id as "project: _", task_id as "task: _",
                  kind as "kind: _", command as "command?: _", class as "class: _", agent_id as "agent: _",
                  created_at as "created: _",
                  phase as "phase: _", reason, exit_code as "exit_code: _", oom_kill, output
           from runs
           where kind = 'worker-agent' and finished_at >= ? and reason is not ?
             and not exists (select 1 from runs as newer
                             where newer.project_id = runs.project_id
                               and newer.task_id = runs.task_id
                               and (newer.created_at, newer.name) > (runs.created_at, runs.name))
             and exists (select 1 from tasks
                         where tasks.project_id = runs.project_id and tasks.id = runs.task_id
                           and tasks.closed_at is null)
           order by finished_at, name"#,
        since,
        stopped,
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter().map(RunRow::into_run).collect()
}

pub async fn count_unfinished_check_runs(
    executor: impl SqliteExecutor<'_>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        "select count(*) from runs where kind = 'check-run' and finished_at is null"
    )
    .fetch_one(executor)
    .await
}

pub async fn count_unfinished_runs_that_build_an_image(
    executor: impl SqliteExecutor<'_>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!("select count(*) from runs where build_image = 1 and finished_at is null")
        .fetch_one(executor)
        .await
}

pub async fn find_last_check_run_finish(
    executor: impl SqliteExecutor<'_>,
) -> Result<Option<OffsetDateTime>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select max(finished_at) as "finished_at: OffsetDateTime" from runs where kind = 'check-run'"#
    )
    .fetch_one(executor)
    .await
}

#[cfg(test)]
pub async fn count_runs(executor: impl SqliteExecutor<'_>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!("select count(*) from runs")
        .fetch_one(executor)
        .await
}
