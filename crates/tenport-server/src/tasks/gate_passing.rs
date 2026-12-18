use super::error::TasksError;
use super::model::{GatePassed, TaskId, TasksEvent};
use super::reading::fold_task;
use super::recording::CHECKING_AND_WRITING;
use super::state::{GateGap, TaskState, WorktreeHead};
use crate::accounts::UserId;
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::projects::ProjectId;

pub async fn pass_gate(
    db: &Db,
    sender: GateSender<'_>,
    project: &ProjectId,
    task: &TaskId,
    worktree: &WorktreeHead,
) -> Result<PassedGate, TasksError> {
    let checking_and_writing = CHECKING_AND_WRITING.lock().await;
    let state = fold_task(db, sender.user, project, task).await?;
    let gaps = state.gate_gaps(worktree);
    let (warnings, missing): (Vec<GateGap>, Vec<GateGap>) =
        gaps.into_iter().partition(|gap| gap.is_warning());
    if !missing.is_empty() {
        return Err(TasksError::GateRefused {
            task: task.clone(),
            missing,
            unproved: state.unproved_behaviours(),
        });
    }
    let passed = GatePassed {
        project: project.clone(),
        task: task.clone(),
        sha: Some(worktree.head.clone()),
        fields: serde_json::Map::new(),
    };
    let event = Event::Tasks(TasksEvent::GatePassed(passed));
    events::append(db, sender.actor, event).await?;
    drop(checking_and_writing);
    let state = fold_task(db, sender.user, project, task).await?;
    Ok(PassedGate { warnings, state })
}

pub struct GateSender<'a> {
    pub user: &'a UserId,
    pub actor: Actor,
}

pub struct PassedGate {
    pub warnings: Vec<GateGap>,
    pub state: TaskState,
}
