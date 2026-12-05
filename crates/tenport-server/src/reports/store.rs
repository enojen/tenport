use sqlx::{SqliteConnection, SqliteExecutor};
use time::OffsetDateTime;

use super::model::{
    IssueOpened, Report, ReportDismissed, ReportFiled, ReportId, ReportRepository, ReportState,
    ReportText,
};
use crate::accounts::UserId;
use crate::events::Stamp;
use crate::name::Name;
use crate::projects::ProjectId;
use crate::tasks::{CommitSha, TaskId};
use crate::tracker::Label;

struct ReportRow {
    id: ReportId,
    state: ReportState,
    title: Name,
    why: ReportText,
    what: ReportText,
    done: ReportText,
    evidence: ReportText,
    labels: String,
    repository: ReportRepository,
    project: Option<ProjectId>,
    task: Option<TaskId>,
    tenbox_commit: Option<CommitSha>,
    from_agent: bool,
    issue_number: Option<i64>,
    issue_url: Option<String>,
    reason: Option<ReportText>,
    filed_at: OffsetDateTime,
}

impl ReportRow {
    fn into_report(self) -> Result<Report, sqlx::Error> {
        Ok(Report {
            filed: ReportFiled {
                id: self.id,
                title: self.title,
                why: self.why,
                what: self.what,
                done: self.done,
                evidence: self.evidence,
                labels: parse_labels(&self.labels)?,
                repository: self.repository,
                project: self.project,
                task: self.task,
                tenbox_commit: self.tenbox_commit,
                from_agent: self.from_agent,
            },
            state: self.state,
            issue_number: self.issue_number,
            issue_url: self.issue_url,
            reason: self.reason,
            filed_at: self.filed_at,
        })
    }
}

fn parse_labels(text: &str) -> Result<Vec<Label>, sqlx::Error> {
    serde_json::from_str(text).map_err(|error| sqlx::Error::Decode(Box::new(error)))
}

fn labels_text(labels: &[Label]) -> Result<String, sqlx::Error> {
    serde_json::to_string(labels).map_err(|error| sqlx::Error::Encode(Box::new(error)))
}

pub async fn insert_report(
    conn: &mut SqliteConnection,
    filed: &ReportFiled,
    stamp: &Stamp<'_>,
) -> Result<(), sqlx::Error> {
    let labels = labels_text(&filed.labels)?;
    let state = ReportState::New;
    sqlx::query!(
        "insert into reports (id, state, title, why, what, done, evidence, labels, repository,
                              project_id, task_id, tenbox_commit, from_agent, filed_at, filed_by)
         values (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
        filed.id,
        state,
        filed.title,
        filed.why,
        filed.what,
        filed.done,
        filed.evidence,
        labels,
        filed.repository,
        filed.project,
        filed.task,
        filed.tenbox_commit,
        filed.from_agent,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(())
}

pub async fn update_report_issue_opened(
    conn: &mut SqliteConnection,
    opened: &IssueOpened,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let state = ReportState::IssueOpened;
    let new = ReportState::New;
    let done = sqlx::query!(
        "update reports set state = ?, issue_number = ?, issue_url = ?, closed_at = ?, closed_by = ?
         where id = ? and state = ?",
        state,
        opened.number,
        opened.url,
        stamp.at,
        stamp.actor,
        opened.report,
        new,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn update_report_dismissed(
    conn: &mut SqliteConnection,
    dismissed: &ReportDismissed,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let state = ReportState::Dismissed;
    let new = ReportState::New;
    let done = sqlx::query!(
        "update reports set state = ?, reason = ?, closed_at = ?, closed_by = ?
         where id = ? and state = ?",
        state,
        dismissed.reason,
        stamp.at,
        stamp.actor,
        dismissed.report,
        new,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_report_of_user(
    executor: impl SqliteExecutor<'_>,
    report: &ReportId,
    user: &UserId,
) -> Result<Option<Report>, sqlx::Error> {
    let row = sqlx::query_as!(
        ReportRow,
        r#"select id as "id: _", state as "state: _", title as "title: _", why as "why: _",
                  what as "what: _", done as "done: _", evidence as "evidence: _", labels,
                  repository as "repository: _", project_id as "project: _", task_id as "task: _",
                  tenbox_commit as "tenbox_commit: _", from_agent as "from_agent: bool",
                  issue_number, issue_url, reason as "reason: _",
                  filed_at as "filed_at: OffsetDateTime"
           from reports
           where id = ?
             and (project_id is null
                  or exists (select 1 from projects
                             join memberships on memberships.organization_id = projects.organization_id
                             where projects.id = reports.project_id and memberships.user_id = ?))"#,
        report,
        user,
    )
    .fetch_optional(executor)
    .await?;
    row.map(ReportRow::into_report).transpose()
}

pub async fn list_reports_of_user(
    executor: impl SqliteExecutor<'_>,
    user: &UserId,
    state: Option<ReportState>,
    after: Option<&ReportId>,
    limit: i64,
) -> Result<Vec<Report>, sqlx::Error> {
    let rows = sqlx::query_as!(
        ReportRow,
        r#"select id as "id: _", state as "state: _", title as "title: _", why as "why: _",
                  what as "what: _", done as "done: _", evidence as "evidence: _", labels,
                  repository as "repository: _", project_id as "project: _", task_id as "task: _",
                  tenbox_commit as "tenbox_commit: _", from_agent as "from_agent: bool",
                  issue_number, issue_url, reason as "reason: _",
                  filed_at as "filed_at: OffsetDateTime"
           from reports
           where (? is null or state = ?)
             and (project_id is null
                  or exists (select 1 from projects
                             join memberships on memberships.organization_id = projects.organization_id
                             where projects.id = reports.project_id and memberships.user_id = ?))
             and (? is null
                  or (filed_at, id) > (select filed_at, id from reports where id = ?))
           order by filed_at, id
           limit ?"#,
        state,
        state,
        user,
        after,
        after,
        limit,
    )
    .fetch_all(executor)
    .await?;
    rows.into_iter().map(ReportRow::into_report).collect()
}
