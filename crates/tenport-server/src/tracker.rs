mod clickup;
mod github_issues;
mod model;
mod status_changes;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Client, RequestBuilder, StatusCode};
use serde::de::DeserializeOwned;
use time::OffsetDateTime;
use tokio::sync::Notify;

use crate::accounts::UserId;
use crate::cluster::{Cluster, ClusterError};
use crate::db::Db;
use crate::events::EventId;
use crate::github::{GithubApp, GithubError};
use crate::https_client::{HttpsError, https_client};
use crate::projects::{self, Project, ProjectId, ProjectSecret, ProjectsError, project_secret};
use crate::tasks::{TaskId, TasksError, TrackerTaskStatus};

use clickup::ClickUp;
use github_issues::GithubIssues;
use status_changes::Retry;

pub use clickup::CLICKUP_API;
pub use model::{
    ListId, ListIdError, TrackerComment, TrackerKind, TrackerSettings, TrackerSettingsError,
    TrackerStatuses, TrackerTask, TrackerUrl, TrackerUrlError,
};
pub use status_changes::StatusRetry;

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
    Tasks(#[from] TasksError),
}

impl TrackerError {
    fn is_temporary(&self) -> bool {
        match self {
            Self::Request { .. } | Self::Cluster(_) | Self::Projects(_) | Self::Database(_) => true,
            Self::Answer { status, .. } => is_temporary_status(*status),
            Self::Github(error) => is_temporary_github_error(error),
            _ => false,
        }
    }
}

fn is_temporary_github_error(error: &GithubError) -> bool {
    match error {
        GithubError::Request { .. } => true,
        GithubError::Answer { status, .. } => is_temporary_status(*status),
        _ => false,
    }
}

fn is_temporary_status(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

pub struct Trackers {
    cluster: Arc<dyn Cluster>,
    github: Arc<GithubApp>,
    clickup_api: String,
    client: Client,
    status_retry: StatusRetry,
    status_changes_waiting: Notify,
    status_retries: Mutex<HashMap<EventId, Retry>>,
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
            status_retry,
            status_changes_waiting: Notify::new(),
            status_retries: Mutex::default(),
        })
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
            TrackerKind::Github => self.github_issues(&project).await?.read_task(task).await?,
        };
        found.ok_or_else(|| TrackerError::NoTask { task: task.clone() })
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

    async fn github_issues(&self, project: &Project) -> Result<GithubIssues<'_>, TrackerError> {
        let token = self
            .github
            .repo_token(&project.repo, OffsetDateTime::now_utc())
            .await?;
        Ok(GithubIssues::new(
            &self.client,
            self.github.api(),
            project.repo.clone(),
            token.token,
        ))
    }
}

async fn read_json<T: DeserializeOwned>(
    request: RequestBuilder,
    url: &str,
) -> Result<Option<T>, TrackerError> {
    let failed = |source| TrackerError::Request {
        url: url.to_owned(),
        source,
    };
    let response = request.send().await.map_err(failed)?;
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        status if status.is_success() => Ok(Some(response.json().await.map_err(failed)?)),
        status => Err(TrackerError::Answer {
            url: url.to_owned(),
            status,
        }),
    }
}
