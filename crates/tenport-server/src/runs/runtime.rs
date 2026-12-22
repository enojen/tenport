use time::OffsetDateTime;

use super::manifest::TryDatabase;
use super::model::{Finish, FinishedPhase, Run, RunCaller, RunKind, RunName};
use super::model::{RunPhase, RunStarted, RunState, RunsEvent};
use super::project_runtime::ProjectRuntimePlan;
use super::{
    MANIFEST_FILE, NewProjectRuntime, ProjectRuntimeImages, Runs, RunsError, find_run, job, store,
};
use crate::accounts::UserId;
use crate::cluster::{JobPhase, PodName, ProjectRuntimeState};
use crate::db::Db;
use crate::events::{self, Actor, Event};
use crate::projects::Project;
use crate::tasks::CommitSha;

const PROXY_PORT: u16 = 7700;
const SIDECAR_PORT: u16 = 7701;
const REGISTRY_NAME: &str = "TENPORT_REGISTRY";
const SIDECAR_IMAGE_NAME: &str = "TENPORT_TRY_SIDECAR_IMAGE";

impl Runs {
    pub(super) async fn start_project_runtime(
        &self,
        db: &Db,
        user: &UserId,
        project: &Project,
        new: NewProjectRuntime,
    ) -> Result<Run, RunsError> {
        let images = self.project_runtime_images()?;
        let compose = self.read_compose(project, &new.sha).await?;
        let project_service = compose.project_service()?;
        let database = self.read_try_database(project, &new.sha).await?;
        let port = project_service.ports.first().copied().unwrap_or_default();
        let fields =
            job::project_runtime_fields(project, &new, &images, port, OffsetDateTime::now_utc());
        let plan = ProjectRuntimePlan {
            project: &project_service,
            backing_services: &compose.backing_services,
            service_names: compose.service_names(),
            database: database.as_ref(),
        };
        let objects = self.template.project_runtime(&fields, &plan).await?;
        let pod = self.cluster.create_project_runtime(objects).await?;
        let started = RunStarted {
            project: project.id.clone(),
            task: new.task,
            run: RunName::from(pod.clone()),
            kind: RunKind::ProjectRuntime,
            command: None,
            class: new.class,
            agent: None,
            build_image: false,
        };
        let event = Event::Runs(RunsEvent::RunStarted(started));
        if let Err(error) = events::append(db, Actor::User(user.clone()), event).await {
            self.cluster.delete_project_runtime(&pod).await?;
            return Err(error.into());
        }
        let started = find_run(db, &RunName::from(pod)).await?;
        self.stop_earlier_project_runtimes(db, &started).await?;
        Ok(started)
    }

    async fn stop_earlier_project_runtimes(&self, db: &Db, started: &Run) -> Result<(), RunsError> {
        let unfinished = store::list_unfinished_runs(db).await?;
        let earlier = unfinished.into_iter().filter(|run| {
            run.kind == RunKind::ProjectRuntime
                && run.project == started.project
                && run.task == started.task
                && run.name != started.name
        });
        for run in earlier {
            self.stop_project_runtime(db, run).await?;
        }
        Ok(())
    }

    fn project_runtime_images(&self) -> Result<ProjectRuntimeImages, RunsError> {
        let settings = &self.project_runtime;
        let registry = settings.registry.clone().ok_or(RunsError::NotConfigured {
            name: REGISTRY_NAME,
        })?;
        let sidecar = settings
            .sidecar_image
            .clone()
            .ok_or(RunsError::NotConfigured {
                name: SIDECAR_IMAGE_NAME,
            })?;
        Ok(ProjectRuntimeImages { registry, sidecar })
    }

    async fn read_try_database(
        &self,
        project: &Project,
        sha: &CommitSha,
    ) -> Result<Option<TryDatabase>, RunsError> {
        let text = self
            .pull_requests
            .read_text_file(project, MANIFEST_FILE, sha)
            .await
            .map_err(|error| RunsError::PullRequests(Box::new(error)))?;
        match text {
            Some(text) => Ok(TryDatabase::parse(&text)?),
            None => Ok(None),
        }
    }

    pub(super) async fn project_runtime_state(
        &self,
        db: &Db,
        run: Run,
    ) -> Result<RunState, RunsError> {
        if let Some(finish) = run.finished.clone() {
            return Ok(super::finish::finished_state(run, finish));
        }
        let pod = PodName::from(&run.name);
        let Some(found) = self.cluster.find_project_runtime(&pod).await? else {
            return self.finish(db, run, Finish::unknown()).await;
        };
        if found.phase == JobPhase::Running {
            return Ok(running_runtime_state(run, found));
        }
        self.cluster.delete_project_runtime(&pod).await?;
        let finish = ended_finish(&found);
        self.finish(db, run, finish).await
    }

    pub(super) async fn stop_project_runtime(&self, db: &Db, run: Run) -> Result<(), RunsError> {
        self.cluster
            .delete_project_runtime(&PodName::from(&run.name))
            .await?;
        if run.finished.is_none() {
            let removed_on_request = Finish {
                phase: FinishedPhase::Succeeded,
                ..Finish::stopped()
            };
            self.finish(db, run, removed_on_request).await?;
        }
        Ok(())
    }

    pub async fn find_as_run(
        &self,
        db: &Db,
        caller: &RunCaller,
        name: &RunName,
    ) -> Result<RunState, RunsError> {
        let run = require_own_project_runtime(db, caller, name).await?;
        self.project_runtime_state(db, run).await
    }

    pub async fn stop_as_run(
        &self,
        db: &Db,
        caller: &RunCaller,
        name: &RunName,
    ) -> Result<(), RunsError> {
        let run = require_own_project_runtime(db, caller, name).await?;
        self.stop_project_runtime(db, run).await
    }
}

async fn require_own_project_runtime(
    db: &Db,
    caller: &RunCaller,
    name: &RunName,
) -> Result<Run, RunsError> {
    let run = find_run(db, name).await?;
    caller.require_task(&run.project, &run.task)?;
    if run.kind != RunKind::ProjectRuntime {
        return Err(RunsError::NotProjectRuntime { run: run.name });
    }
    Ok(run)
}

fn running_runtime_state(run: Run, found: ProjectRuntimeState) -> RunState {
    let url = |port: u16| found.ready.then(|| format!("http://{}:{port}", found.host));
    RunState {
        phase: RunPhase::Running,
        reason: found.reason.clone(),
        exit_code: None,
        oom_kill: None,
        output: None,
        address: url(PROXY_PORT),
        sidecar: url(SIDECAR_PORT),
        run,
    }
}

fn ended_finish(found: &ProjectRuntimeState) -> Finish {
    let phase = match found.phase {
        JobPhase::Succeeded => FinishedPhase::Succeeded,
        _ => FinishedPhase::Failed,
    };
    Finish {
        phase,
        reason: found.reason.clone(),
        exit_code: None,
        oom_kill: None,
        output: None,
    }
}
