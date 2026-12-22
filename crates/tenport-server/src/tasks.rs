mod applying;
mod check_outcomes;
mod error;
mod gate_passing;
mod model;
mod readable_events;
mod reading;
mod recording;
mod review_messages;
mod state;
mod store;
mod try_rules;

#[cfg(test)]
mod tests;

pub(crate) use applying::apply;
pub use error::TasksError;
pub use gate_passing::{GateSender, PassedGate, pass_gate};
pub use model::{
    CheckFinished, CheckTier, CommitSha, CommitStatusWritten, GatePassed, LastChecks, PrOpened,
    Reported, RunsOn, RuntimeFailed, StartedTask, StepRunFailed, StepRunStarted, TaskClosed,
    TaskCreated, TaskDeleted, TaskId, TaskIdError, TaskStarted, TasksEvent,
};
pub use reading::{
    find_last_checks, find_task, find_user_who_started, fold_task, fold_task_of_server,
    list_events, worktree_of,
};
pub use recording::{
    Recorded, close_of_issue, delete_task, record_created, record_events, record_events_of_run,
};
pub use state::{
    Card, Finding, GateGap, Intent, LastCheck, NewWord, NextStep, OpenCard, Proof, Review,
    ReviewItem, RuntimeFailure, ScenarioReport, SinceGate, TaskState, TryFailure, TryRecord,
    TryRun, WorktreeHead,
};
pub use try_rules::TryRefusal;
