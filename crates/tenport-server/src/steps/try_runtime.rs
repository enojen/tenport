use std::sync::Arc;

use serde_json::{Map, json};
use tokio::time::{Instant, sleep};

use super::new_run::{self, StepRunNeeds};
use super::{
    StepStarter, StepTask, Steps, StepsError, write_step_run_failed, write_step_run_started,
};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::runs::{NewRun, Run, RunName, RunPhase, RunState, RunsError, Starter};
use crate::tasks::{self, NextStep, RuntimeFailed, TasksEvent};

struct FollowedRuntime {
    db: Db,
    at: StepTask,
    user: crate::accounts::UserId,
    author: crate::runs::Author,
    runtime: RunName,
}

impl Steps {
    pub(super) fn follow_runtime(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
        starter: &StepStarter,
        runtime: &Run,
    ) {
        let followed = FollowedRuntime {
            db: db.clone(),
            at: at.clone(),
            user: starter.user.clone(),
            author: starter.author.clone(),
            runtime: runtime.name.clone(),
        };
        tokio::spawn(self.clone().start_try_agent_or_fail(followed));
    }

    async fn start_try_agent_or_fail(self: Arc<Self>, followed: FollowedRuntime) {
        let FollowedRuntime { db, at, .. } = &followed;
        if let Err(reason) = self.start_try_agent_when_ready(&followed).await {
            self.fail_runtime(&followed, &reason).await;
            if let Err(error) = self.start_next_after_runtime_failure(db, at).await {
                tracing::warn!(task = %at.task, %error, "Tenport did not start the worker step");
            }
        }
    }

    async fn start_next_after_runtime_failure(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
    ) -> Result<(), StepsError> {
        self.start_next_after_step(db, at).await.map(drop)
    }

    async fn start_try_agent_when_ready(&self, followed: &FollowedRuntime) -> Result<(), String> {
        self.wait_until_ready(followed).await?;
        self.start_try_agent(followed)
            .await
            .map_err(|error| error.to_string())
    }

    async fn wait_until_ready(&self, followed: &FollowedRuntime) -> Result<(), String> {
        let deadline = Instant::now() + self.wait.timeout;
        loop {
            let state = self
                .runs
                .find(&followed.db, &followed.user, &followed.runtime)
                .await
                .map_err(|error| error.to_string())?;
            if state.address.is_some() && state.sidecar.is_some() {
                return Ok(());
            }
            if let Some(reason) = ended_reason(&state) {
                return Err(reason);
            }
            if Instant::now() >= deadline {
                return Err("the time limit is over".to_owned());
            }
            sleep(self.wait.poll).await;
        }
    }

    async fn start_try_agent(&self, followed: &FollowedRuntime) -> Result<(), StepsError> {
        let FollowedRuntime { db, at, user, .. } = followed;
        let state = tasks::fold_task_of_server(db, &at.project, &at.task).await?;
        let needs = StepRunNeeds {
            at,
            state: &state,
            author: &followed.author,
        };
        let new = new_run::try_agent(&needs, followed.runtime.clone())?;
        let starter = Starter {
            user,
            own_run: at.own_run.as_ref(),
        };
        let deadline = Instant::now() + self.wait.timeout;
        let run = loop {
            let new = NewRun::TryAgent(new.clone());
            match self.runs.start_as(db, &starter, new).await {
                Err(RunsError::Busy { .. }) if Instant::now() < deadline => {
                    sleep(self.wait.poll).await;
                }
                started => break started?,
            }
        };
        write_step_run_started(db, at, NextStep::Try, &run).await
    }

    async fn fail_runtime(&self, followed: &FollowedRuntime, reason: &str) {
        let FollowedRuntime {
            db,
            at,
            user,
            runtime,
            ..
        } = followed;
        let error = StepsError::RuntimeNotReady {
            reason: reason.to_owned(),
        };
        write_step_run_failed(db, at, NextStep::Try, &error).await;
        if let Err(error) = write_runtime_failed(db, at, reason).await {
            tracing::error!(task = %at.task, %error, "cannot write runtime.failed");
        }
        if let Err(error) = self.runs.stop(db, user, runtime).await {
            tracing::error!(%runtime, %error, "cannot remove the project runtime");
        }
    }
}

fn ended_reason(state: &RunState) -> Option<String> {
    if !matches!(state.phase, RunPhase::Failed | RunPhase::Succeeded) {
        return None;
    }
    let phase = format!("{:?}", state.phase);
    Some(match &state.reason {
        Some(reason) => format!("its run is {phase}: {reason}"),
        None => format!("its run is {phase}"),
    })
}

async fn write_runtime_failed(db: &Db, at: &StepTask, reason: &str) -> Result<(), StepsError> {
    let state = tasks::fold_task_of_server(db, &at.project, &at.task).await?;
    let mut fields = Map::new();
    fields.insert("reason".to_owned(), json!(reason));
    let failed = RuntimeFailed {
        project: at.project.clone(),
        task: at.task.clone(),
        sha: state.gates.last().cloned(),
        fields,
    };
    let event = Event::Tasks(TasksEvent::RuntimeFailed(failed));
    events::append(db, Actor::Server, event).await?;
    Ok(())
}
