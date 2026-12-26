mod buildkit;
mod command;
mod compose;
mod finish;
mod job;
mod manifest;
mod model;
mod project_runtime;
mod run_token;
mod runtime;
mod store;
mod try_agent;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use sqlx::SqliteConnection;
use time::OffsetDateTime;
use tokio::sync::{Mutex, MutexGuard};

use crate::accounts::{Email, Token, UserId};
use crate::agents::{self, AgentId, AgentsError};
use crate::pull_requests::{PullRequests, PullRequestsError};
use crate::run_credentials::{RUN_PLACEHOLDER_KEY, RunCredentials, run_placeholder_secret};
use futures::future::try_join_all;
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::networking::v1::NetworkPolicy;
use run_token::CreatedRun;

use crate::cluster::{
    Cluster, ClusterError, CreatedJob, JobName, JobState, LogReader, PROJECT_ID_LABEL, PodState,
    TASK_LABEL,
};
use crate::db::Db;
use crate::events::{self, Actor, ApplyError, Event, EventsError, Stamp};
use crate::name::Name;
use crate::projects::{self, Project, ProjectId, ProjectsError};
use crate::tasks::{CommitSha, TaskId};

use compose::ComposeFile;
use manifest::Manifest;

pub use buildkit::Buildkit;
pub use command::{Command, CommandError, CommandName, command_rules};
pub use compose::ComposeError;
pub use job::{RunTemplate, TemplateError};
pub use manifest::ManifestError;
pub use model::{
    Branch, BranchError, ClassName, ClassNameError, Finish, FinishedPhase, Run, RunCaller,
    RunFinished, RunKind, RunName, RunNameError, RunPhase, RunStarted, RunState, RunTokenAdded,
    RunsEvent,
};
pub use try_agent::TryAgentObjects;

const MANIFEST_FILE: &str = "tenbox.yaml";
const COMPOSE_FILE: &str = "compose.yaml";

#[derive(Debug, thiserror::Error)]
pub enum RunsError {
    #[error("Tenport does not know the run {run}")]
    NotFound { run: RunName },
    #[error("the box container of the run {run} has not started{}", reason_text(.reason))]
    NotStarted {
        run: RunName,
        reason: Option<String>,
    },
    #[error("cannot read the log of the box: {0}")]
    Log(String),
    #[error("the run {run} has no log: its Job is gone")]
    JobGone { run: RunName },
    #[error("the run token of {run} reaches only the events and the runs of its own task")]
    NotOwnTask { run: RunName },
    #[error("the run {run} is not a project runtime: a run token reaches only those")]
    NotProjectRuntime { run: RunName },
    #[error("the project runtime {run} belongs to another task than the try agent")]
    RuntimeOfOtherTask { run: RunName },
    #[error("the project runtime {run} is not ready: a try agent needs a ready project runtime")]
    RuntimeNotReady { run: RunName },
    #[error("Tenport has no {name} set, so it cannot start a project runtime")]
    NotConfigured { name: &'static str },
    #[error("task {task} still runs on the cluster: {}; wait until it ends", jobs.join(", "))]
    Busy { task: TaskId, jobs: Vec<String> },
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    #[error(transparent)]
    Compose(#[from] ComposeError),
    #[error(transparent)]
    PullRequests(Box<PullRequestsError>),
    #[error(transparent)]
    Template(#[from] TemplateError),
    #[error(transparent)]
    Cluster(#[from] ClusterError),
    #[error(transparent)]
    Projects(#[from] ProjectsError),
    #[error(transparent)]
    Agents(#[from] AgentsError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error(transparent)]
    Db(#[from] sqlx::Error),
}

fn reason_text(reason: &Option<String>) -> String {
    reason
        .as_ref()
        .map(|reason| format!(": {reason}"))
        .unwrap_or_default()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub name: Name,
    pub email: Email,
}

#[derive(Debug, Clone)]
pub enum NewRun {
    WorkerAgent(NewWorkerAgent),
    CheckRun(NewCheckRun),
    ProjectRuntime(NewProjectRuntime),
    TryAgent(NewTryAgent),
}

impl NewRun {
    pub fn project(&self) -> &ProjectId {
        match self {
            Self::WorkerAgent(new) => &new.project,
            Self::CheckRun(new) => &new.project,
            Self::ProjectRuntime(new) => &new.project,
            Self::TryAgent(new) => &new.project,
        }
    }

    pub fn task(&self) -> &TaskId {
        match self {
            Self::WorkerAgent(new) => &new.task,
            Self::CheckRun(new) => &new.task,
            Self::ProjectRuntime(new) => &new.task,
            Self::TryAgent(new) => &new.task,
        }
    }
}

#[derive(Debug, Clone)]
pub struct NewCheckRun {
    pub project: ProjectId,
    pub task: TaskId,
    pub class: ClassName,
    pub sha: CommitSha,
    pub build_image: bool,
    pub author: Option<Author>,
}

#[derive(Debug, Clone)]
pub struct NewProjectRuntime {
    pub project: ProjectId,
    pub task: TaskId,
    pub class: ClassName,
    pub sha: CommitSha,
}

#[derive(Debug, Clone)]
pub struct NewTryAgent {
    pub project: ProjectId,
    pub task: TaskId,
    pub class: ClassName,
    pub sha: CommitSha,
    pub runtime: RunName,
    pub prompt: String,
    pub agent: Option<AgentId>,
}

#[derive(Debug, Clone, Default)]
pub struct ProjectRuntimeSettings {
    pub registry: Option<String>,
    pub sidecar_image: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ProjectRuntimeImages {
    pub registry: String,
    pub sidecar: String,
}

#[derive(Debug, Clone)]
pub struct NewWorkerAgent {
    pub project: ProjectId,
    pub task: TaskId,
    pub command: Command,
    pub base: Branch,
    pub class: ClassName,
    pub env: BTreeMap<String, String>,
    pub setup: String,
    pub author: Author,
    pub agent: Option<AgentId>,
}

pub struct Starter<'a> {
    pub user: &'a UserId,
    pub own_run: Option<&'a RunName>,
}

struct Start<'a> {
    project: &'a Project,
    task: &'a TaskId,
    own_run: Option<&'a RunName>,
    job: Job,
    network_policy: Option<NetworkPolicy>,
}

struct Launch {
    job: Job,
    network_policy: Option<NetworkPolicy>,
    kind: RunKind,
    command: Option<CommandName>,
    class: ClassName,
    agent: Option<AgentId>,
    build_image: bool,
}

pub struct Runs {
    cluster: Arc<dyn Cluster>,
    template: RunTemplate,
    box_image: String,
    run_credentials: Arc<RunCredentials>,
    pull_requests: Arc<PullRequests>,
    buildkit: Buildkit,
    project_runtime: ProjectRuntimeSettings,
    start_lock: Mutex<()>,
}

impl Runs {
    pub fn new(
        cluster: Arc<dyn Cluster>,
        template: RunTemplate,
        box_image: String,
        run_credentials: Arc<RunCredentials>,
        pull_requests: Arc<PullRequests>,
        buildkit: Buildkit,
        project_runtime: ProjectRuntimeSettings,
    ) -> Self {
        Self {
            cluster,
            template,
            box_image,
            run_credentials,
            pull_requests,
            buildkit,
            project_runtime,
            start_lock: Mutex::new(()),
        }
    }

    pub async fn start(&self, db: &Db, user: &UserId, new: NewRun) -> Result<Run, RunsError> {
        let starter = Starter {
            user,
            own_run: None,
        };
        self.start_as(db, &starter, new).await
    }

    pub async fn start_next(
        &self,
        db: &Db,
        caller: &RunCaller,
        new: NewRun,
    ) -> Result<Run, RunsError> {
        caller.require_task(new.project(), new.task())?;
        let starter = Starter {
            user: &caller.user,
            own_run: Some(&caller.run),
        };
        self.start_as(db, &starter, new).await
    }

    pub async fn start_as(
        &self,
        db: &Db,
        starter: &Starter<'_>,
        new: NewRun,
    ) -> Result<Run, RunsError> {
        let project = projects::require_member(db, starter.user, new.project()).await?;
        let task = new.task().clone();
        let launch = match new {
            NewRun::WorkerAgent(new) => {
                self.launch_worker_agent(db, starter.user, &project, new)
                    .await?
            }
            NewRun::CheckRun(new) => self.launch_check_run(&project, new).await?,
            NewRun::TryAgent(new) => {
                self.launch_try_agent(db, starter.user, &project, new)
                    .await?
            }
            NewRun::ProjectRuntime(new) => {
                return self
                    .start_project_runtime(db, starter.user, &project, new)
                    .await;
            }
        };
        let start = Start {
            project: &project,
            task: &task,
            own_run: starter.own_run,
            job: launch.job,
            network_policy: launch.network_policy,
        };
        let created = self.create_job_when_idle(start).await?;
        let started = RunStarted {
            project: project.id.clone(),
            task: task.clone(),
            run: created.name.clone(),
            kind: launch.kind,
            command: launch.command,
            class: launch.class,
            agent: launch.agent,
            build_image: launch.build_image,
        };
        let token_added = RunTokenAdded {
            project: project.id,
            task,
            run: created.name.clone(),
            user: starter.user.clone(),
            hash: created.token.hash(),
        };
        let events = vec![
            Event::Runs(RunsEvent::RunStarted(started)),
            Event::Runs(RunsEvent::RunTokenAdded(token_added)),
        ];
        let actor = Actor::User(starter.user.clone());
        if let Err(error) = events::append_all(db, actor, events).await {
            self.cluster
                .delete_job(&JobName::from(&created.name))
                .await?;
            return Err(error.into());
        }
        if launch.build_image {
            self.scale_up_buildkit_for_check_run().await;
        }
        find_run(db, &created.name).await
    }

    async fn launch_worker_agent(
        &self,
        db: &Db,
        user: &UserId,
        project: &Project,
        new: NewWorkerAgent,
    ) -> Result<Launch, RunsError> {
        let agent = agents::named_or_default(db, user, new.agent.as_ref()).await?;
        let fields = job::fields(
            project,
            &new,
            &agent,
            &self.box_image,
            OffsetDateTime::now_utc(),
        );
        let job = self.template.job(&fields).await?;
        Ok(Launch {
            job,
            network_policy: None,
            kind: RunKind::WorkerAgent,
            command: Some(new.command.name()),
            class: new.class,
            agent: Some(agent),
            build_image: false,
        })
    }

    async fn launch_check_run(
        &self,
        project: &Project,
        new: NewCheckRun,
    ) -> Result<Launch, RunsError> {
        let manifest = self.read_manifest(project, &new.sha).await?;
        let fields = job::check_run_fields(
            project,
            &new,
            &manifest,
            &self.box_image,
            OffsetDateTime::now_utc(),
        );
        let compose = self.read_compose(project, &new.sha).await?;
        let job = self
            .template
            .check_run_job(&fields, &compose.backing_services)
            .await?;
        Ok(Launch {
            job,
            network_policy: None,
            kind: RunKind::CheckRun,
            command: None,
            class: new.class,
            agent: None,
            build_image: new.build_image,
        })
    }

    async fn read_manifest(
        &self,
        project: &Project,
        sha: &CommitSha,
    ) -> Result<Manifest, RunsError> {
        let text = self
            .pull_requests
            .read_text_file(project, MANIFEST_FILE, sha)
            .await
            .map_err(|error| RunsError::PullRequests(Box::new(error)))?;
        let text = text.ok_or_else(|| ManifestError::Missing { sha: sha.clone() })?;
        Ok(Manifest::parse(&text)?)
    }

    pub async fn has_full_checks_at(
        &self,
        project: &Project,
        sha: &CommitSha,
    ) -> Result<bool, RunsError> {
        match self.read_manifest(project, sha).await {
            Ok(_) => Ok(true),
            Err(RunsError::Manifest(ManifestError::NoFullTier)) => Ok(false),
            Err(error) => Err(error),
        }
    }

    async fn read_compose(
        &self,
        project: &Project,
        sha: &CommitSha,
    ) -> Result<ComposeFile, RunsError> {
        let text = self
            .pull_requests
            .read_text_file(project, COMPOSE_FILE, sha)
            .await
            .map_err(|error| RunsError::PullRequests(Box::new(error)))?;
        match text {
            Some(text) => Ok(ComposeFile::parse(&text)?),
            None => Ok(ComposeFile::default()),
        }
    }

    async fn create_job_when_idle(&self, start: Start<'_>) -> Result<CreatedRun, RunsError> {
        let _idle = self
            .lock_idle_task(start.project, start.task, start.own_run)
            .await?;
        let created = self.cluster.create_job(start.job).await?;
        let token = Token::random_for_run();
        if let Err(error) = self
            .write_run_objects(&created, &token, start.network_policy)
            .await
        {
            self.cluster.delete_job(&created.name).await?;
            return Err(error);
        }
        Ok(CreatedRun {
            name: RunName::from(created.name),
            token,
        })
    }

    async fn write_run_objects(
        &self,
        job: &CreatedJob,
        token: &Token,
        network_policy: Option<NetworkPolicy>,
    ) -> Result<(), RunsError> {
        self.write_run_placeholder_secret(job).await?;
        self.write_run_token_secret(job, token).await?;
        if let Some(policy) = network_policy {
            self.cluster.create_job_network_policy(policy, job).await?;
        }
        Ok(())
    }

    async fn write_run_placeholder_secret(&self, job: &CreatedJob) -> Result<(), RunsError> {
        let placeholder = self.run_credentials.placeholder(&job.uid);
        let secret = run_placeholder_secret(&job.name);
        self.cluster
            .create_job_secret(&secret, job, RUN_PLACEHOLDER_KEY, &placeholder)
            .await?;
        Ok(())
    }

    pub async fn list_of_task(
        &self,
        db: &Db,
        user: &UserId,
        project: &ProjectId,
        task: &TaskId,
        after: Option<&RunName>,
        limit: i64,
    ) -> Result<Vec<RunState>, RunsError> {
        projects::require_member(db, user, project).await?;
        let runs = list_runs_of_task(db, project, task, after, limit).await?;
        let jobs = self.list_jobs_of_task(project, task).await?;
        let states = runs.into_iter().map(|run| {
            let job = find_job_in(&jobs, &run);
            self.state_of_run_in(db, run, job)
        });
        try_join_all(states).await
    }

    pub async fn find(
        &self,
        db: &Db,
        user: &UserId,
        name: &RunName,
    ) -> Result<RunState, RunsError> {
        let run = find_run_for_member(db, user, name).await?;
        self.state_of_run(db, run).await
    }

    async fn state_of_run(&self, db: &Db, run: Run) -> Result<RunState, RunsError> {
        if run.kind == RunKind::ProjectRuntime {
            return self.project_runtime_state(db, run).await;
        }
        let job = self.find_job(&run).await?;
        self.run_state(db, run, job.as_ref()).await
    }

    async fn state_of_run_in(
        &self,
        db: &Db,
        run: Run,
        job: Option<&JobState>,
    ) -> Result<RunState, RunsError> {
        if run.kind == RunKind::ProjectRuntime {
            return self.project_runtime_state(db, run).await;
        }
        self.run_state(db, run, job).await
    }

    pub async fn open_log(
        &self,
        db: &Db,
        user: &UserId,
        name: &RunName,
        follow: bool,
    ) -> Result<LogReader, RunsError> {
        let run = find_run_for_member(db, user, name).await?;
        let pod = self.find_started_pod(&run).await?;
        match self.cluster.read_log(&pod.name, follow).await {
            Err(ClusterError::NoPod(_)) => Err(RunsError::JobGone { run: run.name }),
            other => Ok(other?),
        }
    }

    pub async fn stop(&self, db: &Db, user: &UserId, name: &RunName) -> Result<(), RunsError> {
        let run = find_run_for_member(db, user, name).await?;
        self.stop_found(db, run).await
    }

    async fn stop_found(&self, db: &Db, run: Run) -> Result<(), RunsError> {
        if run.kind == RunKind::ProjectRuntime {
            return self.stop_project_runtime(db, run).await;
        }
        let job = self.find_job(&run).await?;
        let running = job.as_ref().is_some_and(JobState::is_running);
        if !running {
            self.run_state(db, run.clone(), job.as_ref()).await?;
        }
        self.cluster.delete_job(&JobName::from(&run.name)).await?;
        if running && run.finished.is_none() {
            self.finish(db, run, Finish::stopped()).await?;
        }
        Ok(())
    }

    async fn find_started_pod(&self, run: &Run) -> Result<PodState, RunsError> {
        let Some(job) = self.find_job(run).await? else {
            return Err(RunsError::JobGone {
                run: run.name.clone(),
            });
        };
        match self.cluster.find_pod(&job.name).await? {
            Some(pod) if pod.started => Ok(pod),
            pod => Err(RunsError::NotStarted {
                run: run.name.clone(),
                reason: pod.and_then(|pod| pod.box_reason),
            }),
        }
    }

    async fn find_job(&self, run: &Run) -> Result<Option<JobState>, RunsError> {
        let job = JobName::from(&run.name);
        Ok(self.cluster.find_job(&job).await?)
    }

    async fn list_jobs_of_task(
        &self,
        project: &ProjectId,
        task: &TaskId,
    ) -> Result<Vec<JobState>, RunsError> {
        let labels = [
            (PROJECT_ID_LABEL, project.as_str()),
            (TASK_LABEL, task.as_str()),
        ];
        Ok(self.cluster.list_jobs(&labels).await?)
    }

    pub async fn lock_idle_task(
        &self,
        project: &Project,
        task: &TaskId,
        own_run: Option<&RunName>,
    ) -> Result<MutexGuard<'_, ()>, RunsError> {
        // Careful: two limits of this lock.
        // 1. One lock for all tasks: starts of different tasks also wait for each other.
        //    A start holds it for one Job list and one Job create, so this is fine while
        //    starts are rare. If many starts come at once, use a lock per task, and keep
        //    the map of locks from growing without end.
        // 2. It works only with one Tenport replica: the lock lives in one process.
        //    With two replicas the race comes back. Before that, move the check to a
        //    place both replicas share: a fixed Job name per task (Kubernetes answers
        //    409 to the second create), or a row in the database.
        let idle = self.start_lock.lock().await;
        self.require_idle(project, task, own_run).await?;
        Ok(idle)
    }

    async fn require_idle(
        &self,
        project: &Project,
        task: &TaskId,
        own_run: Option<&RunName>,
    ) -> Result<(), RunsError> {
        let jobs = self.list_jobs_of_task(&project.id, task).await?;
        let running: Vec<String> = jobs
            .into_iter()
            .filter(|job| job.is_running())
            .filter(|job| own_run.is_none_or(|own| job.name.as_str() != own.as_str()))
            .map(|job| job.name.as_str().to_owned())
            .collect();
        if running.is_empty() {
            Ok(())
        } else {
            Err(RunsError::Busy {
                task: task.clone(),
                jobs: running,
            })
        }
    }
}

pub async fn list_last_worker_agents_ended_since(
    db: &Db,
    since: OffsetDateTime,
) -> Result<Vec<Run>, RunsError> {
    Ok(store::list_last_worker_agents_ended_since(db, since, model::STOPPED).await?)
}

async fn find_run_for_member(db: &Db, user: &UserId, name: &RunName) -> Result<Run, RunsError> {
    let run = find_run(db, name).await?;
    projects::require_member(db, user, &run.project).await?;
    Ok(run)
}

async fn find_run(db: &Db, name: &RunName) -> Result<Run, RunsError> {
    store::find_run(db, name)
        .await?
        .ok_or_else(|| RunsError::NotFound { run: name.clone() })
}

async fn list_runs_of_task(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
    after: Option<&RunName>,
    limit: i64,
) -> Result<Vec<Run>, RunsError> {
    Ok(store::list_runs_of_task(db, project, task, after, limit).await?)
}

fn find_job_in<'a>(jobs: &'a [JobState], run: &Run) -> Option<&'a JobState> {
    jobs.iter()
        .find(|job| job.name.as_str() == run.name.as_str())
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &RunsEvent,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    match event {
        RunsEvent::RunStarted(started) => store::insert_run(conn, started, stamp).await?,
        RunsEvent::RunTokenAdded(added) => store::insert_run_token(conn, added, stamp).await?,
        RunsEvent::RunFinished(finished) => {
            if !store::update_run_finish(conn, finished, stamp).await? {
                return Err(ApplyError::Refused(
                    "the run has finished already, or Tenport does not know it".to_owned(),
                ));
            }
        }
    }
    Ok(())
}
