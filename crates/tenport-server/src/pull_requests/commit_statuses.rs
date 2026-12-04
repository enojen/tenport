use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::time::Instant;

use super::model::NewCommitStatus;
use super::{PullRequests, PullRequestsError};
use crate::db::Db;
use crate::github::GithubError;
use crate::tasks::CheckFinished;

pub(super) struct WaitingCommitStatus {
    status: NewCommitStatus,
    since: OffsetDateTime,
    attempts: u32,
    next: Instant,
}

impl WaitingCommitStatus {
    fn new(status: NewCommitStatus) -> Self {
        Self {
            status,
            since: OffsetDateTime::now_utc(),
            attempts: 0,
            next: Instant::now(),
        }
    }

    fn is_due(&self) -> bool {
        self.next <= Instant::now()
    }
}

impl PullRequests {
    pub fn write_commit_statuses(&self, checks: &[CheckFinished]) {
        let statuses: Vec<NewCommitStatus> = checks.iter().filter_map(status_of_check).collect();
        if statuses.is_empty() {
            return;
        }
        let mut waiting = self.lock_commit_statuses();
        for status in statuses {
            waiting.retain(|other| !other.status.is_for_same_commit_and_tier(&status));
            waiting.push(WaitingCommitStatus::new(status));
        }
        drop(waiting);
        self.commit_statuses_waiting.notify_one();
    }

    pub async fn write_commit_statuses_every(self: Arc<Self>, db: Db, period: Duration) {
        loop {
            self.write_due_commit_statuses(&db).await;
            let wait = self.next_commit_status_retry().map_or(period, |next| {
                period.min(next.saturating_duration_since(Instant::now()))
            });
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.commit_statuses_waiting.notified() => {}
            }
        }
    }

    async fn write_due_commit_statuses(&self, db: &Db) {
        for waiting in self.take_due_commit_statuses() {
            self.write_commit_status(db, waiting).await;
        }
    }

    async fn write_commit_status(&self, db: &Db, waiting: WaitingCommitStatus) {
        let status = &waiting.status;
        match self.try_write_commit_status(db, status).await {
            Ok(()) => {}
            Err(PullRequestsError::Github(GithubError::NotInstalled { repo })) => {
                tracing::debug!(%repo, sha = %status.sha.as_str(), "no commit status: the GitHub App is not installed on the repository");
            }
            Err(error) if error.is_temporary() && !self.is_too_late(&waiting) => {
                tracing::info!(sha = %status.sha.as_str(), %error, "the commit status waits for a retry");
                self.wait_for_retry(waiting, &error);
            }
            Err(error) => {
                tracing::warn!(project = %status.project, sha = %status.sha.as_str(), %error, "cannot write the commit status");
            }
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

    fn is_too_late(&self, waiting: &WaitingCommitStatus) -> bool {
        OffsetDateTime::now_utc() - waiting.since >= self.status_retry.give_up_after
    }

    fn wait_for_retry(&self, waiting: WaitingCommitStatus, error: &PullRequestsError) {
        let attempts = waiting.attempts + 1;
        let wait = self
            .status_retry
            .wait_after(attempts)
            .max(error.asked_wait());
        let retry = WaitingCommitStatus {
            attempts,
            next: Instant::now() + wait,
            ..waiting
        };
        let mut statuses = self.lock_commit_statuses();
        let replaced = statuses
            .iter()
            .any(|other| other.status.is_for_same_commit_and_tier(&retry.status));
        if !replaced {
            statuses.push(retry);
        }
    }

    fn take_due_commit_statuses(&self) -> Vec<WaitingCommitStatus> {
        let mut statuses = self.lock_commit_statuses();
        let (due, later) = statuses.drain(..).partition(WaitingCommitStatus::is_due);
        *statuses = later;
        due
    }

    fn next_commit_status_retry(&self) -> Option<Instant> {
        self.lock_commit_statuses()
            .iter()
            .map(|waiting| waiting.next)
            .min()
    }

    fn lock_commit_statuses(&self) -> MutexGuard<'_, Vec<WaitingCommitStatus>> {
        self.commit_statuses
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

fn status_of_check(check: &CheckFinished) -> Option<NewCommitStatus> {
    let status = NewCommitStatus::of_check(check);
    if status.is_none() {
        tracing::debug!(task = %check.task, "no commit status: the check.finished has no sha, tier or ok");
    }
    status
}
