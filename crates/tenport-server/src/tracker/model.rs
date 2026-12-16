use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::events::EventId;
use crate::name::{Name, parsed_text};
use crate::projects::ProjectId;
use crate::tasks::TaskId;

const URL_SCHEMES: [&str; 2] = ["https://", "http://"];
const MAX_LIST_ID_LENGTH: usize = 64;
const MAX_LABEL_LENGTH: usize = 50;
const AGENT_LABEL: &str = "agent";
const BUG_LABEL: &str = "bug";
const ISSUE_STATES: [&str; 2] = ["open", "closed"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct TrackerUrl(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a tracker link starts with https:// or http:// and has no spaces")]
pub struct TrackerUrlError;

impl TrackerUrl {
    pub fn parse(raw: &str) -> Result<Self, TrackerUrlError> {
        let url = raw.trim();
        let has_scheme = URL_SCHEMES
            .iter()
            .any(|scheme| url.len() > scheme.len() && url.starts_with(scheme));
        if has_scheme && !url.contains(char::is_whitespace) {
            Ok(Self(url.to_owned()))
        } else {
            Err(TrackerUrlError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(TrackerUrl, TrackerUrlError);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum TrackerKind {
    ClickUp,
    Github,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct ListId(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a ClickUp list id has 1 to {MAX_LIST_ID_LENGTH} letters and digits")]
pub struct ListIdError;

impl ListId {
    pub fn parse(raw: &str) -> Result<Self, ListIdError> {
        let length = raw.chars().count();
        let is_alphanumeric = raw.chars().all(|c| c.is_ascii_alphanumeric());
        if (1..=MAX_LIST_ID_LENGTH).contains(&length) && is_alphanumeric {
            Ok(Self(raw.to_owned()))
        } else {
            Err(ListIdError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(ListId, ListIdError);

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(default)]
pub struct TrackerStatuses {
    #[schema(value_type = Option<String>, example = "to do")]
    pub queued: Option<Name>,
    #[schema(value_type = Option<String>, example = "in progress")]
    pub in_progress: Option<Name>,
    #[schema(value_type = Option<String>, example = "complete")]
    pub done: Option<Name>,
}

impl TrackerStatuses {
    pub fn name_of(&self, status: TrackerTaskStatus) -> Option<&Name> {
        match status {
            TrackerTaskStatus::InProgress => self.in_progress.as_ref(),
            TrackerTaskStatus::Done => self.done.as_ref(),
        }
    }

    fn names(&self) -> impl Iterator<Item = &Name> {
        [&self.queued, &self.in_progress, &self.done]
            .into_iter()
            .flatten()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(try_from = "TrackerFields")]
pub struct TrackerSettings {
    pub kind: TrackerKind,
    #[serde(default)]
    pub statuses: TrackerStatuses,
    #[schema(value_type = Option<String>, example = "901234567")]
    pub list: Option<ListId>,
    #[schema(value_type = Option<String>, example = "86c1abcde")]
    pub parent: Option<TaskId>,
}

#[derive(Deserialize)]
struct TrackerFields {
    kind: TrackerKind,
    #[serde(default)]
    statuses: TrackerStatuses,
    #[serde(default)]
    list: Option<ListId>,
    #[serde(default)]
    parent: Option<TaskId>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TrackerSettingsError {
    #[error("list and parent are for ClickUp; a GitHub issue has neither")]
    ClickUpOnly,
    #[error(
        "a GitHub issue is open or closed, so a status of a github tracker is one of them, not {status}"
    )]
    NotIssueState { status: String },
}

impl TryFrom<TrackerFields> for TrackerSettings {
    type Error = TrackerSettingsError;

    fn try_from(fields: TrackerFields) -> Result<Self, TrackerSettingsError> {
        let settings = Self {
            kind: fields.kind,
            statuses: fields.statuses,
            list: fields.list,
            parent: fields.parent,
        };
        match settings.kind {
            TrackerKind::ClickUp => Ok(settings),
            TrackerKind::Github => require_issue_fields(settings),
        }
    }
}

fn require_issue_fields(
    settings: TrackerSettings,
) -> Result<TrackerSettings, TrackerSettingsError> {
    if settings.list.is_some() || settings.parent.is_some() {
        return Err(TrackerSettingsError::ClickUpOnly);
    }
    let not_issue_state = settings
        .statuses
        .names()
        .find(|name| !is_issue_state(name))
        .map(Name::to_string);
    match not_issue_state {
        Some(status) => Err(TrackerSettingsError::NotIssueState { status }),
        None => Ok(settings),
    }
}

fn is_issue_state(name: &Name) -> bool {
    ISSUE_STATES
        .iter()
        .any(|state| name.as_str().eq_ignore_ascii_case(state))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerTask {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub url: String,
    pub comments: Vec<TrackerComment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerComment {
    pub author: String,
    pub date: OffsetDateTime,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Label(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a label has 1 to {MAX_LABEL_LENGTH} characters")]
pub struct LabelError;

impl Label {
    pub fn parse(raw: &str) -> Result<Self, LabelError> {
        let label = raw.trim();
        let length = label.chars().count();
        if (1..=MAX_LABEL_LENGTH).contains(&length) {
            Ok(Self(label.to_owned()))
        } else {
            Err(LabelError)
        }
    }

    pub fn agent() -> Self {
        Self(AGENT_LABEL.to_owned())
    }

    pub fn bug() -> Self {
        Self(BUG_LABEL.to_owned())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(Label, LabelError);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTrackerTask {
    pub title: Name,
    pub description: String,
    pub labels: Vec<Label>,
}

impl NewTrackerTask {
    pub fn new(title: Name, description: String, labels: Vec<Label>, from_agent: bool) -> Self {
        let mut labels = labels;
        if from_agent && !labels.contains(&Label::agent()) {
            labels.push(Label::agent());
        }
        Self {
            title,
            description,
            labels,
        }
    }

    pub fn label_names(&self) -> Vec<&str> {
        self.labels.iter().map(Label::as_str).collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreatedTrackerTask {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum TrackerTaskStatus {
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct TrackerStatusChanged {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    pub event: EventId,
    pub status: TrackerTaskStatus,
    #[schema(example = "in progress")]
    pub result: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackerStatusChange {
    pub project: ProjectId,
    pub task: TaskId,
    pub status: TrackerTaskStatus,
    pub event: EventId,
    pub at: OffsetDateTime,
}
