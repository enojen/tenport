use std::sync::Arc;
use std::time::Duration;

use tokio::time::Instant;

use super::{TrackerError, TrackerKind, Trackers};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::projects;
use crate::tasks::{self, TasksEvent, TrackerStatusChange, TrackerStatusChanged};

const FAILED_PREFIX: &str = "failed: ";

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
        let waiting: Vec<_> = changes.iter().map(|change| change.event).collect();
        self.status_retries.forget_all_but(&waiting);
        for change in changes
            .iter()
            .filter(|change| self.status_retries.is_due(change.event))
        {
            if let Err(error) = self.send_status_change(db, change).await {
                tracing::warn!(task = %change.task, %error, "cannot record the tracker status change");
            }
        }
        Ok(self.status_retries.next_retry())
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
                self.status_retries
                    .wait_for_retry(change.event, Duration::ZERO);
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
        self.status_retries.forget(change.event);
        Ok(())
    }

    async fn outcome(&self, db: &Db, change: &TrackerStatusChange) -> Outcome {
        match self.change_status(db, change).await {
            Ok(status) => Outcome::Changed(status),
            Err(error) if error.is_temporary() && !self.status_retries.is_too_late(change.at) => {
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
                self.github_issues(&project.repo)
                    .await?
                    .change_status(&change.task, name)
                    .await?
            }
        };
        changed.ok_or_else(|| TrackerError::NoTask {
            task: change.task.clone(),
        })
    }
}
