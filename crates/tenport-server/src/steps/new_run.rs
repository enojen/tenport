use super::{StepTask, StepsError};
use crate::runs::{Author, ClassName, Command, NewCheckRun, NewRun, NewWorkerAgent};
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
        NextStep::Try | NextStep::None => Err(StepsError::NoRunForStep { step }),
    }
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
        build_image: false,
        author: Some(needs.author.clone()),
    })
}
