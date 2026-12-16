use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::accounts::OrganizationId;
use crate::name::{Name, parsed_text};
use crate::projects::{ProjectId, Repo};
use crate::tasks::TaskId;
use crate::tracker::TrackerUrl;

const LANE_ID_MAX_LENGTH: usize = 40;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct LaneId(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error(
    "a lane id has 1 to {LANE_ID_MAX_LENGTH} characters: lower-case letters, digits and -, starting with a letter or a digit"
)]
pub struct LaneIdError;

impl LaneId {
    pub fn parse(raw: &str) -> Result<Self, LaneIdError> {
        let mut chars = raw.chars();
        let starts_well = chars.next().is_some_and(is_lane_char);
        let rest_is_safe = chars.all(|c| is_lane_char(c) || c == '-');
        let short = raw.chars().count() <= LANE_ID_MAX_LENGTH;
        if starts_well && rest_is_safe && short {
            Ok(Self(raw.to_owned()))
        } else {
            Err(LaneIdError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

fn is_lane_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

parsed_text!(LaneId, LaneIdError);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct LaneText(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("the text cannot be empty")]
pub struct LaneTextError;

impl LaneText {
    pub fn parse(raw: &str) -> Result<Self, LaneTextError> {
        let text = raw.trim();
        if text.is_empty() {
            Err(LaneTextError)
        } else {
            Ok(Self(text.to_owned()))
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(LaneText, LaneTextError);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "i64", into = "i64")]
#[sqlx(transparent)]
pub struct PhaseNumber(i64);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a phase number is 1 or more")]
pub struct PhaseNumberError;

impl PhaseNumber {
    pub fn parse(raw: i64) -> Result<Self, PhaseNumberError> {
        if raw >= 1 {
            Ok(Self(raw))
        } else {
            Err(PhaseNumberError)
        }
    }

    pub fn get(self) -> i64 {
        self.0
    }
}

impl TryFrom<i64> for PhaseNumber {
    type Error = PhaseNumberError;

    fn try_from(raw: i64) -> Result<Self, PhaseNumberError> {
        Self::parse(raw)
    }
}

impl From<PhaseNumber> for i64 {
    fn from(phase: PhaseNumber) -> Self {
        phase.0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[serde(rename_all = "snake_case")]
#[sqlx(type_name = "text", rename_all = "snake_case")]
pub enum PhaseState {
    Planned,
    Started,
    Finished,
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaneTaskState {
    NotStarted,
    Started,
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum LaneTaskProgress {
    NotStarted,
    Waiting,
    Working,
    Asking,
    PrOpen,
    Merged,
    Closed,
}

pub fn lane_subject(organization: &OrganizationId, lane: &LaneId) -> String {
    format!("lane:{organization}/{lane}")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(tag = "type")]
pub enum LanesEvent {
    #[serde(rename = "lane.opened")]
    LaneOpened(LaneOpened),
    #[serde(rename = "lane.closed")]
    LaneClosed(LaneClosed),
    #[serde(rename = "lane.phase_planned")]
    PhasePlanned(LanePhasePlanned),
    #[serde(rename = "lane.phase_started")]
    PhaseStarted(LanePhaseStarted),
    #[serde(rename = "lane.phase_finished")]
    PhaseFinished(LanePhaseFinished),
    #[serde(rename = "lane.phase_skipped")]
    PhaseSkipped(LanePhaseSkipped),
    #[serde(rename = "lane.task_added")]
    TaskAdded(LaneTaskAdded),
    #[serde(rename = "lane.task_after_added")]
    TaskAfterAdded(LaneTaskAfterAdded),
    #[serde(rename = "lane.task_after_removed")]
    TaskAfterRemoved(LaneTaskAfterRemoved),
    #[serde(rename = "lane.decision_made")]
    DecisionMade(LaneDecisionMade),
    #[serde(rename = "lane.note_added")]
    NoteAdded(LaneNoteAdded),
    #[serde(rename = "lane.handoff_written")]
    HandoffWritten(LaneHandoffWritten),
}

impl LanesEvent {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::LaneOpened(_) => "lane.opened",
            Self::LaneClosed(_) => "lane.closed",
            Self::PhasePlanned(_) => "lane.phase_planned",
            Self::PhaseStarted(_) => "lane.phase_started",
            Self::PhaseFinished(_) => "lane.phase_finished",
            Self::PhaseSkipped(_) => "lane.phase_skipped",
            Self::TaskAdded(_) => "lane.task_added",
            Self::TaskAfterAdded(_) => "lane.task_after_added",
            Self::TaskAfterRemoved(_) => "lane.task_after_removed",
            Self::DecisionMade(_) => "lane.decision_made",
            Self::NoteAdded(_) => "lane.note_added",
            Self::HandoffWritten(_) => "lane.handoff_written",
        }
    }

    pub fn subject(&self) -> String {
        lane_subject(self.organization(), self.lane())
    }

    pub fn organization(&self) -> &OrganizationId {
        match self {
            Self::LaneOpened(LaneOpened { organization, .. })
            | Self::LaneClosed(LaneClosed { organization, .. })
            | Self::PhasePlanned(LanePhasePlanned { organization, .. })
            | Self::PhaseStarted(LanePhaseStarted { organization, .. })
            | Self::PhaseFinished(LanePhaseFinished { organization, .. })
            | Self::PhaseSkipped(LanePhaseSkipped { organization, .. })
            | Self::TaskAdded(LaneTaskAdded { organization, .. })
            | Self::TaskAfterAdded(LaneTaskAfterAdded { organization, .. })
            | Self::TaskAfterRemoved(LaneTaskAfterRemoved { organization, .. })
            | Self::DecisionMade(LaneDecisionMade { organization, .. })
            | Self::NoteAdded(LaneNoteAdded { organization, .. })
            | Self::HandoffWritten(LaneHandoffWritten { organization, .. }) => organization,
        }
    }

    pub fn lane(&self) -> &LaneId {
        match self {
            Self::LaneOpened(LaneOpened { lane, .. })
            | Self::LaneClosed(LaneClosed { lane, .. })
            | Self::PhasePlanned(LanePhasePlanned { lane, .. })
            | Self::PhaseStarted(LanePhaseStarted { lane, .. })
            | Self::PhaseFinished(LanePhaseFinished { lane, .. })
            | Self::PhaseSkipped(LanePhaseSkipped { lane, .. })
            | Self::TaskAdded(LaneTaskAdded { lane, .. })
            | Self::TaskAfterAdded(LaneTaskAfterAdded { lane, .. })
            | Self::TaskAfterRemoved(LaneTaskAfterRemoved { lane, .. })
            | Self::DecisionMade(LaneDecisionMade { lane, .. })
            | Self::NoteAdded(LaneNoteAdded { lane, .. })
            | Self::HandoffWritten(LaneHandoffWritten { lane, .. }) => lane,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LaneOpened {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = String, example = "Tenbox gets thin: the tracker moves to Tenport")]
    pub goal: LaneText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LaneClosed {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = String, example = "All the work is merged")]
    pub reason: LaneText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LanePhasePlanned {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String, example = "Delete the old flow")]
    pub name: Name,
    #[schema(value_type = String, example = "No command of the old flow is left")]
    pub done_when: LaneText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LanePhaseStarted {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LanePhaseFinished {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String, example = "PR #12 is merged and tenbox help lists no old command")]
    pub evidence: LaneText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LanePhaseSkipped {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String, example = "The work moved to another lane")]
    pub reason: LaneText,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LaneTaskAdded {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
}

macro_rules! lane_task_after_event {
    ($($name:ident),+ $(,)?) => {
        $(
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
            pub struct $name {
                #[schema(value_type = String, example = "o-k3x9qa")]
                pub organization: OrganizationId,
                #[schema(value_type = String, example = "thin-tenbox")]
                pub lane: LaneId,
                #[doc = "The project of the task that waits"]
                #[schema(value_type = String)]
                pub project: ProjectId,
                #[doc = "The task that waits"]
                #[schema(value_type = String, example = "TEN-302")]
                pub task: TaskId,
                #[doc = "The project of the task that is waited for"]
                #[schema(value_type = String)]
                pub on_project: ProjectId,
                #[doc = "The task that is waited for"]
                #[schema(value_type = String, example = "TEN-301")]
                pub on_task: TaskId,
            }
        )+
    };
}

lane_task_after_event!(LaneTaskAfterAdded, LaneTaskAfterRemoved);

macro_rules! lane_event_with_fields {
    ($($name:ident),+ $(,)?) => {
        $(
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
            pub struct $name {
                #[schema(value_type = String, example = "o-k3x9qa")]
                pub organization: OrganizationId,
                #[schema(value_type = String, example = "thin-tenbox")]
                pub lane: LaneId,
                #[serde(flatten)]
                pub fields: Map<String, Value>,
            }
        )+
    };
}

lane_event_with_fields!(LaneNoteAdded, LaneHandoffWritten);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct LaneDecisionMade {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[doc = "The phase the decision is about; none for a decision of the whole lane"]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schema(value_type = Option<i64>, example = 1)]
    pub phase: Option<PhaseNumber>,
    #[serde(flatten)]
    pub fields: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Lane {
    #[schema(value_type = String, example = "o-k3x9qa")]
    pub organization: OrganizationId,
    #[schema(value_type = String, example = "thin-tenbox")]
    pub id: LaneId,
    #[schema(value_type = String)]
    pub goal: LaneText,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub opened_at: OffsetDateTime,
    #[doc = "When the lane was closed, from lane.closed; none while the lane is open"]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub closed_at: Option<OffsetDateTime>,
    #[doc = "Why the lane was closed, from lane.closed; none while the lane is open"]
    #[schema(value_type = Option<String>)]
    pub close_reason: Option<LaneText>,
    pub phases: Vec<Phase>,
    #[doc = "The decisions of the lane, its phases and its tasks in time order, from lane.decision_made, decision.made of a task of the lane and card.answered of a task of the lane"]
    pub decisions: Vec<LaneDecision>,
    #[doc = "The fields of the last lane.handoff_written, such as summary, next, traps and open_questions; none before the first handoff"]
    #[schema(value_type = Option<Object>)]
    pub handoff: Option<Map<String, Value>>,
    #[doc = "The projects that have a task in the lane, by name"]
    pub projects: Vec<LaneProject>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LaneProject {
    #[schema(value_type = String)]
    pub id: ProjectId,
    #[schema(value_type = String, example = "tenbox")]
    pub name: Name,
    #[schema(value_type = String, example = "enojen/tenbox")]
    pub repo: Repo,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct Phase {
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String)]
    pub name: Name,
    #[schema(value_type = String)]
    pub done_when: LaneText,
    pub state: PhaseState,
    #[schema(value_type = Option<String>)]
    pub evidence: Option<LaneText>,
    #[schema(value_type = Option<String>)]
    pub skip_reason: Option<LaneText>,
    pub tasks: Vec<LaneTask>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LaneSummary {
    #[schema(value_type = String, example = "thin-tenbox")]
    pub lane: LaneId,
    #[schema(value_type = String)]
    pub goal: LaneText,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub opened_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub last_event_at: OffsetDateTime,
    #[doc = "When the lane was closed, from lane.closed; none while the lane is open"]
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(value_type = Option<String>, format = DateTime)]
    pub closed_at: Option<OffsetDateTime>,
    #[doc = "Why the lane was closed, from lane.closed; none while the lane is open"]
    #[schema(value_type = Option<String>)]
    pub close_reason: Option<LaneText>,
    pub phases: Vec<PhaseSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PhaseSummary {
    #[schema(value_type = i64, example = 1)]
    pub phase: PhaseNumber,
    #[schema(value_type = String)]
    pub name: Name,
    pub state: PhaseState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LaneTask {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String)]
    pub project_name: Name,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
    #[schema(value_type = Option<String>)]
    pub title: Option<Name>,
    #[schema(value_type = Option<String>)]
    pub url: Option<TrackerUrl>,
    pub state: LaneTaskState,
    pub progress: LaneTaskProgress,
    #[doc = "The tasks this task waits for, from lane.task_after_added; empty when it waits for none"]
    pub after: Vec<LaneTaskAfter>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LaneTaskAfter {
    #[schema(value_type = String)]
    pub project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    pub task: TaskId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema, sqlx::Type)]
#[sqlx(type_name = "text")]
pub enum DecisionSource {
    #[serde(rename = "lane.decision_made")]
    #[sqlx(rename = "lane.decision_made")]
    LaneDecisionMade,
    #[serde(rename = "decision.made")]
    #[sqlx(rename = "decision.made")]
    DecisionMade,
    #[serde(rename = "card.answered")]
    #[sqlx(rename = "card.answered")]
    CardAnswered,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum DecisionLevel {
    Lane,
    Phase,
    Task,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct LaneDecision {
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub at: OffsetDateTime,
    #[doc = "The decision; for an answered card, `Question: ` and the question, a new line, `Answer: ` and the answer"]
    pub text: String,
    pub level: DecisionLevel,
    #[doc = "The phase of a decision of level phase; none otherwise"]
    #[schema(value_type = Option<i64>, example = 1)]
    pub phase: Option<PhaseNumber>,
    #[doc = "The project of a decision of level task; none otherwise"]
    #[schema(value_type = Option<String>)]
    pub project: Option<ProjectId>,
    #[doc = "The task of a decision of level task; none otherwise"]
    #[schema(value_type = Option<String>, example = "TEN-301")]
    pub task: Option<TaskId>,
    pub source: DecisionSource,
}
