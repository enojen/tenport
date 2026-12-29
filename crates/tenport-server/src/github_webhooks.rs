#[cfg(test)]
mod tests;

use std::io;
use std::path::{Path, PathBuf};

use ring::hmac;
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::db::Db;
use crate::projects::{self, ProjectsError, Repo};
use crate::pull_requests::{self, PullRequest, PullRequestNumber, PullRequests, PullRequestsError};
use crate::runs::Branch;
use crate::tasks::{self, CommitSha, TaskClosed, TaskId, TasksError};

const SIGNATURE_PREFIX: &str = "sha256=";
const BRANCH_REF_PREFIX: &str = "refs/heads/";
const COMPLETED: &str = "completed";
const PENDING: &str = "pending";
const CLOSED: &str = "closed";
const PULL_REQUEST_ACTIONS: [&str; 4] = [
    "closed",
    "synchronize",
    "converted_to_draft",
    "ready_for_review",
];

#[derive(Debug, thiserror::Error)]
pub enum GithubWebhooksError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("{} is empty", path.display())]
    Empty { path: PathBuf },
    #[error("the signature in X-Hub-Signature-256 is missing or wrong")]
    BadSignature,
    #[error("the {event} webhook is not JSON that Tenport reads: {source}")]
    Unreadable {
        event: String,
        source: serde_json::Error,
    },
    #[error(transparent)]
    PullRequests(#[from] PullRequestsError),
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Tasks(#[from] TasksError),
}

#[derive(Deserialize)]
struct Repository {
    full_name: Repo,
}

#[derive(Deserialize)]
struct PullRequestChanged {
    action: String,
    number: PullRequestNumber,
    repository: Repository,
}

#[derive(Deserialize)]
struct IssueAction {
    action: String,
}

#[derive(Deserialize)]
struct IssueClosed {
    issue: Issue,
    repository: Repository,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
}

#[derive(Deserialize)]
struct CheckRunChanged {
    action: String,
    check_run: CheckHead,
    repository: Repository,
}

#[derive(Deserialize)]
struct CheckSuiteChanged {
    action: String,
    check_suite: CheckHead,
    repository: Repository,
}

#[derive(Deserialize)]
struct CheckHead {
    head_sha: CommitSha,
}

#[derive(Deserialize)]
struct StatusChanged {
    sha: CommitSha,
    state: String,
    #[serde(default)]
    context: String,
    repository: Repository,
}

#[derive(Deserialize)]
struct Pushed {
    #[serde(rename = "ref")]
    pushed_ref: String,
    repository: Repository,
}

pub fn read_secret(path: &Path) -> Result<hmac::Key, GithubWebhooksError> {
    let text = std::fs::read_to_string(path).map_err(|source| GithubWebhooksError::Read {
        path: path.to_owned(),
        source,
    })?;
    let secret = text.trim();
    if secret.is_empty() {
        return Err(GithubWebhooksError::Empty {
            path: path.to_owned(),
        });
    }
    Ok(secret_key(secret))
}

pub fn secret_key(secret: &str) -> hmac::Key {
    hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes())
}

pub fn verify_signature(
    secret: &hmac::Key,
    signature: Option<&str>,
    body: &[u8],
) -> Result<(), GithubWebhooksError> {
    let tag = signature
        .and_then(|signature| signature.strip_prefix(SIGNATURE_PREFIX))
        .and_then(|hex_tag| hex::decode(hex_tag).ok())
        .ok_or(GithubWebhooksError::BadSignature)?;
    hmac::verify(secret, body, &tag).map_err(|_| GithubWebhooksError::BadSignature)
}

pub async fn receive(
    db: &Db,
    pull_requests: &PullRequests,
    event: &str,
    body: &[u8],
) -> Result<(), GithubWebhooksError> {
    match event {
        "pull_request" => on_pull_request(db, pull_requests, parse(event, body)?).await,
        "check_run" => on_check_run(db, pull_requests, parse(event, body)?).await,
        "check_suite" => on_check_suite(db, pull_requests, parse(event, body)?).await,
        "status" => on_status(db, pull_requests, parse(event, body)?).await,
        "push" => on_push(db, pull_requests, parse(event, body)?).await,
        "issues" => on_issue(db, event, body).await,
        _ => Ok(()),
    }
}

fn parse<T: DeserializeOwned>(event: &str, body: &[u8]) -> Result<T, GithubWebhooksError> {
    serde_json::from_slice(body).map_err(|source| GithubWebhooksError::Unreadable {
        event: event.to_owned(),
        source,
    })
}

async fn on_pull_request(
    db: &Db,
    pull_requests: &PullRequests,
    changed: PullRequestChanged,
) -> Result<(), GithubWebhooksError> {
    if !PULL_REQUEST_ACTIONS.contains(&changed.action.as_str()) {
        return Ok(());
    }
    let repo = changed.repository.full_name;
    let found = pull_requests::list_of_repo_and_number(db, &repo, changed.number).await?;
    let mut results = Vec::with_capacity(found.len());
    for pr in &found {
        results.push(pull_requests.refresh(db, pr).await);
    }
    first_error(results)
}

async fn on_issue(db: &Db, event: &str, body: &[u8]) -> Result<(), GithubWebhooksError> {
    let changed: IssueAction = parse(event, body)?;
    if changed.action != CLOSED {
        return Ok(());
    }
    let closed: IssueClosed = parse(event, body)?;
    let Ok(task) = TaskId::parse(&closed.issue.number.to_string()) else {
        return Ok(());
    };
    let repo = closed.repository.full_name;
    for project in projects::list_with_github_tracker_of_repo(db, &repo).await? {
        let task = task.clone();
        tasks::close_of_issue(db, TaskClosed { project, task }).await?;
    }
    Ok(())
}

async fn on_check_run(
    db: &Db,
    pull_requests: &PullRequests,
    changed: CheckRunChanged,
) -> Result<(), GithubWebhooksError> {
    if changed.action != COMPLETED {
        return Ok(());
    }
    refresh_ci(
        db,
        pull_requests,
        &changed.repository.full_name,
        &changed.check_run.head_sha,
    )
    .await
}

async fn on_check_suite(
    db: &Db,
    pull_requests: &PullRequests,
    changed: CheckSuiteChanged,
) -> Result<(), GithubWebhooksError> {
    if changed.action != COMPLETED {
        return Ok(());
    }
    refresh_ci(
        db,
        pull_requests,
        &changed.repository.full_name,
        &changed.check_suite.head_sha,
    )
    .await
}

async fn on_status(
    db: &Db,
    pull_requests: &PullRequests,
    changed: StatusChanged,
) -> Result<(), GithubWebhooksError> {
    if changed.state == PENDING || pull_requests::is_tenbox_context(&changed.context) {
        return Ok(());
    }
    refresh_ci(
        db,
        pull_requests,
        &changed.repository.full_name,
        &changed.sha,
    )
    .await
}

async fn refresh_ci(
    db: &Db,
    pull_requests: &PullRequests,
    repo: &Repo,
    sha: &CommitSha,
) -> Result<(), GithubWebhooksError> {
    let found = pull_requests::list_of_repo_at_sha(db, repo, sha).await?;
    let mut results = Vec::with_capacity(found.len());
    for pr in &found {
        results.push(pull_requests.refresh_ci(db, pr, sha).await);
    }
    first_error(results)
}

async fn on_push(
    db: &Db,
    pull_requests: &PullRequests,
    pushed: Pushed,
) -> Result<(), GithubWebhooksError> {
    let Some(branch) = pushed_branch(&pushed.pushed_ref) else {
        return Ok(());
    };
    let repo = pushed.repository.full_name;
    pull_requests
        .retry_commit_statuses_of_repo(db, &repo)
        .await?;
    let found = pull_requests::list_open_of_repo_and_base(db, &repo, &branch).await?;
    let mut results = Vec::with_capacity(found.len());
    for pr in &found {
        results.push(refresh_mergeable(pull_requests, db, pr).await);
    }
    first_error(results)
}

async fn refresh_mergeable(
    pull_requests: &PullRequests,
    db: &Db,
    pr: &PullRequest,
) -> Result<(), PullRequestsError> {
    pull_requests.refresh_mergeable(db, pr).await.map(drop)
}

pub fn pushed_branch(pushed_ref: &str) -> Option<Branch> {
    let name = pushed_ref.strip_prefix(BRANCH_REF_PREFIX)?;
    Branch::parse(name).ok()
}

fn first_error(results: Vec<Result<(), PullRequestsError>>) -> Result<(), GithubWebhooksError> {
    let mut errors = results.into_iter().filter_map(Result::err);
    let Some(first) = errors.next() else {
        return Ok(());
    };
    for error in errors {
        tracing::warn!(%error, "a pull request of the webhook is not refreshed");
    }
    Err(first.into())
}
