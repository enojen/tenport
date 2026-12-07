use super::model::{RunCaller, RunName};
use super::{Runs, RunsError, store};
use crate::accounts::Token;
use crate::cluster::{CreatedJob, JobName, JobState, SecretName};
use crate::db::Db;
use crate::projects::ProjectId;
use crate::tasks::TaskId;

const RUN_TOKEN_KEY: &str = "token";

pub(super) struct CreatedRun {
    pub name: RunName,
    pub token: Token,
}

pub(super) fn run_token_secret(job: &JobName) -> SecretName {
    SecretName::new(format!("{}-token", job.as_str()))
}

impl Runs {
    pub(super) async fn write_run_token_secret(
        &self,
        job: &CreatedJob,
        token: &Token,
    ) -> Result<(), RunsError> {
        let secret = run_token_secret(&job.name);
        self.cluster
            .create_job_secret(&secret, job, RUN_TOKEN_KEY, token.expose())
            .await?;
        Ok(())
    }

    pub async fn authenticate_run(
        &self,
        db: &Db,
        token: &Token,
    ) -> Result<Option<RunCaller>, RunsError> {
        let Some(caller) =
            store::find_unfinished_run_caller_by_token_hash(db, &token.hash()).await?
        else {
            return Ok(None);
        };
        let job = self.cluster.find_job(&JobName::from(&caller.run)).await?;
        Ok(job.filter(JobState::is_running).map(|_| caller))
    }
}

impl RunCaller {
    pub fn require_task(&self, project: &ProjectId, task: &TaskId) -> Result<(), RunsError> {
        if self.project == *project && self.task == *task {
            return Ok(());
        }
        Err(RunsError::NotOwnTask {
            run: self.run.clone(),
        })
    }
}
