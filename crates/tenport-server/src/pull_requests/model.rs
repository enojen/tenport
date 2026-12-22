use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::events::EventId;
use crate::projects::ProjectId;
use crate::tasks::{CheckFinished, CheckTier, CommitSha, LastChecks, TaskId};

const CHECKS_HEADING: &str = "## Checks";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct PullRequestNumber(i64);

impl From<i64> for PullRequestNumber {
    fn from(number: i64) -> Self {
        Self(number)
    }
}

impl fmt::Display for PullRequestNumber {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PullRequestState {
    Open,
    Closed,
    Merged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum CiResult {
    Pass,
    Fail,
    Pending,
    None,
}

impl CiResult {
    pub fn is_finished(self) -> bool {
        self != Self::Pending
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct PrChanged {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = i64, example = 12)]
    pub number: PullRequestNumber,
    #[doc = "The new head of the branch; without `ci`, the CI is `pending` again"]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub head_sha: Option<CommitSha>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(example = "clean")]
    pub mergeable_state: Option<String>,
    #[doc = "The CI at `head_sha`"]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ci: Option<CiResult>,
    #[doc = "`merged` or `closed` when the pull request ends"]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PullRequestState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    pub merge_commit_sha: Option<CommitSha>,
    #[doc = "Whether the head of the branch is in the base after the merge"]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_in_base: Option<bool>,
}

impl PrChanged {
    pub fn unchanged(project: ProjectId, task: TaskId, number: PullRequestNumber) -> Self {
        Self {
            project,
            task,
            number,
            head_sha: None,
            draft: None,
            mergeable: None,
            mergeable_state: None,
            ci: None,
            state: None,
            merge_commit_sha: None,
            head_in_base: None,
        }
    }

    pub fn of(pr: &PullRequest) -> Self {
        Self::unchanged(pr.project.clone(), pr.task.clone(), pr.number)
    }

    pub fn has_changes(&self) -> bool {
        let unchanged = Self::unchanged(self.project.clone(), self.task.clone(), self.number);
        *self != unchanged
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PullRequest {
    pub project: ProjectId,
    pub task: TaskId,
    pub number: PullRequestNumber,
    pub url: String,
    pub draft: bool,
    pub state: PullRequestState,
    pub head_sha: Option<CommitSha>,
    pub ci: Option<CiResult>,
    pub merge_commit_sha: Option<CommitSha>,
    pub head_in_base: Option<bool>,
    pub mergeable: Option<bool>,
    pub mergeable_state: Option<String>,
}

impl PullRequest {
    pub fn merged(&self) -> bool {
        self.state == PullRequestState::Merged
    }
}

#[derive(Debug, Clone)]
pub struct WantedPullRequest {
    pub project: ProjectId,
    pub task: TaskId,
    pub ready: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenedOrUpdated {
    Opened(PullRequest),
    Updated(PullRequest),
}

pub fn pull_request_body(description: &str, checks: &LastChecks) -> String {
    let tiers: Vec<String> = [("fast", &checks.fast), ("full", &checks.full)]
        .into_iter()
        .filter_map(|(tier, check)| check.as_ref().map(|check| tier_section(tier, check)))
        .collect();
    let checks = format!("{CHECKS_HEADING}\n\n{}", tiers.join("\n\n"));
    let description = description.trim_end_matches('\n');
    if description.is_empty() {
        checks
    } else {
        format!("{description}\n\n{checks}")
    }
}

const GREEN: &str = "green";
const RED: &str = "red";

fn tier_section(tier: &str, check: &CheckFinished) -> String {
    format!("### {tier} tier\n\n{}", tier_summary(check))
}

fn tier_summary(check: &CheckFinished) -> &str {
    match (check.summary.as_deref(), check.ok) {
        (Some(summary), _) => summary,
        (None, Some(true)) => GREEN,
        (None, Some(false)) => RED,
        (None, None) => "",
    }
}

const DESCRIPTION_LIMIT: usize = 140;
const CUT_MARK: char = '…';
const FAST_CONTEXT: &str = "tenbox/fast";
const FULL_CONTEXT: &str = "tenbox/full";
const SUCCESS: &str = "success";
const FAILURE: &str = "failure";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCommitStatus {
    pub project: ProjectId,
    pub task: TaskId,
    pub sha: CommitSha,
    pub context: String,
    pub state: String,
    pub description: String,
}

impl NewCommitStatus {
    pub fn of_check(check: &CheckFinished) -> Option<Self> {
        Some(Self {
            project: check.project.clone(),
            task: check.task.clone(),
            sha: check.sha.clone()?,
            context: context_of(check.tier?).to_owned(),
            state: state_of(check.ok?).to_owned(),
            description: commit_status_description(tier_summary(check)),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedCommitStatus {
    pub status: NewCommitStatus,
    pub event: EventId,
    pub at: OffsetDateTime,
}

fn context_of(tier: CheckTier) -> &'static str {
    match tier {
        CheckTier::Fast => FAST_CONTEXT,
        CheckTier::Full => FULL_CONTEXT,
    }
}

fn state_of(ok: bool) -> &'static str {
    if ok { SUCCESS } else { FAILURE }
}

pub fn commit_status_description(summary: &str) -> String {
    if summary.chars().count() <= DESCRIPTION_LIMIT {
        return summary.to_owned();
    }
    let kept: String = summary.chars().take(DESCRIPTION_LIMIT - 1).collect();
    format!("{kept}{CUT_MARK}")
}
