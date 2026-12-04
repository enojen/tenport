use std::collections::HashMap;
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::time::Instant;

use super::{TrackerError, TrackerKind, Trackers};
use crate::db::Db;
use crate::events::{self, Actor, Event, EventId};
use crate::projects;
use crate::tasks::{self, TasksEvent, TrackerStatusChange, TrackerStatusChanged};

const FAILED_PREFIX: &str = "failed: ";

#[derive(Debug, Clone, Copy)]
pub struct StatusRetry {
    pub first_wait: Duration,
    pub longest_wait: Duration,
    pub give_up_after: time::Duration,
}

impl Default for StatusRetry {
    fn default() -> Self {
        Self {
            first_wait: Duration::from_secs(10),
            longest_wait: Duration::from_secs(3600),
            give_up_after: time::Duration::hours(24),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Retry {
    attempts: u32,
    next: Instant,
}

enum Outcome {
    Changed(String),
    Failed(TrackerError),
    TryAgain(TrackerError),
}

impl Trackers {
    pub fn wake_status_sender(&self) {
        self.status_changes_waiting.notify_one();
    }

    pub async fn send_status_changes_every(self: Arc<Self>, db: Db, period: Duration) {
        loop {
            let next_retry = match self.send_status_changes(&db).await {
                Ok(next_retry) => next_retry,
                Err(error) => {
                    tracing::warn!(%error, "cannot send the tracker status changes");
                    None
                }
            };
            let wait = next_retry.map_or(period, |next| {
                period.min(next.saturating_duration_since(Instant::now()))
            });
            tokio::select! {
                () = tokio::time::sleep(wait) => {}
                () = self.status_changes_waiting.notified() => {}
            }
        }
    }

    pub async fn send_status_changes(&self, db: &Db) -> Result<Option<Instant>, TrackerError> {
        let changes = tasks::list_tracker_status_changes(db).await?;
        self.forget_retries_of_sent_changes(&changes);
        for change in changes.iter().filter(|change| self.is_due(change)) {
            if let Err(error) = self.send_status_change(db, change).await {
                tracing::warn!(task = %change.task, %error, "cannot record the tracker status change");
            }
        }
        Ok(self.next_retry())
    }

    async fn send_status_change(
        &self,
        db: &Db,
        change: &TrackerStatusChange,
    ) -> Result<(), TrackerError> {
        let result = match self.outcome(db, change).await {
            Outcome::Changed(status) => status,
            Outcome::Failed(error) => format!("{FAILED_PREFIX}{error}"),
            Outcome::TryAgain(error) => {
                tracing::info!(task = %change.task, %error, "the tracker status change waits for a retry");
                self.wait_for_retry(change.event);
                return Ok(());
            }
        };
        let changed = TrackerStatusChanged {
            project: change.project.clone(),
            task: change.task.clone(),
            event: change.event,
            status: change.status,
            result,
        };
        let event = Event::Tasks(TasksEvent::TrackerStatusChanged(changed));
        events::append(db, Actor::Server, event)
            .await
            .map_err(tasks::TasksError::from)?;
        self.lock_retries().remove(&change.event);
        Ok(())
    }

    async fn outcome(&self, db: &Db, change: &TrackerStatusChange) -> Outcome {
        match self.change_status(db, change).await {
            Ok(status) => Outcome::Changed(status),
            Err(error) if error.is_temporary() && !self.is_too_late(change) => {
                Outcome::TryAgain(error)
            }
            Err(error) => Outcome::Failed(error),
        }
    }

    async fn change_status(
        &self,
        db: &Db,
        change: &TrackerStatusChange,
    ) -> Result<String, TrackerError> {
        let project =
            projects::find(db, &change.project)
                .await?
                .ok_or_else(|| TrackerError::NoTracker {
                    project: change.project.clone(),
                })?;
        let settings = projects::find_tracker_of_project(db, &project.id)
            .await?
            .ok_or_else(|| TrackerError::NoTracker {
                project: project.id.clone(),
            })?;
        let name =
            settings
                .statuses
                .name_of(change.status)
                .ok_or(TrackerError::StatusNotNamed {
                    status: change.status,
                })?;
        let changed = match settings.kind {
            TrackerKind::ClickUp => {
                self.clickup(&project)
                    .await?
                    .change_status(&change.task, name)
                    .await?
            }
            TrackerKind::Github => {
                self.github_issues(&project)
                    .await?
                    .change_status(&change.task, name)
                    .await?
            }
        };
        changed.ok_or_else(|| TrackerError::NoTask {
            task: change.task.clone(),
        })
    }

    fn is_too_late(&self, change: &TrackerStatusChange) -> bool {
        OffsetDateTime::now_utc() - change.at >= self.status_retry.give_up_after
    }

    fn is_due(&self, change: &TrackerStatusChange) -> bool {
        self.lock_retries()
            .get(&change.event)
            .is_none_or(|retry| retry.next <= Instant::now())
    }

    fn wait_for_retry(&self, event: EventId) {
        let mut retries = self.lock_retries();
        let attempts = retries.get(&event).map_or(1, |retry| retry.attempts + 1);
        let wait = self.retry_wait(attempts);
        retries.insert(
            event,
            Retry {
                attempts,
                next: Instant::now() + wait,
            },
        );
    }

    fn retry_wait(&self, attempts: u32) -> Duration {
        let doubled = 2_u32.saturating_pow(attempts.saturating_sub(1));
        self.status_retry
            .first_wait
            .saturating_mul(doubled)
            .min(self.status_retry.longest_wait)
    }

    fn next_retry(&self) -> Option<Instant> {
        self.lock_retries().values().map(|retry| retry.next).min()
    }

    fn forget_retries_of_sent_changes(&self, waiting: &[TrackerStatusChange]) {
        self.lock_retries()
            .retain(|event, _| waiting.iter().any(|change| change.event == *event));
    }

    fn lock_retries(&self) -> MutexGuard<'_, HashMap<EventId, Retry>> {
        self.status_retries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}
