use super::github_pulls::{GithubPull, GithubPulls};
use super::model::{CiResult, PullRequest, PullRequestState};
use super::{PullRequests, PullRequestsError, store};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::tasks::{
    self, CommitSha, PrCiFinished, PrClosed, PrConvertedToDraft, PrMergeableChanged, PrMerged,
    PrReadyForReview, PrSynchronized, TaskClosed, TasksEvent,
};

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
            mergeable_change(stored, pull).into_iter().collect()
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
        if !is_open(pr) {
            return Ok(pr.clone());
        }
        let mut ends = vec![end_of(pulls, pr, pull).await?];
        if is_merged(&ends[0]) && is_task_open(db, pr).await? {
            ends.push(TasksEvent::TaskClosed(TaskClosed {
                project: pr.project.clone(),
                task: pr.task.clone(),
            }));
        }
        self.record_new_events(
            db,
            pr,
            |stored| {
                if is_open(stored) { ends } else { Vec::new() }
            },
        )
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

fn is_open(pr: &PullRequest) -> bool {
    pr.state == PullRequestState::Open
}

fn changes_of(pr: &PullRequest, pull: &GithubPull, sha: &CommitSha) -> Vec<TasksEvent> {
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

fn draft_change(pr: &PullRequest, pull: &GithubPull) -> Option<TasksEvent> {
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

fn mergeable_change(pr: &PullRequest, pull: &GithubPull) -> Option<TasksEvent> {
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

fn ci_finished(pr: &PullRequest, sha: &CommitSha, ci: CiResult) -> Option<TasksEvent> {
    let at_head = pr.head_sha.as_ref() == Some(sha);
    (at_head && !has_finished_ci(pr, sha)).then(|| {
        TasksEvent::PrCiFinished(PrCiFinished {
            project: pr.project.clone(),
            task: pr.task.clone(),
            number: pr.number,
            sha: sha.clone(),
            ci,
        })
    })
}

async fn end_of(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &GithubPull,
) -> Result<TasksEvent, PullRequestsError> {
    if pull.is_merged() {
        return Ok(TasksEvent::PrMerged(merged(pulls, pr, pull).await?));
    }
    Ok(TasksEvent::PrClosed(PrClosed {
        project: pr.project.clone(),
        task: pr.task.clone(),
        number: pr.number,
    }))
}

async fn merged(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
    pull: &GithubPull,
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

fn is_merged(event: &TasksEvent) -> bool {
    matches!(event, TasksEvent::PrMerged(_))
}

async fn is_task_open(db: &Db, pr: &PullRequest) -> Result<bool, PullRequestsError> {
    let task = tasks::find_task(db, &pr.project, &pr.task).await?;
    Ok(task.is_none_or(|task| task.in_progress))
}
