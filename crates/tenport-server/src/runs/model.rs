use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use crate::accounts::{TokenHash, UserId};
use crate::agents::AgentId;
use crate::cluster::{JobName, JobPhase, PodName};
use crate::name::parsed_text;
use crate::projects::ProjectId;
use crate::tasks::TaskId;

use super::command::CommandName;

macro_rules! dns_label {
    ($name:ident, $error:ident, $message:literal) => {
        #[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
        #[serde(try_from = "String", into = "String")]
        #[sqlx(transparent)]
        pub struct $name(String);

        #[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
        #[error($message)]
        pub struct $error;

        impl $name {
            pub fn parse(raw: &str) -> Result<Self, $error> {
                if is_dns_label(raw) {
                    Ok(Self(raw.to_owned()))
                } else {
                    Err($error)
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        parsed_text!($name, $error);
    };
}

dns_label!(
    RunName,
    RunNameError,
    "a run name is lower-case letters, digits and -, as the name of its Job"
);

impl From<JobName> for RunName {
    fn from(job: JobName) -> Self {
        Self(job.as_str().to_owned())
    }
}

impl From<PodName> for RunName {
    fn from(pod: PodName) -> Self {
        Self(pod.as_str().to_owned())
    }
}

impl From<&RunName> for PodName {
    fn from(run: &RunName) -> Self {
        PodName::new(run.as_str())
    }
}

impl From<&RunName> for JobName {
    fn from(run: &RunName) -> Self {
        JobName::new(run.as_str())
    }
}

dns_label!(
    ClassName,
    ClassNameError,
    "a class is lower-case letters, digits and -, as in classes.yaml"
);
impl ClassName {
    pub fn of_worker_agent() -> Self {
        Self(WORKER_AGENT_CLASS.to_owned())
    }
}

impl ClassName {
    pub fn of_check_run() -> Self {
        Self(CHECK_RUN_CLASS.to_owned())
    }
}

impl ClassName {
    pub fn of_project_runtime() -> Self {
        Self(PROJECT_RUNTIME_CLASS.to_owned())
    }
}

impl ClassName {
    pub fn of_try_agent() -> Self {
        Self(TRY_AGENT_CLASS.to_owned())
    }
}

const WORKER_AGENT_CLASS: &str = "build";
const CHECK_RUN_CLASS: &str = "build";
const PROJECT_RUNTIME_CLASS: &str = "build";
const TRY_AGENT_CLASS: &str = "build";

fn is_dns_label(raw: &str) -> bool {
    let starts_well = raw.chars().next().is_some_and(|c| c.is_ascii_lowercase());
    starts_well
        && raw
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct Branch(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a branch is letters, digits, and . _ / - only, and does not start with -")]
pub struct BranchError;

impl Branch {
    pub fn parse(raw: &str) -> Result<Self, BranchError> {
        let starts_well = raw.chars().next().is_some_and(|c| c != '-');
        let is_safe = raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
        if starts_well && is_safe {
            Ok(Self(raw.to_owned()))
        } else {
            Err(BranchError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(Branch, BranchError);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum RunsEvent {
    #[serde(rename = "run.started")]
    RunStarted(RunStarted),
    #[serde(rename = "run.finished")]
    RunFinished(RunFinished),
    #[serde(rename = "run_token.added")]
    RunTokenAdded(RunTokenAdded),
}

impl RunsEvent {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RunStarted(_) => "run.started",
            Self::RunFinished(_) => "run.finished",
            Self::RunTokenAdded(_) => "run_token.added",
        }
    }

    pub fn subject(&self) -> String {
        match self {
            Self::RunStarted(started) => format!("run:{}", started.run),
            Self::RunFinished(finished) => format!("run:{}", finished.run),
            Self::RunTokenAdded(added) => format!("run:{}", added.run),
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize, ToSchema, sqlx::Type,
)]
#[serde(rename_all = "kebab-case")]
#[sqlx(type_name = "text", rename_all = "kebab-case")]
pub enum RunKind {
    #[default]
    WorkerAgent,
    CheckRun,
    ProjectRuntime,
    TryAgent,
}

impl RunKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WorkerAgent => "worker-agent",
            Self::CheckRun => "check-run",
            Self::ProjectRuntime => "project-runtime",
            Self::TryAgent => "try-agent",
        }
    }

    pub fn of_job_label(label: Option<&str>) -> Option<Self> {
        match label {
            None | Some("worker-agent") => Some(Self::WorkerAgent),
            Some("check-run") => Some(Self::CheckRun),
            Some("try-agent") => Some(Self::TryAgent),
            Some(_) => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunStarted {
    pub project: ProjectId,
    pub task: TaskId,
    pub run: RunName,
    #[serde(default)]
    pub kind: RunKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<CommandName>,
    pub class: ClassName,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<AgentId>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunTokenAdded {
    pub project: ProjectId,
    pub task: TaskId,
    pub run: RunName,
    pub user: UserId,
    pub hash: TokenHash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunCaller {
    pub run: RunName,
    pub project: ProjectId,
    pub task: TaskId,
    pub user: UserId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RunFinished {
    pub project: ProjectId,
    pub task: TaskId,
    pub run: RunName,
    #[serde(flatten)]
    pub finish: Finish,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Finish {
    pub phase: FinishedPhase,
    pub reason: Option<String>,
    pub exit_code: Option<i32>,
    pub oom_kill: Option<u64>,
    pub output: Option<serde_json::Value>,
}

impl Finish {
    pub fn unknown() -> Self {
        Self::without_box(FinishedPhase::Unknown, None)
    }

    pub fn stopped() -> Self {
        Self::without_box(FinishedPhase::Failed, Some(STOPPED.to_owned()))
    }

    fn without_box(phase: FinishedPhase, reason: Option<String>) -> Self {
        Self {
            phase,
            reason,
            exit_code: None,
            oom_kill: None,
            output: None,
        }
    }
}

const STOPPED: &str = "Stopped";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
pub enum FinishedPhase {
    Succeeded,
    Failed,
    Unknown,
}

impl From<FinishedPhase> for RunPhase {
    fn from(phase: FinishedPhase) -> Self {
        match phase {
            FinishedPhase::Succeeded => Self::Succeeded,
            FinishedPhase::Failed => Self::Failed,
            FinishedPhase::Unknown => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub name: RunName,
    pub project: ProjectId,
    pub task: TaskId,
    pub kind: RunKind,
    pub command: Option<CommandName>,
    pub class: ClassName,
    pub agent: Option<AgentId>,
    pub created: OffsetDateTime,
    pub finished: Option<Finish>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ToSchema)]
pub enum RunPhase {
    Running,
    Succeeded,
    Failed,
    Unknown,
}

impl From<JobPhase> for RunPhase {
    fn from(phase: JobPhase) -> Self {
        match phase {
            JobPhase::Running => Self::Running,
            JobPhase::Succeeded => Self::Succeeded,
            JobPhase::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunState {
    pub run: Run,
    pub phase: RunPhase,
    pub reason: Option<String>,
    pub exit_code: Option<i32>,
    pub oom_kill: Option<u64>,
    pub output: Option<serde_json::Value>,
    pub address: Option<String>,
    pub sidecar: Option<String>,
}
