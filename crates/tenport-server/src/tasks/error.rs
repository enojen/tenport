use super::model::{CommitSha, TaskId};
use super::state::GateGap;
use super::try_rules::TryRefusal;
use crate::events::EventsError;
use crate::projects::ProjectsError;
use crate::runs::{Branch, RunsError};

#[derive(Debug, thiserror::Error)]
pub enum TasksError {
    #[error("only Tenport writes {kind}: send DELETE /tasks/{{task}}?project=<id>")]
    EventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it changes the status in the tracker")]
    TrackerEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}: send POST /pull-requests")]
    PullRequestEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}: send POST /tasks/{{task}}/gate")]
    GateEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it reads the pull request on GitHub")]
    ServerEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, when it starts the run of a step")]
    StepEventNotAllowed { kind: &'static str },
    #[error("only Tenport writes {kind}, after it writes the commit status on GitHub")]
    CommitStatusEventNotAllowed { kind: &'static str },
    #[error("the gate refuses {task}: missing {}", named_gaps(missing, unproved))]
    GateRefused {
        task: TaskId,
        missing: Vec<GateGap>,
        unproved: Vec<String>,
    },
    #[error(
        "scenario {scenario} of {task} has no call, query or log read of its own since the last gate.passed"
    )]
    ScenarioWithoutRecords { task: TaskId, scenario: i64 },
    #[error("scenario {} of {task} has no report at {sha}", joined(scenarios))]
    UnreportedScenarios {
        task: TaskId,
        sha: CommitSha,
        scenarios: Vec<i64>,
    },
    #[error(
        "{task} has a Try run at {sha} for its last Try record already; write a new Try record or make a new commit"
    )]
    TryFinished { task: TaskId, sha: CommitSha },
    #[error("{task} is in progress: it has a task.started and no task.closed after it")]
    TaskInProgress {
        task: TaskId,
        branch: Option<Branch>,
    },
    #[error("{kind} cannot be read: {reason}")]
    UnreadableEvent { kind: &'static str, reason: String },
    #[error("{kind}: output is longer than {limit} bytes")]
    OutputTooLong { kind: &'static str, limit: usize },
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Runs(#[from] RunsError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read the tasks: {0}")]
    Database(#[from] sqlx::Error),
}

impl TasksError {
    pub(super) fn of_try_refusal(task: &TaskId, refusal: TryRefusal) -> Self {
        let task = task.clone();
        match refusal {
            TryRefusal::ScenarioWithoutRecords { scenario } => {
                Self::ScenarioWithoutRecords { task, scenario }
            }
            TryRefusal::UnreportedScenarios { sha, scenarios } => Self::UnreportedScenarios {
                task,
                sha,
                scenarios,
            },
            TryRefusal::TryFinished { sha } => Self::TryFinished { task, sha },
        }
    }
}

fn joined(scenarios: &[i64]) -> String {
    let named: Vec<String> = scenarios.iter().map(i64::to_string).collect();
    named.join(", ")
}

fn named_gaps(missing: &[GateGap], unproved: &[String]) -> String {
    let named: Vec<String> = missing
        .iter()
        .map(|gap| named_gap(*gap, unproved))
        .collect();
    named.join(", ")
}

fn named_gap(gap: GateGap, unproved: &[String]) -> String {
    if gap != GateGap::Proof || unproved.is_empty() {
        return gap.name().to_owned();
    }
    let quoted: Vec<String> = unproved
        .iter()
        .map(|behaviour| format!("{behaviour:?}"))
        .collect();
    format!("proof ({})", quoted.join(", "))
}
