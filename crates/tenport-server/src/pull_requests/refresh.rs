use super::changes::{commit_sha, has_finished_ci};
use super::ci::{ci_of, outcomes};
use super::expected_ci::expects_ci;
use super::github_pulls::{CachedAnswers, GithubPulls, PolledPull};
use super::model::{CiResult, PullRequest, PullRequestState};
use super::{PullRequests, PullRequestsError};
use crate::db::Db;
use crate::tasks::CommitSha;

impl PullRequests {
    pub async fn refresh(&self, db: &Db, pr: &PullRequest) -> Result<(), PullRequestsError> {
        let pulls = self.pulls_of_project(db, &pr.project).await?;
        let pull = read_pull(&pulls, pr).await?;
        let sha = commit_sha(&pull.head.sha)?;
        let changed = match pull.state {
            PullRequestState::Open => self.record_changes(db, pr, &pull, &sha).await?,
            PullRequestState::Closed | PullRequestState::Merged => {
                self.record_end(db, &pulls, pr, &pull).await?
            }
        };
        self.settle_ci(db, &pulls, &changed, &pull.base.name, &sha)
            .await
            .map(drop)
    }

    pub async fn refresh_ci(
        &self,
        db: &Db,
        pr: &PullRequest,
        sha: &CommitSha,
    ) -> Result<(), PullRequestsError> {
        if has_finished_ci(pr, sha) {
            return Ok(());
        }
        let pulls = self.pulls_of_project(db, &pr.project).await?;
        let ci = read_ci(&pulls, sha).await?;
        if is_pass_or_fail(ci) {
            self.record_ci_finished(db, pr, sha, ci).await?;
        }
        Ok(())
    }

    pub async fn refresh_mergeable(
        &self,
        db: &Db,
        pr: &PullRequest,
    ) -> Result<PullRequest, PullRequestsError> {
        if pr.state != PullRequestState::Open {
            return Ok(pr.clone());
        }
        let pulls = self.pulls_of_project(db, &pr.project).await?;
        let pull = read_pull(&pulls, pr).await?;
        self.record_mergeable(db, pr, &pull).await
    }

    pub(super) async fn settle_ci(
        &self,
        db: &Db,
        pulls: &GithubPulls<'_>,
        pr: &PullRequest,
        base: &str,
        sha: &CommitSha,
    ) -> Result<PullRequest, PullRequestsError> {
        if has_finished_ci(pr, sha) {
            return Ok(pr.clone());
        }
        let ci = ci_or_none_expected(pulls, base, sha).await?;
        if !ci.is_finished() {
            return Ok(pr.clone());
        }
        self.record_ci_finished(db, pr, sha, ci).await
    }
}

async fn read_pull(
    pulls: &GithubPulls<'_>,
    pr: &PullRequest,
) -> Result<PolledPull, PullRequestsError> {
    pulls
        .read_pull(pr.number, &mut CachedAnswers::default())
        .await?
        .ok_or(PullRequestsError::NotOnGithub { number: pr.number })
}

async fn read_ci(pulls: &GithubPulls<'_>, sha: &CommitSha) -> Result<CiResult, PullRequestsError> {
    let mut answers = CachedAnswers::default();
    let runs = pulls.read_check_runs(sha.as_str(), &mut answers).await?;
    let status = pulls.read_commit_status(sha.as_str(), &mut answers).await?;
    Ok(ci_of(&outcomes(&runs, &status)))
}

async fn ci_or_none_expected(
    pulls: &GithubPulls<'_>,
    base: &str,
    sha: &CommitSha,
) -> Result<CiResult, PullRequestsError> {
    let ci = read_ci(pulls, sha).await?;
    if ci != CiResult::None || !expects_ci(pulls, base, sha.as_str()).await? {
        return Ok(ci);
    }
    Ok(CiResult::Pending)
}

fn is_pass_or_fail(ci: CiResult) -> bool {
    matches!(ci, CiResult::Pass | CiResult::Fail)
}
