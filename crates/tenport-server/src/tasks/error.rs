use super::model::TaskId;
use super::state::GateGap;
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
