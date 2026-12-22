use super::{StepTask, StepsError};
use crate::runs::{Author, ClassName, Command, NewCheckRun, NewProjectRuntime, NewRun};
use crate::runs::{NewTryAgent, NewWorkerAgent, RunName};
use crate::tasks::{CommitSha, NextStep, TaskState};
use std::collections::BTreeMap;

pub struct StepRunNeeds<'a> {
    pub at: &'a StepTask,
    pub state: &'a TaskState,
    pub author: &'a Author,
}

pub fn of_step(step: NextStep, needs: &StepRunNeeds<'_>) -> Result<NewRun, StepsError> {
    match step {
        NextStep::Worker | NextStep::PrWorker => worker_agent(needs).map(NewRun::WorkerAgent),
        NextStep::Check => check_run(needs).map(NewRun::CheckRun),
        NextStep::Try => project_runtime(needs).map(NewRun::ProjectRuntime),
        NextStep::None => Err(StepsError::NoRunForStep { step }),
    }
}

pub fn try_agent(needs: &StepRunNeeds<'_>, runtime: RunName) -> Result<NewTryAgent, StepsError> {
    Ok(NewTryAgent {
        project: needs.at.project.clone(),
        task: needs.at.task.clone(),
        class: ClassName::of_try_agent(),
        sha: gate_of(needs, NextStep::Try)?,
        runtime,
        prompt: try_prompt(needs),
        agent: None,
    })
}

fn try_prompt(needs: &StepRunNeeds<'_>) -> String {
    let task = &needs.at.task;
    format!("Try the running project of task {task}. Run `tenbox try show {task}` first.")
}

fn gate_of(needs: &StepRunNeeds<'_>, step: NextStep) -> Result<CommitSha, StepsError> {
    needs
        .state
        .step_sha(step)
        .cloned()
        .ok_or(StepsError::NoGate { step })
}

fn worker_agent(needs: &StepRunNeeds<'_>) -> Result<NewWorkerAgent, StepsError> {
    let task = &needs.at.task;
    let words = vec!["tenbox".to_owned(), "start".to_owned(), task.to_string()];
    Ok(NewWorkerAgent {
        project: needs.at.project.clone(),
        task: task.clone(),
        command: Command::parse(words, task)?,
        base: needs.state.base.clone().ok_or(StepsError::NoBase)?,
        class: ClassName::of_worker_agent(),
        env: BTreeMap::new(),
        setup: String::new(),
        author: needs.author.clone(),
        agent: None,
    })
}

fn check_run(needs: &StepRunNeeds<'_>) -> Result<NewCheckRun, StepsError> {
    Ok(NewCheckRun {
        project: needs.at.project.clone(),
        task: needs.at.task.clone(),
        class: ClassName::of_check_run(),
        sha: gate_of(needs, NextStep::Check)?,
        build_image: needs.state.has_try_scenarios(),
        author: Some(needs.author.clone()),
    })
}

fn project_runtime(needs: &StepRunNeeds<'_>) -> Result<NewProjectRuntime, StepsError> {
    Ok(NewProjectRuntime {
        project: needs.at.project.clone(),
        task: needs.at.task.clone(),
        class: ClassName::of_project_runtime(),
        sha: gate_of(needs, NextStep::Try)?,
    })
}
