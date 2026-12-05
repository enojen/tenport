use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::id::short_id;
use crate::name::{Name, parsed_text};
use crate::projects::{ProjectId, Repo};
use crate::tasks::{CommitSha, TaskId};
use crate::tracker::Label;

const KIND_LABELS: [&str; 5] = ["bug", "feature", "enhancement", "docs", "chore"];
const TENBOX_REPO: &str = "enojen/tenbox";
const TENYARD_REPO: &str = "enojen/tenyard";

short_id!(ReportId, "r-", "a report id");

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct ReportText(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the text cannot be empty")]
pub struct ReportTextError;

impl ReportText {
    pub fn parse(raw: &str) -> Result<Self, ReportTextError> {
        let text = raw.trim();
        if text.is_empty() {
            Err(ReportTextError)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(ReportText, ReportTextError);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ReportRepository {
    Tenbox,
    Tenyard,
}

impl ReportRepository {
    pub fn repo(self) -> Repo {
        let repo = match self {
            Self::Tenbox => TENBOX_REPO,
            Self::Tenyard => TENYARD_REPO,
        };
        Repo::parse(repo).expect("the repository of a report is owner/name")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum ReportState {
    New,
    IssueOpened,
    Dismissed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum ReportsEvent {
    #[serde(rename = "report.filed")]
    ReportFiled(ReportFiled),
    #[serde(rename = "report.issue_opened")]
    IssueOpened(IssueOpened),
    #[serde(rename = "report.dismissed")]
    ReportDismissed(ReportDismissed),
}

impl ReportsEvent {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::ReportFiled(_) => "report.filed",
            Self::IssueOpened(_) => "report.issue_opened",
            Self::ReportDismissed(_) => "report.dismissed",
        }
    }

    pub fn subject(&self) -> String {
        let report = match self {
            Self::ReportFiled(filed) => &filed.id,
            Self::IssueOpened(opened) => &opened.report,
            Self::ReportDismissed(dismissed) => &dismissed.report,
        };
        format!("report:{report}")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportFiled {
    pub id: ReportId,
    pub title: Name,
    pub why: ReportText,
    pub what: ReportText,
    pub done: ReportText,
    pub evidence: ReportText,
    pub labels: Vec<Label>,
    pub repository: ReportRepository,
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    #[serde(alias = "tenbox_commit")]
    pub tenbox_sha: Option<CommitSha>,
    pub from_agent: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssueOpened {
    pub report: ReportId,
    pub number: i64,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportDismissed {
    pub report: ReportId,
    pub reason: ReportText,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub filed: ReportFiled,
    pub state: ReportState,
    pub issue_number: Option<i64>,
    pub issue_url: Option<String>,
    pub reason: Option<ReportText>,
    pub filed_at: OffsetDateTime,
}

impl ReportFiled {
    pub fn issue_body(&self) -> String {
        let mut parts = vec![
            section("Why", &self.why),
            section("What", &self.what),
            section("Done when", &self.done),
            section("Evidence", &self.evidence),
        ];
        parts.extend(self.found_line());
        parts.join("\n\n")
    }

    pub fn issue_labels(&self) -> Vec<Label> {
        let mut labels = self.labels.clone();
        if !labels.iter().any(names_a_kind) {
            labels.insert(0, Label::bug());
        }
        labels
    }

    fn found_line(&self) -> Option<String> {
        match (&self.task, &self.tenbox_sha) {
            (Some(task), Some(commit)) => Some(format!("Found by task {task} on tenbox {commit}.")),
            (Some(task), None) => Some(format!("Found by task {task}.")),
            (None, Some(commit)) => Some(format!("Found on tenbox {commit}.")),
            (None, None) => None,
        }
    }
}

fn section(heading: &str, text: &ReportText) -> String {
    format!("**{heading}**\n\n{text}")
}

fn names_a_kind(label: &Label) -> bool {
    KIND_LABELS.contains(&label.as_str())
}
