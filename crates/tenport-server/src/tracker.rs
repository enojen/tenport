mod clickup;
mod github_issues;
mod model;
mod status_changes;
mod store;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use tokio::sync::{Mutex, MutexGuard, Notify};

use crate::accounts::UserId;
use crate::cluster::{Cluster, ClusterError};
use crate::db::Db;
use crate::events::{ApplyError, EventsError, Stamp};
use crate::github::{GithubApp, GithubError, is_temporary_status};
use crate::https_client::{HttpsError, https_client};
use crate::projects::{
    self, Project, ProjectId, ProjectSecret, ProjectsError, Repo, project_secret,
};
use crate::retries::{Retries, StatusRetry};
use crate::tasks::TaskId;

use clickup::{ClickUp, ClickUpPlace};
use github_issues::GithubIssues;

pub use clickup::CLICKUP_API;
pub use model::{
    CreatedTrackerTask, Label, LabelError, ListId, ListIdError, NewTrackerTask, TrackerComment,
    TrackerKind, TrackerSettings, TrackerSettingsError, TrackerStatusChange, TrackerStatusChanged,
    TrackerStatuses, TrackerTask, TrackerTaskStatus, TrackerUrl, TrackerUrlError,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum TrackerError {
    #[error("the project {project} has no tracker: PUT /projects/{project}/tracker first")]
    NoTracker { project: ProjectId },
    #[error(
        "the project {project} has no tracker_api_key: PUT /projects/{project}/secrets/tracker_api_key first"
    )]
    NoKey { project: ProjectId },
    #[error("a GitHub issue is a number, not {task}")]
    NotIssueNumber { task: TaskId },
    #[error("the project names no tracker status for {status:?}")]
    StatusNotNamed { status: TrackerTaskStatus },
    #[error("the list has no status {status}; its statuses are: {}", .statuses.join(", "))]
    StatusNotInList {
        status: String,
        statuses: Vec<String>,
    },
    #[error(
        "the ClickUp tracker of the project {project} has neither list nor parent: set list with PUT /projects/{project}/tracker"
    )]
    NoListOrParent { project: ProjectId },
    #[error("ClickUp has no list {list}")]
    NoList { list: String },
    #[error("ClickUp has no parent task {parent}")]
    NoParent { parent: TaskId },
    #[error("the tracker has no task {task}")]
    NoTask { task: TaskId },
    #[error("the tracker did not answer {url}: {source}")]
    Request { url: String, source: reqwest::Error },
    #[error("the tracker answered {url} with {status}")]
    Answer { url: String, status: StatusCode },
    #[error("the tracker gave a date that is not milliseconds since 1970: {date}")]
    Date { date: String },
    #[error(transparent)]
    Client(#[from] HttpsError),
    #[error(transparent)]
    Github(#[from] GithubError),
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error("cannot read the tracker of the project: {0}")]
    Database(#[from] sqlx::Error),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot make the URL of a label: {0}")]
    LabelUrl(#[from] url::ParseError),
}

impl TrackerError {
    fn is_temporary(&self) -> bool {
        match self {
            Self::Request { .. } | Self::Cluster(_) | Self::Projects(_) | Self::Database(_) => true,
            Self::Answer { status, .. } => is_temporary_status(*status),
            Self::Github(error) => error.is_temporary(),
            _ => false,
        }
    }
}

pub struct Trackers {
    cluster: Arc<dyn Cluster>,
    github: Arc<GithubApp>,
    clickup_api: String,
    client: Client,
    status_changes_waiting: Notify,
    status_retries: Retries,
    issue_of_report_opening: Mutex<()>,
}

impl Trackers {
    pub fn new(
        cluster: Arc<dyn Cluster>,
        github: Arc<GithubApp>,
        clickup_api: &str,
        status_retry: StatusRetry,
    ) -> Result<Self, TrackerError> {
        Ok(Self {
            cluster,
            github,
            clickup_api: clickup_api.trim_end_matches('/').to_owned(),
            client: https_client(REQUEST_TIMEOUT)?,
            status_changes_waiting: Notify::new(),
            status_retries: Retries::new(status_retry),
            issue_of_report_opening: Mutex::new(()),
        })
    }

    pub async fn lock_issue_of_report_opening(&self) -> MutexGuard<'_, ()> {
        self.issue_of_report_opening.lock().await
    }

    pub async fn read_task(
        &self,
        db: &Db,
        user: &UserId,
        project: &ProjectId,
        task: &TaskId,
    ) -> Result<TrackerTask, TrackerError> {
        let project = projects::require_member(db, user, project).await?;
        let settings = projects::find_tracker_of_project(db, &project.id)
            .await?
            .ok_or_else(|| TrackerError::NoTracker {
                project: project.id.clone(),
            })?;
        let found = match settings.kind {
            TrackerKind::ClickUp => self.clickup(&project).await?.read_task(task).await?,
            TrackerKind::Github => {
                self.github_issues(&project.repo)
                    .await?
                    .read_task(task)
                    .await?
            }
        };
        found.ok_or_else(|| TrackerError::NoTask { task: task.clone() })
    }

    pub async fn create_task(
        &self,
        db: &Db,
        user: &UserId,
        project: &ProjectId,
        task: &NewTrackerTask,
    ) -> Result<CreatedTrackerTask, TrackerError> {
        let project = projects::require_member(db, user, project).await?;
        let settings = projects::find_tracker_of_project(db, &project.id)
            .await?
            .ok_or_else(|| TrackerError::NoTracker {
                project: project.id.clone(),
            })?;
        match settings.kind {
            TrackerKind::ClickUp => {
                let place = clickup_place(&project, &settings)?;
                self.clickup(&project).await?.create_task(place, task).await
            }
            TrackerKind::Github => self.create_issue(&project.repo, task).await,
        }
    }

    pub async fn create_issue(
        &self,
        repo: &Repo,
        task: &NewTrackerTask,
    ) -> Result<CreatedTrackerTask, TrackerError> {
        self.github_issues(repo).await?.create_task(task).await
    }

    async fn clickup(&self, project: &Project) -> Result<ClickUp<'_>, TrackerError> {
        let key = self
            .cluster
            .read_secret_key(
                &project_secret(&project.id),
                ProjectSecret::TrackerApiKey.name(),
            )
            .await?
            .ok_or_else(|| TrackerError::NoKey {
                project: project.id.clone(),
            })?;
        Ok(ClickUp::new(&self.client, &self.clickup_api, key))
    }

    async fn github_issues(&self, repo: &Repo) -> Result<GithubIssues<'_>, TrackerError> {
        let token = self
            .github
            .repo_token(repo, OffsetDateTime::now_utc())
            .await?;
        Ok(GithubIssues::new(
            &self.client,
            self.github.api(),
            repo.clone(),
            token.token,
        ))
    }
}

pub(crate) async fn queue_status_change(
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

pub(crate) async fn apply_status_changed(
    conn: &mut SqliteConnection,
    changed: &TrackerStatusChanged,
) -> Result<(), ApplyError> {
    Ok(store::delete_tracker_status_change(conn, changed).await?)
}

fn clickup_place<'a>(
    project: &Project,
    settings: &'a TrackerSettings,
) -> Result<ClickUpPlace<'a>, TrackerError> {
    match (&settings.parent, &settings.list) {
        (Some(parent), _) => Ok(ClickUpPlace::Parent(parent)),
        (None, Some(list)) => Ok(ClickUpPlace::List(list)),
        (None, None) => Err(TrackerError::NoListOrParent {
            project: project.id.clone(),
        }),
    }
}

async fn read_json<T: DeserializeOwned>(
    request: RequestBuilder,
    url: &str,
) -> Result<Option<T>, TrackerError> {
    let response = send_request(request, url).await?;
    read_answer(response, url).await
}

async fn send_request(request: RequestBuilder, url: &str) -> Result<Response, TrackerError> {
    request
        .send()
        .await
        .map_err(|source| TrackerError::Request {
            url: url.to_owned(),
            source,
        })
}

async fn read_answer<T: DeserializeOwned>(
    response: Response,
    url: &str,
) -> Result<Option<T>, TrackerError> {
    let failed = |source| TrackerError::Request {
        url: url.to_owned(),
        source,
    };
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        status if status.is_success() => Ok(Some(response.json().await.map_err(failed)?)),
        status => Err(TrackerError::Answer {
            url: url.to_owned(),
            status,
        }),
    }
}
