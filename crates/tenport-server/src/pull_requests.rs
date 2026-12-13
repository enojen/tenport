mod changes;
mod ci;
mod commit_statuses;
mod description;
mod expected_ci;
mod github_pulls;
mod model;
mod refresh;
mod store;

#[cfg(test)]
mod tests;

use std::sync::Arc;
use std::time::Duration;

use reqwest::{Client, StatusCode};
use serde_json::Map;
use sqlx::SqliteConnection;
use time::OffsetDateTime;
use tokio::sync::{Mutex, Notify};

use crate::accounts::UserId;
use crate::db::Db;
use crate::events::{self, Actor, ApplyError, Event, EventsError, Stamp};
use crate::github::{GithubApp, GithubError, is_temporary_status};
use crate::https_client::{HttpsError, https_client};
use crate::name::Name;
use crate::projects::{self, Project, ProjectId, ProjectsError, Repo};
use crate::retries::{Retries, StatusRetry};
use crate::runs::Branch;
use crate::tasks::{
    self, CheckFinished, CommitSha, CommitStatusWritten, LastChecks, PrCiFinished, PrClosed,
    PrConvertedToDraft, PrMergeableChanged, PrMerged, PrOpened, PrReadyForReview, PrSynchronized,
    StartedTask, TaskId, TasksError, TasksEvent,
};
use crate::tracker::Trackers;

use description::pull_request_description;
use github_pulls::{GithubPull, GithubPulls, NewPull};
use model::NewCommitStatus;

pub use ci::is_tenbox_context;
pub use model::{
    CiResult, OpenedOrUpdated, PullRequest, PullRequestNumber, PullRequestState, WantedPullRequest,
    pull_request_body,
};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, thiserror::Error)]
pub enum PullRequestsError {
    #[error("the task {task} has no branch and base: send task.started with branch and base first")]
    NoBranch { task: TaskId },
    #[error("the branch {branch} is not on GitHub: push it first")]
    BranchNotPushed { branch: Branch },
    #[error(
        "the task {task} has no check.finished of the fast tier: run the checks at the branch head {head}"
    )]
    NoFastCheck { task: TaskId, head: String },
    #[error(
        "the checks are stale: the last check.finished of the fast tier is at {checked}, but the branch head on GitHub is {head}"
    )]
    StaleChecks { checked: String, head: String },
    #[error("the project {project} has no pull request {number}")]
    NotFound {
        project: ProjectId,
        number: PullRequestNumber,
    },
    #[error("the project {project} is gone")]
    NoProject { project: ProjectId },
    #[error("GitHub has no pull request {number}")]
    NotOnGithub { number: PullRequestNumber },
    #[error("GitHub gave no merge commit for the merged pull request {number}")]
    NoMergeCommit { number: PullRequestNumber },
    #[error("GitHub gave {sha}, which is not a commit sha")]
    NotASha { sha: String },
    #[error("GitHub gave the file {path} as something other than base64 text")]
    NotText { path: String },
    #[error("GitHub answered {url} with JSON that Tenport cannot read: {source}")]
    Unreadable {
        url: String,
        source: serde_json::Error,
    },
    #[error("GitHub did not answer {url}: {source}")]
    Request { url: String, source: reqwest::Error },
    #[error("GitHub answered {url} with {status}")]
    Answer { url: String, status: StatusCode },
    #[error("GitHub cannot mark the pull request ready: {messages}")]
    Graphql { messages: String },
    #[error(transparent)]
    Github(#[from] GithubError),
    #[error(transparent)]
    Client(#[from] HttpsError),
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Tasks(#[from] TasksError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read the pull requests: {0}")]
    Database(#[from] sqlx::Error),
}

impl PullRequestsError {
    fn is_temporary(&self) -> bool {
        match self {
            Self::Request { .. } | Self::Projects(_) | Self::Database(_) => true,
            Self::Answer { status, .. } => is_temporary_status(*status),
            Self::Github(error) => error.is_temporary(),
            _ => false,
        }
    }

    fn asked_wait(&self) -> Duration {
        match self {
            Self::Github(GithubError::RateLimited { retry_after, .. }) => {
                Duration::from_secs(*retry_after)
            }
            _ => Duration::ZERO,
        }
    }
}

pub struct PullRequests {
    github: Arc<GithubApp>,
    trackers: Arc<Trackers>,
    client: Client,
    recording: Mutex<()>,
    commit_statuses_waiting: Notify,
    commit_status_retries: Retries,
}

struct TaskBranch {
    title: Option<Name>,
    branch: Branch,
    base: Branch,
}

impl PullRequests {
    pub fn new(
        github: Arc<GithubApp>,
        trackers: Arc<Trackers>,
        status_retry: StatusRetry,
    ) -> Result<Self, PullRequestsError> {
        Ok(Self {
            github,
            trackers,
            client: https_client(REQUEST_TIMEOUT)?,
            recording: Mutex::default(),
            commit_statuses_waiting: Notify::new(),
            commit_status_retries: Retries::new(status_retry),
        })
    }

    pub async fn open_or_update(
        &self,
        db: &Db,
        user: &UserId,
        wanted: &WantedPullRequest,
    ) -> Result<OpenedOrUpdated, PullRequestsError> {
        let project = projects::require_member(db, user, &wanted.project).await?;
        let task = task_branch(db, &project.id, &wanted.task).await?;
        let pulls = self.github_pulls(&project).await?;
        let existing = pulls.find_open(&task.branch).await?;
        let head = branch_head(&pulls, &task.branch).await?;
        let checks = tasks::find_last_checks(db, &project.id, &wanted.task).await?;
        require_fresh_checks(&wanted.task, &checks, &head)?;
        let title = self.title(db, user, wanted, task.title).await;
        let state = tasks::fold_task(db, user, &project.id, &wanted.task).await?;
        let body = pull_request_body(&pull_request_description(&state), &checks);
        match existing {
            Some(found) => {
                let updated = update(db, user, wanted, &pulls, found, &title, &body).await?;
                let stored = self
                    .settle_ci_of_push(db, &pulls, updated, &task.base, &head)
                    .await;
                Ok(OpenedOrUpdated::Updated(stored))
            }
            None => {
                let new = NewPull {
                    title: &title,
                    body: &body,
                    branch: &task.branch,
                    base: &task.base,
                    draft: !wanted.ready,
                };
                let opened = open(db, user, wanted, &pulls, &new, &checks).await?;
                let stored = self
                    .settle_ci_of_push(db, &pulls, opened, &task.base, &head)
                    .await;
                Ok(OpenedOrUpdated::Opened(stored))
            }
        }
    }

    pub async fn find_with_live_mergeable(
        &self,
        db: &Db,
        user: &UserId,
        project: &ProjectId,
        number: PullRequestNumber,
    ) -> Result<PullRequest, PullRequestsError> {
        let stored = find(db, user, project, number).await?;
        match self.refresh_mergeable(db, &stored).await {
            Ok(fresh) => Ok(fresh),
            Err(error) => {
                tracing::warn!(%project, %number, %error, "the pull request is read without a live mergeable");
                Ok(stored)
            }
        }
    }

    async fn settle_ci_of_push(
        &self,
        db: &Db,
        pulls: &GithubPulls<'_>,
        written: PullRequest,
        base: &Branch,
        head: &str,
    ) -> PullRequest {
        match self
            .try_settle_ci_of_push(db, pulls, &written, base, head)
            .await
        {
            Ok(settled) => settled,
            Err(error) => {
                tracing::warn!(project = %written.project, number = %written.number, %error, "the CI of the pull request is not settled");
                written
            }
        }
    }

    async fn try_settle_ci_of_push(
        &self,
        db: &Db,
        pulls: &GithubPulls<'_>,
        written: &PullRequest,
        base: &Branch,
        head: &str,
    ) -> Result<PullRequest, PullRequestsError> {
        let stored = store::find_pull_request(db, &written.project, written.number)
            .await?
            .ok_or_else(|| PullRequestsError::NotFound {
                project: written.project.clone(),
                number: written.number,
            })?;
        let sha = changes::commit_sha(head)?;
        self.settle_ci(db, pulls, &stored, base.as_str(), &sha)
            .await
    }

    async fn title(
        &self,
        db: &Db,
        user: &UserId,
        wanted: &WantedPullRequest,
        stored: Option<Name>,
    ) -> String {
        if let Some(title) = stored {
            return title.to_string();
        }
        match self
            .trackers
            .read_task(db, user, &wanted.project, &wanted.task)
            .await
        {
            Ok(task) => task.title,
            Err(error) => {
                tracing::info!(task = %wanted.task, %error, "the pull request takes the task id as its title");
                wanted.task.to_string()
            }
        }
    }

    async fn pulls_of_project(
        &self,
        db: &Db,
        project: &ProjectId,
    ) -> Result<GithubPulls<'_>, PullRequestsError> {
        let found =
            projects::find(db, project)
                .await?
                .ok_or_else(|| PullRequestsError::NoProject {
                    project: project.clone(),
                })?;
        self.github_pulls(&found).await
    }

    pub async fn read_text_file(
        &self,
        project: &Project,
        path: &str,
        sha: &CommitSha,
    ) -> Result<Option<String>, PullRequestsError> {
        let token = self
            .github
            .read_only_repo_token(&project.repo, OffsetDateTime::now_utc())
            .await?;
        let pulls = GithubPulls::new(
            &self.client,
            self.github.api(),
            project.repo.clone(),
            token.token,
        );
        let Some(file) = pulls.read_file(path, sha.as_str()).await? else {
            return Ok(None);
        };
        expected_ci::decoded_text(&file)
            .map(Some)
            .ok_or_else(|| PullRequestsError::NotText {
                path: path.to_owned(),
            })
    }

    async fn github_pulls(&self, project: &Project) -> Result<GithubPulls<'_>, PullRequestsError> {
        let token = self
            .github
            .repo_token(&project.repo, OffsetDateTime::now_utc())
            .await?;
        Ok(GithubPulls::new(
            &self.client,
            self.github.api(),
            project.repo.clone(),
            token.token,
        ))
    }
}

pub async fn find(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    number: PullRequestNumber,
) -> Result<PullRequest, PullRequestsError> {
    projects::require_member(db, user, project).await?;
    store::find_pull_request(db, project, number)
        .await?
        .ok_or_else(|| PullRequestsError::NotFound {
            project: project.clone(),
            number,
        })
}

pub async fn list_of_repo_and_number(
    db: &Db,
    repo: &Repo,
    number: PullRequestNumber,
) -> Result<Vec<PullRequest>, PullRequestsError> {
    Ok(store::list_pull_requests_of_repo_and_number(db, repo, number).await?)
}

pub async fn list_of_repo_at_sha(
    db: &Db,
    repo: &Repo,
    sha: &CommitSha,
) -> Result<Vec<PullRequest>, PullRequestsError> {
    Ok(store::list_pull_requests_of_repo_at_sha(db, repo, sha).await?)
}

pub async fn list_open_of_repo_and_base(
    db: &Db,
    repo: &Repo,
    base: &Branch,
) -> Result<Vec<PullRequest>, PullRequestsError> {
    Ok(store::list_open_pull_requests_of_repo_and_base(db, repo, base).await?)
}

pub async fn list_of_task(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
    after: Option<PullRequestNumber>,
    limit: i64,
) -> Result<Vec<PullRequest>, PullRequestsError> {
    projects::require_member(db, user, project).await?;
    Ok(store::list_pull_requests_of_task(db, project, task, after, limit).await?)
}

pub(crate) async fn apply_opened(
    conn: &mut SqliteConnection,
    opened: &PrOpened,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    let pull_request = opened_pull_request(opened).ok_or(ApplyError::Refused(
        "pr.opened needs number, url and draft".to_owned(),
    ))?;
    Ok(store::insert_pull_request(conn, &pull_request, stamp).await?)
}

pub(crate) async fn apply_check_finished(
    conn: &mut SqliteConnection,
    check: &CheckFinished,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    let Some(status) = NewCommitStatus::of_check(check) else {
        tracing::debug!(task = %check.task, "no commit status: the check.finished has no sha, tier or ok");
        return Ok(());
    };
    Ok(store::insert_commit_status(conn, &status, stamp).await?)
}

pub(crate) async fn apply_commit_status_written(
    conn: &mut SqliteConnection,
    written: &CommitStatusWritten,
) -> Result<(), ApplyError> {
    Ok(store::delete_commit_status(conn, written).await?)
}

pub(crate) async fn apply_ready_for_review(
    conn: &mut SqliteConnection,
    ready: &PrReadyForReview,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_draft(conn, &ready.project, ready.number, false).await?)
}

pub(crate) async fn apply_ci_finished(
    conn: &mut SqliteConnection,
    finished: &PrCiFinished,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_ci(conn, finished).await?)
}

pub(crate) async fn apply_merged(
    conn: &mut SqliteConnection,
    merged: &PrMerged,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_merged(conn, merged).await?)
}

pub(crate) async fn apply_closed(
    conn: &mut SqliteConnection,
    closed: &PrClosed,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_closed(conn, closed).await?)
}

pub(crate) async fn apply_synchronized(
    conn: &mut SqliteConnection,
    synchronized: &PrSynchronized,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_head(conn, synchronized).await?)
}

pub(crate) async fn apply_converted_to_draft(
    conn: &mut SqliteConnection,
    converted: &PrConvertedToDraft,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_draft(conn, &converted.project, converted.number, true).await?)
}

pub(crate) async fn apply_mergeable_changed(
    conn: &mut SqliteConnection,
    changed: &PrMergeableChanged,
) -> Result<(), ApplyError> {
    Ok(store::update_pull_request_mergeable(conn, changed).await?)
}

fn opened_pull_request(opened: &PrOpened) -> Option<PullRequest> {
    Some(PullRequest {
        project: opened.project.clone(),
        task: opened.task.clone(),
        number: opened.number?,
        url: opened.url.clone()?,
        draft: opened.draft?,
        state: PullRequestState::Open,
        head_sha: opened.sha.clone(),
        ci: Some(CiResult::Pending),
        merge_commit_sha: None,
        head_in_base: None,
        mergeable: None,
        mergeable_state: None,
    })
}

async fn task_branch(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<TaskBranch, PullRequestsError> {
    let no_branch = || PullRequestsError::NoBranch { task: task.clone() };
    let started: StartedTask = tasks::find_task(db, project, task)
        .await?
        .ok_or_else(no_branch)?;
    match (started.branch, started.base) {
        (Some(branch), Some(base)) => Ok(TaskBranch {
            title: started.title,
            branch,
            base,
        }),
        _ => Err(no_branch()),
    }
}

async fn branch_head(
    pulls: &GithubPulls<'_>,
    branch: &Branch,
) -> Result<String, PullRequestsError> {
    pulls
        .read_branch_head(branch)
        .await?
        .ok_or_else(|| PullRequestsError::BranchNotPushed {
            branch: branch.clone(),
        })
}

fn require_fresh_checks(
    task: &TaskId,
    checks: &LastChecks,
    head: &str,
) -> Result<(), PullRequestsError> {
    let fast = checks
        .fast
        .as_ref()
        .ok_or_else(|| PullRequestsError::NoFastCheck {
            task: task.clone(),
            head: head.to_owned(),
        })?;
    let checked = fast.sha.as_ref().map_or("no sha", |sha| sha.as_str());
    if checked == head {
        return Ok(());
    }
    Err(PullRequestsError::StaleChecks {
        checked: checked.to_owned(),
        head: head.to_owned(),
    })
}

async fn update(
    db: &Db,
    user: &UserId,
    wanted: &WantedPullRequest,
    pulls: &GithubPulls<'_>,
    found: GithubPull,
    title: &str,
    body: &str,
) -> Result<PullRequest, PullRequestsError> {
    let updated = pulls.update(found.number, title, body).await?;
    if !(wanted.ready && updated.draft) {
        return Ok(pull_request_of(wanted, updated));
    }
    pulls.mark_ready(&updated).await?;
    record_ready_for_review(db, user, wanted, updated.number).await?;
    Ok(PullRequest {
        draft: false,
        ..pull_request_of(wanted, updated)
    })
}

async fn record_ready_for_review(
    db: &Db,
    user: &UserId,
    wanted: &WantedPullRequest,
    number: PullRequestNumber,
) -> Result<(), PullRequestsError> {
    let ready = PrReadyForReview {
        project: wanted.project.clone(),
        task: wanted.task.clone(),
        number,
    };
    let event = Event::Tasks(TasksEvent::PrReadyForReview(ready));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(())
}

fn pull_request_of(wanted: &WantedPullRequest, pull: GithubPull) -> PullRequest {
    PullRequest {
        project: wanted.project.clone(),
        task: wanted.task.clone(),
        number: pull.number,
        url: pull.html_url,
        draft: pull.draft,
        state: pull.state,
        head_sha: CommitSha::parse(&pull.head.sha).ok(),
        ci: None,
        merge_commit_sha: None,
        head_in_base: None,
        mergeable: None,
        mergeable_state: None,
    }
}

async fn open(
    db: &Db,
    user: &UserId,
    wanted: &WantedPullRequest,
    pulls: &GithubPulls<'_>,
    new: &NewPull<'_>,
    checks: &LastChecks,
) -> Result<PullRequest, PullRequestsError> {
    let created = pulls.create(new).await?;
    let opened = PrOpened {
        project: wanted.project.clone(),
        task: wanted.task.clone(),
        sha: checks.fast.as_ref().and_then(|fast| fast.sha.clone()),
        number: Some(created.number),
        url: Some(created.html_url.clone()),
        draft: Some(created.draft),
        fields: Map::new(),
    };
    let event = Event::Tasks(TasksEvent::PrOpened(opened));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(PullRequest {
        ci: Some(CiResult::Pending),
        ..pull_request_of(wanted, created)
    })
}
