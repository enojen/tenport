mod model;
mod store;

#[cfg(test)]
mod tests;

use sqlx::SqliteConnection;

use crate::accounts::{self, AccountsError, Role, UserId};
use crate::db::Db;
use crate::events::{self, Actor, ApplyError, Event, EventsError, Stamp};
use crate::name::Name;
use crate::projects::{self, ProjectId, ProjectsError};
use crate::tasks::{CommitSha, TaskId};
use crate::tracker::{Label, NewTrackerTask, TrackerError, Trackers};

pub use model::{
    IssueOpened, Report, ReportDismissed, ReportFiled, ReportId, ReportRepository, ReportState,
    ReportText, ReportTextError, ReportsEvent,
};

#[derive(Debug, thiserror::Error)]
pub enum ReportsError {
    #[error("there is no report {report} that the user may see")]
    NotFound { report: ReportId },
    #[error("only an admin of an organization opens or dismisses a report")]
    NotAdmin,
    #[error("the report {report} is not new: it has an issue or is dismissed already")]
    NotNew { report: ReportId },
    #[error("GitHub gave an issue number that is not a number: {id}")]
    IssueNumber { id: String },
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(transparent)]
    Tracker(#[from] TrackerError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read the reports: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct NewReport {
    pub title: Name,
    pub why: ReportText,
    pub what: ReportText,
    pub done: ReportText,
    pub evidence: ReportText,
    pub labels: Vec<Label>,
    pub repository: ReportRepository,
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    pub tenbox_sha: Option<CommitSha>,
    pub from_agent: bool,
}

pub async fn file(db: &Db, user: &UserId, new: NewReport) -> Result<Report, ReportsError> {
    if let Some(project) = &new.project {
        projects::require_member(db, user, project).await?;
    }
    let filed = filed_report(new);
    let report = filed.id.clone();
    let event = Event::Reports(ReportsEvent::ReportFiled(filed));
    events::append(db, Actor::User(user.clone()), event).await?;
    find(db, user, &report).await
}

pub async fn find(db: &Db, user: &UserId, report: &ReportId) -> Result<Report, ReportsError> {
    store::find_report_of_user(db, report, user)
        .await?
        .ok_or_else(|| ReportsError::NotFound {
            report: report.clone(),
        })
}

pub async fn list(
    db: &Db,
    user: &UserId,
    state: Option<ReportState>,
    after: Option<&ReportId>,
    limit: i64,
) -> Result<Vec<Report>, ReportsError> {
    Ok(store::list_reports_of_user(db, user, state, after, limit).await?)
}

pub async fn open_issue(
    db: &Db,
    trackers: &Trackers,
    user: &UserId,
    report: &ReportId,
) -> Result<Report, ReportsError> {
    let _opening = trackers.lock_issue_of_report_opening().await;
    let found = find_new_for_admin(db, user, report).await?;
    let filed = &found.filed;
    let issue = NewTrackerTask::new(
        filed.title.clone(),
        filed.issue_body(),
        filed.issue_labels(),
        filed.from_agent,
    );
    let created = trackers
        .create_issue(&filed.repository.repo(), &issue)
        .await?;
    let opened = IssueOpened {
        report: report.clone(),
        number: issue_number(&created.id)?,
        url: created.url,
    };
    append_closing(db, user, ReportsEvent::IssueOpened(opened), report).await?;
    find(db, user, report).await
}

pub async fn dismiss(
    db: &Db,
    user: &UserId,
    report: &ReportId,
    reason: ReportText,
) -> Result<Report, ReportsError> {
    find_new_for_admin(db, user, report).await?;
    let dismissed = ReportDismissed {
        report: report.clone(),
        reason,
    };
    append_closing(db, user, ReportsEvent::ReportDismissed(dismissed), report).await?;
    find(db, user, report).await
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &ReportsEvent,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    match event {
        ReportsEvent::ReportFiled(filed) => store::insert_report(conn, filed, stamp).await?,
        ReportsEvent::IssueOpened(opened) => {
            refuse_unless_new(store::update_report_issue_opened(conn, opened, stamp).await?)?
        }
        ReportsEvent::ReportDismissed(dismissed) => {
            refuse_unless_new(store::update_report_dismissed(conn, dismissed, stamp).await?)?
        }
    }
    Ok(())
}

fn filed_report(new: NewReport) -> ReportFiled {
    ReportFiled {
        id: ReportId::random(),
        title: new.title,
        why: new.why,
        what: new.what,
        done: new.done,
        evidence: new.evidence,
        labels: new.labels,
        repository: new.repository,
        project: new.project,
        task: new.task,
        tenbox_sha: new.tenbox_sha,
        from_agent: new.from_agent,
    }
}

async fn find_new_for_admin(
    db: &Db,
    user: &UserId,
    report: &ReportId,
) -> Result<Report, ReportsError> {
    require_admin_of_an_organization(db, user).await?;
    let found = find(db, user, report).await?;
    if found.state == ReportState::New {
        Ok(found)
    } else {
        Err(ReportsError::NotNew {
            report: report.clone(),
        })
    }
}

async fn require_admin_of_an_organization(db: &Db, user: &UserId) -> Result<(), ReportsError> {
    let memberships = accounts::memberships(db, user).await?;
    if memberships.iter().any(|member| member.role == Role::Admin) {
        Ok(())
    } else {
        Err(ReportsError::NotAdmin)
    }
}

async fn append_closing(
    db: &Db,
    user: &UserId,
    event: ReportsEvent,
    report: &ReportId,
) -> Result<(), ReportsError> {
    match events::append(db, Actor::User(user.clone()), Event::Reports(event)).await {
        Err(EventsError::Refused { .. }) => Err(ReportsError::NotNew {
            report: report.clone(),
        }),
        other => other.map(|_| ()).map_err(ReportsError::from),
    }
}

fn issue_number(id: &str) -> Result<i64, ReportsError> {
    id.parse()
        .map_err(|_| ReportsError::IssueNumber { id: id.to_owned() })
}

fn refuse_unless_new(changed: bool) -> Result<(), ApplyError> {
    if changed {
        Ok(())
    } else {
        Err(ApplyError::Refused("the report is not new".to_owned()))
    }
}
