use std::fmt;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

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
    pub description: String,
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
    pub sha: CommitSha,
    pub tier: CheckTier,
    pub ok: bool,
    pub description: String,
}

impl NewCommitStatus {
    pub fn of_check(check: &CheckFinished) -> Option<Self> {
        Some(Self {
            project: check.project.clone(),
            sha: check.sha.clone()?,
            tier: check.tier?,
            ok: check.ok?,
            description: commit_status_description(tier_summary(check)),
        })
    }

    pub fn context(&self) -> &'static str {
        match self.tier {
            CheckTier::Fast => FAST_CONTEXT,
            CheckTier::Full => FULL_CONTEXT,
        }
    }

    pub fn state(&self) -> &'static str {
        if self.ok { SUCCESS } else { FAILURE }
    }

    pub fn is_for_same_commit_and_tier(&self, other: &Self) -> bool {
        self.project == other.project && self.sha == other.sha && self.tier == other.tier
    }
}

pub fn commit_status_description(summary: &str) -> String {
    if summary.chars().count() <= DESCRIPTION_LIMIT {
        return summary.to_owned();
    }
    let kept: String = summary.chars().take(DESCRIPTION_LIMIT - 1).collect();
    format!("{kept}{CUT_MARK}")
}
