use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::ci::{ci_of, outcomes};
use super::github_pulls::{CachedAnswers, GithubPulls, PolledPull};
use super::model::{CiResult, PullRequest, PullRequestNumber, PullRequestState};
use super::{PullRequests, PullRequestsError, store};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::github::GithubError;
use crate::projects::{self, ProjectId};
use crate::tasks::{
    CommitSha, PrCiFinished, PrClosed, PrConvertedToDraft, PrMergeableChanged, PrMerged,
    PrReadyForReview, PrSynchronized, TasksEvent,
};

#[derive(Debug, Clone, Copy)]
pub struct CiWait {
    pub checks_appear_within: Duration,
    pub pending_at_most: Duration,
}

impl Default for CiWait {
    fn default() -> Self {
        Self {
            checks_appear_within: Duration::from_secs(120),
            pending_at_most: Duration::from_secs(1800),
        }
    }
}

impl CiWait {
    pub(super) fn result(&self, ci: CiResult, waited: Duration) -> CiResult {
        if ci == CiResult::None && waited < self.checks_appear_within {
            CiResult::Pending
        } else {
            ci
        }
    }
}

#[derive(Default)]
pub(super) struct PollState {
    answers: CachedAnswers,
    heads: HashMap<(ProjectId, PullRequestNumber), HeadSeen>,
}

struct HeadSeen {
    sha: CommitSha,
    since: Instant,
    warned: bool,
}

impl PollState {
    fn forget_pull_requests_not_open(&mut self, open: &[PullRequest]) {
        self.heads.retain(|(project, number), _| {
            open.iter()
                .any(|pr| pr.project == *project && pr.number == *number)
        });
    }

    fn head_seen(&mut self, pr: &PullRequest, sha: &CommitSha) -> &mut HeadSeen {
        let seen = self
            .heads
            .entry((pr.project.clone(), pr.number))
            .or_insert_with(|| HeadSeen::new(sha));
        if seen.sha != *sha {
            *seen = HeadSeen::new(sha);
        }
        seen
    }
}

impl HeadSeen {
    fn new(sha: &CommitSha) -> Self {
        Self {
            sha: sha.clone(),
            since: Instant::now(),
            warned: false,
        }
    }
}

impl PullRequests {
    pub fn wake_poller(&self) {
        self.poll_waiting.notify_one();
    }

    pub async fn poll_every(self: Arc<Self>, db: Db, period: Duration) {
        loop {
            if let Err(error) = self.poll_open_pull_requests(&db).await {
                tracing::warn!(%error, "cannot poll the open pull requests");
            }
            tokio::select! {
                () = tokio::time::sleep(period) => {}
                () = self.poll_waiting.notified() => {}
            }
        }
    }

    pub async fn poll_open_pull_requests(&self, db: &Db) -> Result<(), PullRequestsError> {
        let open = store::list_open_pull_requests(db).await?;
        let mut state = self.poll_state.lock().await;
        state.forget_pull_requests_not_open(&open);
        for of_project in open.chunk_by(|a, b| a.project == b.project) {
            self.poll_project(db, &mut state, of_project).await;
        }
        state.answers.forget_unused();
        Ok(())
    }

    async fn poll_project(&self, db: &Db, state: &mut PollState, of_project: &[PullRequest]) {
        let Some(first) = of_project.first() else {
            return;
        };
        let pulls = match self.pulls_of_project(db, &first.project).await {
            Ok(pulls) => pulls,
            Err(PullRequestsError::Github(GithubError::NotInstalled { repo })) => {
                tracing::warn!(project = %first.project, %repo, "the pull requests are not polled: the GitHub App is not installed on the repository");
                return;
            }
            Err(error) => {
                tracing::warn!(project = %first.project, %error, "cannot poll the pull requests of the project");
                return;
            }
        };
        for pr in of_project {
            if let Err(error) = self.poll_pull_request(db, state, &pulls, pr).await {
                tracing::warn!(project = %pr.project, number = %pr.number, %error, "cannot poll the pull request");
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

    async fn poll_pull_request(
        &self,
        db: &Db,
        state: &mut PollState,
        pulls: &GithubPulls<'_>,
        pr: &PullRequest,
    ) -> Result<(), PullRequestsError> {
        let pull = pulls
            .read_pull(pr.number, &mut state.answers)
            .await?
            .ok_or(PullRequestsError::NotOnGithub { number: pr.number })?;
        match pull.state {
            PullRequestState::Open => self.poll_open(db, state, pulls, pr, &pull).await,
            PullRequestState::Closed | PullRequestState::Merged => {
                record_end(db, pulls, pr, &pull).await
            }
        }
    }

    async fn poll_open(
        &self,
        db: &Db,
        state: &mut PollState,
        pulls: &GithubPulls<'_>,
        pr: &PullRequest,
        pull: &PolledPull,
    ) -> Result<(), PullRequestsError> {
        let sha = commit_sha(&pull.head.sha)?;
        let changes = changes_of(pr, pull, &sha);
        if changes.is_empty() {
            return self.poll_ci(db, state, pulls, pr, sha).await;
        }
        let changed = record_changes(db, pr, changes).await?;
        self.poll_ci(db, state, pulls, &changed, sha).await
    }

    async fn poll_ci(
        &self,
        db: &Db,
        state: &mut PollState,
        pulls: &GithubPulls<'_>,
        pr: &PullRequest,
        sha: CommitSha,
    ) -> Result<(), PullRequestsError> {
        if has_finished_ci(pr, &sha) {
            return Ok(());
        }
        let since = state.head_seen(pr, &sha).since;
        let runs = pulls
            .read_check_runs(sha.as_str(), &mut state.answers)
            .await?;
        let status = pulls
            .read_commit_status(sha.as_str(), &mut state.answers)
            .await?;
        let ci = self
            .ci_wait
            .result(ci_of(&outcomes(&runs, &status)), since.elapsed());
        if ci.is_finished() {
            return record_ci_finished(db, pr, sha, ci).await;
        }
        self.warn_when_pending_too_long(state.head_seen(pr, &sha), pr);
        Ok(())
    }

    fn warn_when_pending_too_long(&self, seen: &mut HeadSeen, pr: &PullRequest) {
        if seen.warned || seen.since.elapsed() < self.ci_wait.pending_at_most {
            return;
        }
        seen.warned = true;
        tracing::warn!(project = %pr.project, number = %pr.number, sha = %seen.sha, "the CI is still pending after {} minutes", self.ci_wait.pending_at_most.as_secs() / 60);
    }
}

fn changes_of(pr: &PullRequest, pull: &PolledPull, sha: &CommitSha) -> Vec<TasksEvent> {
    [
        synchronized(pr, sha),
        draft_change(pr, pull),
        mergeable_change(pr, pull),
    ]
    .into_iter()
    .flatten()
    .collect()
}

fn synchronized(pr: &PullRequest, sha: &CommitSha) -> Option<TasksEvent> {
    let same = pr.head_sha.as_ref() == Some(sha);
    (!same).then(|| {
        TasksEvent::PrSynchronized(PrSynchronized {
            project: pr.project.clone(),
            task: pr.task.clone(),
            number: pr.number,
            head_sha: sha.clone(),
        })
    })
}

fn draft_change(pr: &PullRequest, pull: &PolledPull) -> Option<TasksEvent> {
    let (project, task, number) = (pr.project.clone(), pr.task.clone(), pr.number);
    match (pr.draft, pull.draft) {
        (false, true) => Some(TasksEvent::PrConvertedToDraft(PrConvertedToDraft {
            project,
            task,
            number,
        })),
        (true, false) => Some(TasksEvent::PrReadyForReview(PrReadyForReview {
            project,
            task,
            number,
        })),
        _ => None,
    }
}

fn mergeable_change(pr: &PullRequest, pull: &PolledPull) -> Option<TasksEvent> {
    let mergeable = pull.mergeable?;
    let same = pr.mergeable == Some(mergeable)
        && pr.mergeable_state.as_deref() == Some(pull.mergeable_state.as_str());
    (!same).then(|| {
        TasksEvent::PrMergeableChanged(PrMergeableChanged {
            project: pr.project.clone(),
            task: pr.task.clone(),
            number: pr.number,
            mergeable,
            mergeable_state: pull.mergeable_state.clone(),
        })
    })
}

async fn record_changes(
    db: &Db,
    pr: &PullRequest,
    changes: Vec<TasksEvent>,
) -> Result<PullRequest, PullRequestsError> {
    let events = changes.into_iter().map(Event::Tasks).collect();
    events::append_all(db, Actor::Server, events).await?;
    store::find_pull_request(db, &pr.project, pr.number)
        .await?
        .ok_or_else(|| PullRequestsError::NotFound {
            project: pr.project.clone(),
            number: pr.number,
        })
}

fn has_finished_ci(pr: &PullRequest, sha: &CommitSha) -> bool {
    pr.head_sha.as_ref() == Some(sha) && pr.ci.is_some_and(CiResult::is_finished)
}

fn commit_sha(raw: &str) -> Result<CommitSha, PullRequestsError> {
    CommitSha::parse(raw).map_err(|_| PullRequestsError::NotASha {
        sha: raw.to_owned(),
    })
}

async fn record_ci_finished(
    db: &Db,
    pr: &PullRequest,
    sha: CommitSha,
    ci: CiResult,
) -> Result<(), PullRequestsError> {
    let finished = PrCiFinished {
        project: pr.project.clone(),
        task: pr.task.clone(),
        number: pr.number,
        sha,
        ci,
    };
    append(db, TasksEvent::PrCiFinished(finished)).await
}

async fn record_end(
    db: &Db,
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &PolledPull,
) -> Result<(), PullRequestsError> {
    let event = if pull.merged {
        TasksEvent::PrMerged(merged(pulls, pr, pull).await?)
    } else {
        TasksEvent::PrClosed(PrClosed {
            project: pr.project.clone(),
            task: pr.task.clone(),
            number: pr.number,
        })
    };
    append(db, event).await
}

async fn merged(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &PolledPull,
) -> Result<PrMerged, PullRequestsError> {
    let merge_commit = pull
        .merge_commit_sha
        .as_deref()
        .ok_or(PullRequestsError::NoMergeCommit { number: pr.number })?;
    Ok(PrMerged {
        project: pr.project.clone(),
        task: pr.task.clone(),
        number: pr.number,
        merge_commit_sha: commit_sha(merge_commit)?,
        head_in_base: pulls.is_in_base(&pull.base.name, &pull.head.sha).await?,
    })
}

async fn append(db: &Db, event: TasksEvent) -> Result<(), PullRequestsError> {
    events::append(db, Actor::Server, Event::Tasks(event)).await?;
    Ok(())
}
