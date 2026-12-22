use super::github_pulls::{GithubPull, GithubPulls};
use super::model::{CiResult, PrChanged, PullRequest, PullRequestState};
use super::{PullRequests, PullRequestsError, store};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::tasks::{self, CommitSha, TaskClosed, TasksEvent};

impl PullRequests {
    pub(super) async fn record_changes(
        &self,
        db: &Db,
        pr: &PullRequest,
        pull: &GithubPull,
        sha: &CommitSha,
    ) -> Result<PullRequest, PullRequestsError> {
        self.record_new_events(db, pr, |stored| changes_of(stored, pull, sha))
            .await
    }

    pub(super) async fn record_mergeable(
        &self,
        db: &Db,
        pr: &PullRequest,
        pull: &GithubPull,
    ) -> Result<PullRequest, PullRequestsError> {
        self.record_new_events(db, pr, |stored| {
            events_of(with_mergeable(PrChanged::of(stored), stored, pull))
        })
        .await
    }

    pub(super) async fn record_ci_finished(
        &self,
        db: &Db,
        pr: &PullRequest,
        sha: &CommitSha,
        ci: CiResult,
    ) -> Result<PullRequest, PullRequestsError> {
        self.record_new_events(db, pr, |stored| {
            ci_finished(stored, sha, ci).into_iter().collect()
        })
        .await
    }

    pub(super) async fn record_end(
        &self,
        db: &Db,
        pulls: &GithubPulls<'_>,
        pr: &PullRequest,
        pull: &GithubPull,
    ) -> Result<PullRequest, PullRequestsError> {
        if has_recorded_end(pr, pull) {
            return Ok(pr.clone());
        }
        let mut ends = vec![end_of(pulls, pr, pull).await?];
        if is_merged(&ends[0]) && is_task_open(db, pr).await? {
            ends.push(TasksEvent::TaskClosed(TaskClosed {
                project: pr.project.clone(),
                task: pr.task.clone(),
            }));
        }
        self.record_new_events(db, pr, |stored| {
            if has_recorded_end(stored, pull) {
                Vec::new()
            } else {
                ends
            }
        })
        .await
    }

    async fn record_new_events(
        &self,
        db: &Db,
        pr: &PullRequest,
        events_of: impl FnOnce(&PullRequest) -> Vec<TasksEvent>,
    ) -> Result<PullRequest, PullRequestsError> {
        let _recording = self.recording.lock().await;
        let stored = require_stored(db, pr).await?;
        let new_events: Vec<Event> = events_of(&stored).into_iter().map(Event::Tasks).collect();
        if new_events.is_empty() {
            return Ok(stored);
        }
        events::append_all(db, Actor::Server, new_events).await?;
        require_stored(db, pr).await
    }
}

pub(super) fn has_finished_ci(pr: &PullRequest, sha: &CommitSha) -> bool {
    pr.head_sha.as_ref() == Some(sha) && pr.ci.is_some_and(CiResult::is_finished)
}

pub(super) fn commit_sha(raw: &str) -> Result<CommitSha, PullRequestsError> {
    CommitSha::parse(raw).map_err(|_| PullRequestsError::NotASha {
        sha: raw.to_owned(),
    })
}

async fn require_stored(db: &Db, pr: &PullRequest) -> Result<PullRequest, PullRequestsError> {
    store::find_pull_request(db, &pr.project, pr.number)
        .await?
        .ok_or_else(|| PullRequestsError::NotFound {
            project: pr.project.clone(),
            number: pr.number,
        })
}

fn has_recorded_end(pr: &PullRequest, pull: &GithubPull) -> bool {
    match pr.state {
        PullRequestState::Open => false,
        PullRequestState::Closed => !pull.is_merged(),
        PullRequestState::Merged => true,
    }
}

fn changes_of(pr: &PullRequest, pull: &GithubPull, sha: &CommitSha) -> Vec<TasksEvent> {
    let changed = with_head(PrChanged::of(pr), pr, sha);
    let changed = with_draft(changed, pr, pull);
    events_of(with_mergeable(changed, pr, pull))
}

fn events_of(changed: PrChanged) -> Vec<TasksEvent> {
    if changed.has_changes() {
        vec![TasksEvent::PrChanged(changed)]
    } else {
        Vec::new()
    }
}

fn with_head(changed: PrChanged, pr: &PullRequest, sha: &CommitSha) -> PrChanged {
    if pr.head_sha.as_ref() == Some(sha) {
        return changed;
    }
    PrChanged {
        head_sha: Some(sha.clone()),
        ..changed
    }
}

fn with_draft(changed: PrChanged, pr: &PullRequest, pull: &GithubPull) -> PrChanged {
    if pr.draft == pull.draft {
        return changed;
    }
    PrChanged {
        draft: Some(pull.draft),
        ..changed
    }
}

fn with_mergeable(changed: PrChanged, pr: &PullRequest, pull: &GithubPull) -> PrChanged {
    let Some(mergeable) = pull.mergeable else {
        return changed;
    };
    let same = pr.mergeable == Some(mergeable)
        && pr.mergeable_state.as_deref() == Some(pull.mergeable_state.as_str());
    if same {
        return changed;
    }
    PrChanged {
        mergeable: Some(mergeable),
        mergeable_state: Some(pull.mergeable_state.clone()),
        ..changed
    }
}

fn ci_finished(pr: &PullRequest, sha: &CommitSha, ci: CiResult) -> Option<TasksEvent> {
    let at_head = pr.head_sha.as_ref() == Some(sha);
    (at_head && pr.ci != Some(ci)).then(|| {
        TasksEvent::PrChanged(PrChanged {
            head_sha: Some(sha.clone()),
            ci: Some(ci),
            ..PrChanged::of(pr)
        })
    })
}

async fn end_of(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &GithubPull,
) -> Result<TasksEvent, PullRequestsError> {
    if pull.is_merged() {
        return Ok(TasksEvent::PrChanged(merged(pulls, pr, pull).await?));
    }
    Ok(TasksEvent::PrChanged(PrChanged {
        state: Some(PullRequestState::Closed),
        ..PrChanged::of(pr)
    }))
}

async fn merged(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &GithubPull,
) -> Result<PrChanged, PullRequestsError> {
    let merge_commit = pull
        .merge_commit_sha
        .as_deref()
        .ok_or(PullRequestsError::NoMergeCommit { number: pr.number })?;
    Ok(PrChanged {
        state: Some(PullRequestState::Merged),
        merge_commit_sha: Some(commit_sha(merge_commit)?),
        head_in_base: Some(pulls.is_in_base(&pull.base.name, &pull.head.sha).await?),
        ..PrChanged::of(pr)
    })
}

fn is_merged(event: &TasksEvent) -> bool {
    matches!(
        event,
        TasksEvent::PrChanged(PrChanged {
            state: Some(PullRequestState::Merged),
            ..
        })
    )
}

async fn is_task_open(db: &Db, pr: &PullRequest) -> Result<bool, PullRequestsError> {
    let task = tasks::find_task(db, &pr.project, &pr.task).await?;
    Ok(task.is_none_or(|task| task.in_progress))
}
