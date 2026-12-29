use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::model::{NewCommitStatus, QueuedCommitStatus};
use super::{PullRequests, PullRequestsError, store};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::github::GithubError;
use crate::projects::{self, ProjectId, Repo};
use crate::tasks::{CommitStatusWritten, TasksEvent};

const FAILED_PREFIX: &str = "failed: ";

enum Outcome {
    Written,
    Failed(PullRequestsError),
    TryAgain(PullRequestsError),
}

impl PullRequests {
    pub fn wake_commit_status_writer(&self) {
        self.commit_statuses_waiting.notify_one();
    }

    pub async fn retry_commit_statuses_of_repo(
        &self,
        db: &Db,
        repo: &Repo,
    ) -> Result<(), PullRequestsError> {
        let queued = store::list_commit_statuses(db).await?;
        let mut in_repo: HashMap<ProjectId, bool> = HashMap::new();
        for queued in &queued {
            let project = &queued.status.project;
            if !in_repo.contains_key(project) {
                let found = projects::find(db, project).await?;
                in_repo.insert(
                    project.clone(),
                    found.is_some_and(|found| &found.repo == repo),
                );
            }
            if in_repo[project] {
                self.commit_status_retries.forget(queued.event);
            }
        }
        self.wake_commit_status_writer();
        Ok(())
    }

    pub async fn write_commit_statuses_every(self: Arc<Self>, db: Db, period: Duration) {
        loop {
            let next_retry = match self.write_commit_statuses(&db).await {
                Ok(next_retry) => next_retry,
                Err(error) => {
                    tracing::warn!(%error, "cannot write the commit statuses");
                    None
                }
            };
            let wait = next_retry.map_or(period, |next| {
                period.min(next.saturating_duration_since(Instant::now()))
            });
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.commit_statuses_waiting.notified() => {}
            }
        }
    }

    pub async fn write_commit_statuses(
        &self,
        db: &Db,
    ) -> Result<Option<Instant>, PullRequestsError> {
        let queued = store::list_commit_statuses(db).await?;
        let waiting: Vec<_> = queued.iter().map(|queued| queued.event).collect();
        self.commit_status_retries.forget_all_but(&waiting);
        for queued in queued
            .iter()
            .filter(|queued| self.commit_status_retries.is_due(queued.event))
        {
            if let Err(error) = self.write_commit_status(db, queued).await {
                tracing::warn!(task = %queued.status.task, %error, "cannot record the written commit status");
            }
        }
        Ok(self.commit_status_retries.next_retry())
    }

    async fn write_commit_status(
        &self,
        db: &Db,
        queued: &QueuedCommitStatus,
    ) -> Result<(), PullRequestsError> {
        let status = &queued.status;
        let result = match self.outcome(db, queued).await {
            Outcome::Written => status.state.clone(),
            Outcome::Failed(error) => {
                log_failed(status, &error);
                format!("{FAILED_PREFIX}{error}")
            }
            Outcome::TryAgain(error) => {
                tracing::info!(task = %status.task, %error, "the commit status waits for a retry");
                self.commit_status_retries
                    .wait_for_retry(queued.event, error.asked_wait());
                return Ok(());
            }
        };
        let written = CommitStatusWritten {
            project: status.project.clone(),
            task: status.task.clone(),
            event: queued.event,
            sha: status.sha.clone(),
            context: status.context.clone(),
            state: status.state.clone(),
            result,
        };
        let event = Event::Tasks(TasksEvent::CommitStatusWritten(written));
        events::append(db, Actor::Server, event).await?;
        self.commit_status_retries.forget(queued.event);
        Ok(())
    }

    async fn outcome(&self, db: &Db, queued: &QueuedCommitStatus) -> Outcome {
        match self.try_write_commit_status(db, &queued.status).await {
            Ok(()) => Outcome::Written,
            Err(error)
                if (error.is_temporary() || error.is_commit_not_found_yet())
                    && !self.commit_status_retries.is_too_late(queued.at) =>
            {
                Outcome::TryAgain(error)
            }
            Err(error) => Outcome::Failed(error),
        }
    }

    async fn try_write_commit_status(
        &self,
        db: &Db,
        status: &NewCommitStatus,
    ) -> Result<(), PullRequestsError> {
        let pulls = self.pulls_of_project(db, &status.project).await?;
        pulls.write_commit_status(status).await
    }
}

fn log_failed(status: &NewCommitStatus, error: &PullRequestsError) {
    if let PullRequestsError::Github(GithubError::NotInstalled { repo }) = error {
        tracing::debug!(%repo, task = %status.task, "no commit status: the GitHub App is not installed on the repository");
    } else {
        tracing::warn!(project = %status.project, task = %status.task, %error, "cannot write the commit status");
    }
}
