mod new_run;
mod try_runtime;

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Mutex;
use tokio::time::{Instant, sleep};

use crate::accounts::{self, AccountsError, UserId};
use crate::db::Db;
use crate::events::{self, Actor, Event, EventsError};
use crate::projects::{self, Project, ProjectId, ProjectsError};
use crate::runs::{Author, CommandError, Run, RunKind, RunName, Runs, RunsError, Starter};
use crate::tasks::{
    self, NextStep, Reported, RunsOn, StepRunFailed, StepRunStarted, TaskId, TaskState, TasksError,
    TasksEvent,
};
use new_run::StepRunNeeds;

#[derive(Debug, thiserror::Error)]
pub enum StepsError {
    #[error(
        "Tenport started the run of the step {} of task {task} already; ask POST /tasks/{{task}}/next to start it again",
        step.name()
    )]
    AlreadyStarted { task: TaskId, step: NextStep },
    #[error("the project runtime is not ready: {reason}")]
    RuntimeNotReady { reason: String },
    #[error("the step {} has no run to start", step.name())]
    NoRunForStep { step: NextStep },
    #[error("the step {} needs a gate.passed, and the task has none", step.name())]
    NoGate { step: NextStep },
    #[error("the task has no base: its task.started gave none")]
    NoBase,
    #[error("no user wrote the task.started of {task}, so Tenport has no user to start its runs")]
    NoStarter { task: TaskId },
    #[error(transparent)]
    Command(#[from] CommandError),
    #[error(transparent)]
    Tasks(#[from] TasksError),
    #[error(transparent)]
    Runs(#[from] RunsError),
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(transparent)]
    Events(#[from] EventsError),
}

#[derive(Debug, Clone, Copy)]
pub struct RuntimeWait {
    pub timeout: Duration,
    pub poll: Duration,
}

#[derive(Debug, Clone)]
pub struct StepTask {
    pub project: ProjectId,
    pub task: TaskId,
    pub own_run: Option<RunName>,
}

pub struct StepRun {
    pub step: NextStep,
    pub run: Run,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum StartMode {
    Asked,
    AfterStep,
}

pub(super) struct StepStarter {
    user: UserId,
    project: Project,
    author: Author,
}

pub struct Steps {
    runs: Arc<Runs>,
    wait: RuntimeWait,
    lock: Mutex<()>,
}

pub fn tasks_that_ended_a_step(reported: &[Reported], own_run: Option<&RunName>) -> Vec<StepTask> {
    let mut ended: Vec<StepTask> = Vec::new();
    for event in reported.iter().filter(|r| r.event.ends_a_step()) {
        let (project, task) = (event.event.project(), event.event.task());
        if !ended
            .iter()
            .any(|at| at.project == *project && at.task == *task)
        {
            ended.push(StepTask {
                project: project.clone(),
                task: task.clone(),
                own_run: own_run.cloned(),
            });
        }
    }
    ended
}

impl Steps {
    pub fn new(runs: Arc<Runs>, wait: RuntimeWait) -> Self {
        Self {
            runs,
            wait,
            lock: Mutex::new(()),
        }
    }

    pub async fn start_after(self: &Arc<Self>, db: &Db, ended: &[StepTask]) {
        for at in ended {
            let first = self
                .start_next_once(db, at, StartMode::AfterStep, false)
                .await;
            match first {
                Err(StepsError::Runs(RunsError::Busy { .. })) => {
                    tokio::spawn(self.clone().start_next_when_idle(db.clone(), at.clone()));
                }
                Err(error) => {
                    tracing::warn!(task = %at.task, %error, "Tenport did not start the next step");
                }
                Ok(_) => {}
            }
        }
    }

    async fn start_next_when_idle(self: Arc<Self>, db: Db, at: StepTask) {
        if let Err(error) = self.start_next_after_step(&db, &at).await {
            tracing::warn!(task = %at.task, %error, "Tenport did not start the next step");
        }
    }

    pub async fn restart(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
    ) -> Result<Option<StepRun>, StepsError> {
        self.start_next_once(db, at, StartMode::Asked, true).await
    }

    pub async fn require_step_not_started(
        &self,
        db: &Db,
        kind: RunKind,
        at: &StepTask,
    ) -> Result<(), StepsError> {
        let state = tasks::fold_task_of_server(db, &at.project, &at.task).await?;
        let started = state
            .started_step
            .filter(|_| state.runs_on == RunsOn::Cluster);
        match started {
            Some(step) if is_run_of_step(kind, step) => Err(StepsError::AlreadyStarted {
                task: at.task.clone(),
                step,
            }),
            _ => Ok(()),
        }
    }

    pub(super) async fn start_next_after_step(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
    ) -> Result<Option<StepRun>, StepsError> {
        let deadline = Instant::now() + self.wait.timeout;
        loop {
            let last_try = Instant::now() >= deadline;
            let started = self
                .start_next_once(db, at, StartMode::AfterStep, last_try)
                .await;
            let busy = matches!(started, Err(StepsError::Runs(RunsError::Busy { .. })));
            if !busy || last_try {
                return started;
            }
            sleep(self.wait.poll).await;
        }
    }

    async fn start_next_once(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
        mode: StartMode,
        last_try: bool,
    ) -> Result<Option<StepRun>, StepsError> {
        let _one_at_a_time = self.lock.lock().await;
        let state = tasks::fold_task_of_server(db, &at.project, &at.task).await?;
        if state.runs_on != RunsOn::Cluster {
            return Ok(None);
        }
        let starter = self.starter_of(db, at).await?;
        let step = self.step_of(&state, &starter.project).await?;
        let again = mode == StartMode::Asked;
        let due = step != NextStep::None && (again || state.started_step != Some(step));
        if !due {
            return Ok(None);
        }
        match self.start_step_run(db, at, &state, &starter, step).await {
            Ok(run) => Ok(Some(StepRun { step, run })),
            Err(error) => {
                let busy = matches!(error, StepsError::Runs(RunsError::Busy { .. }));
                if !busy || (mode == StartMode::AfterStep && last_try) {
                    write_step_run_failed(db, at, step, &error).await;
                }
                Err(error)
            }
        }
    }

    async fn starter_of(&self, db: &Db, at: &StepTask) -> Result<StepStarter, StepsError> {
        let user = tasks::find_user_who_started(db, &at.project, &at.task)
            .await?
            .ok_or_else(|| StepsError::NoStarter {
                task: at.task.clone(),
            })?;
        let project = projects::require_member(db, &user, &at.project).await?;
        let found = accounts::find_user(db, &user).await?;
        let found = found.ok_or_else(|| StepsError::NoStarter {
            task: at.task.clone(),
        })?;
        let email = found.email.unwrap_or_else(|| found.github.noreply_email());
        let author = Author {
            name: found.name,
            email,
        };
        Ok(StepStarter {
            user,
            project,
            author,
        })
    }

    async fn step_of(&self, state: &TaskState, project: &Project) -> Result<NextStep, StepsError> {
        let full_checks = match state.gates.last() {
            Some(gate) => self.runs.has_full_checks_at(project, gate).await?,
            None => true,
        };
        Ok(state.next_step(full_checks))
    }

    async fn start_step_run(
        self: &Arc<Self>,
        db: &Db,
        at: &StepTask,
        state: &TaskState,
        starter: &StepStarter,
        step: NextStep,
    ) -> Result<Run, StepsError> {
        let needs = StepRunNeeds {
            at,
            state,
            author: &starter.author,
        };
        let new = new_run::of_step(step, &needs)?;
        let as_starter = Starter {
            user: &starter.user,
            own_run: at.own_run.as_ref(),
        };
        let run = self.runs.start_as(db, &as_starter, new).await?;
        write_step_run_started(db, at, step, &run).await?;
        if step == NextStep::Try {
            self.follow_runtime(db, at, starter, &run);
        }
        Ok(run)
    }
}

fn is_run_of_step(kind: RunKind, step: NextStep) -> bool {
    match kind {
        RunKind::CheckRun => step == NextStep::Check,
        RunKind::WorkerAgent => matches!(step, NextStep::Worker | NextStep::PrWorker),
        RunKind::ProjectRuntime | RunKind::TryAgent => step == NextStep::Try,
    }
}

pub(super) async fn write_step_run_started(
    db: &Db,
    at: &StepTask,
    step: NextStep,
    run: &Run,
) -> Result<(), StepsError> {
    let started = StepRunStarted {
        project: at.project.clone(),
        task: at.task.clone(),
        step,
        run: run.name.clone(),
    };
    let event = Event::Tasks(TasksEvent::StepRunStarted(started));
    events::append(db, Actor::Server, event).await?;
    Ok(())
}

pub(super) async fn write_step_run_failed(
    db: &Db,
    at: &StepTask,
    step: NextStep,
    error: &StepsError,
) {
    let failed = StepRunFailed {
        project: at.project.clone(),
        task: at.task.clone(),
        step,
        reason: error.to_string(),
    };
    let event = Event::Tasks(TasksEvent::StepRunFailed(failed));
    if let Err(error) = events::append(db, Actor::Server, event).await {
        tracing::error!(task = %at.task, %error, "cannot write step.run_failed");
    }
}
