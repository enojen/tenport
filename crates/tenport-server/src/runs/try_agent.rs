use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::networking::v1::NetworkPolicy;
use serde_json::Value;
use time::OffsetDateTime;

use super::job::{
    NO_ENV, RunTemplate, TemplateError, TemplateFields, fill, invalid, mark_managed, placeholders,
};
use super::model::{Run, RunKind, RunState};
use super::project_runtime::{NETWORK_POLICY_KIND, from_value, read_documents, take_of_kind};
use super::{Launch, NewTryAgent, Runs, RunsError, find_run, job};
use crate::accounts::UserId;
use crate::agents;
use crate::db::Db;
use crate::projects::Project;

const TRY_AGENT_FILE: &str = "try-agent.yaml";
const JOB_KIND: &str = "Job";

pub struct TryAgentObjects {
    pub job: Job,
    pub network_policy: NetworkPolicy,
}

impl RunTemplate {
    pub async fn try_agent_objects(
        &self,
        fields: &TemplateFields,
    ) -> Result<TryAgentObjects, TemplateError> {
        let resources = self.resources(&fields.class).await?;
        let pairs = placeholders(fields, &resources, NO_ENV);
        let path = self.dir.join(TRY_AGENT_FILE);
        let documents = read_documents(&path).await?;
        let mut documents: Vec<Value> = documents
            .into_iter()
            .map(|document| fill(document, &pairs))
            .collect();
        let mut job = take_of_kind(&mut documents, JOB_KIND, &path)?;
        mark_managed(&mut job, RunKind::TryAgent);
        let network_policy = take_of_kind(&mut documents, NETWORK_POLICY_KIND, &path)?;
        Ok(TryAgentObjects {
            job: from_value(job, &path).map_err(|error| invalid(&path, error))?,
            network_policy: from_value(network_policy, &path)?,
        })
    }
}

impl Runs {
    pub(super) async fn launch_try_agent(
        &self,
        db: &Db,
        user: &UserId,
        project: &Project,
        new: NewTryAgent,
    ) -> Result<Launch, RunsError> {
        let runtime = self.require_ready_runtime(db, project, &new).await?;
        let agent = agents::named_or_default(db, user, new.agent.as_ref()).await?;
        let fields = job::try_agent_fields(
            project,
            &new,
            &runtime,
            &agent,
            &self.box_image,
            OffsetDateTime::now_utc(),
        );
        let objects = self.template.try_agent_objects(&fields).await?;
        Ok(Launch {
            job: objects.job,
            network_policy: Some(objects.network_policy),
            kind: RunKind::TryAgent,
            command: None,
            class: new.class,
            agent: Some(agent),
            build_image: false,
        })
    }

    async fn require_ready_runtime(
        &self,
        db: &Db,
        project: &Project,
        new: &NewTryAgent,
    ) -> Result<ReadyRuntime, RunsError> {
        let run = find_run(db, &new.runtime).await?;
        require_runtime_of_task(&run, project, new)?;
        let state = self.project_runtime_state(db, run).await?;
        ready_runtime(state)
    }
}

pub(super) struct ReadyRuntime {
    pub address: String,
    pub sidecar: String,
}

fn require_runtime_of_task(
    run: &Run,
    project: &Project,
    new: &NewTryAgent,
) -> Result<(), RunsError> {
    if run.project != project.id || run.task != new.task {
        return Err(RunsError::RuntimeOfOtherTask {
            run: run.name.clone(),
        });
    }
    if run.kind != RunKind::ProjectRuntime {
        return Err(RunsError::RuntimeNotReady {
            run: run.name.clone(),
        });
    }
    Ok(())
}

fn ready_runtime(state: RunState) -> Result<ReadyRuntime, RunsError> {
    match (state.address, state.sidecar) {
        (Some(address), Some(sidecar)) => Ok(ReadyRuntime { address, sidecar }),
        _ => Err(RunsError::RuntimeNotReady {
            run: state.run.name,
        }),
    }
}
