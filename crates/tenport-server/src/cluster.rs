mod fake;
mod kube_api;
mod model;

use futures::future::BoxFuture;
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::networking::v1::NetworkPolicy;

pub use fake::FakeCluster;
pub use kube_api::KubeCluster;
pub use model::{
    ClusterError, CreatedJob, JobName, JobPhase, JobState, JobUid, LogReader, PodName, PodState,
    ProjectRuntimeObjects, ProjectRuntimeState, SecretName, StatefulSetRef,
};

pub const MANAGED_BY_LABEL: &str = "app.kubernetes.io/managed-by";
pub const MANAGER: &str = "tenport";
pub const PROJECT_ID_LABEL: &str = "project-id";
pub const TASK_LABEL: &str = "task";
pub const KIND_LABEL: &str = "kind";
pub const TENPORT_JOB_LABELS: &[(&str, &str)] = &[(MANAGED_BY_LABEL, MANAGER)];
pub const BOX_CONTAINER: &str = "box";

pub trait Cluster: Send + Sync {
    fn create_job(&self, job: Job) -> BoxFuture<'_, Result<CreatedJob, ClusterError>>;
    fn list_jobs<'a>(
        &'a self,
        labels: &'a [(&'a str, &'a str)],
    ) -> BoxFuture<'a, Result<Vec<JobState>, ClusterError>>;
    fn find_job<'a>(
        &'a self,
        job: &'a JobName,
    ) -> BoxFuture<'a, Result<Option<JobState>, ClusterError>>;
    fn find_pod<'a>(
        &'a self,
        job: &'a JobName,
    ) -> BoxFuture<'a, Result<Option<PodState>, ClusterError>>;
    fn read_log<'a>(
        &'a self,
        pod: &'a PodName,
        follow: bool,
    ) -> BoxFuture<'a, Result<LogReader, ClusterError>>;
    fn delete_job<'a>(&'a self, job: &'a JobName) -> BoxFuture<'a, Result<(), ClusterError>>;
    fn create_project_runtime(
        &self,
        objects: ProjectRuntimeObjects,
    ) -> BoxFuture<'_, Result<PodName, ClusterError>>;
    fn find_project_runtime<'a>(
        &'a self,
        pod: &'a PodName,
    ) -> BoxFuture<'a, Result<Option<ProjectRuntimeState>, ClusterError>>;
    fn delete_project_runtime<'a>(
        &'a self,
        pod: &'a PodName,
    ) -> BoxFuture<'a, Result<(), ClusterError>>;
    fn write_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), ClusterError>>;
    fn read_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, ClusterError>>;
    fn delete_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
    ) -> BoxFuture<'a, Result<bool, ClusterError>>;
    fn read_scale<'a>(
        &'a self,
        statefulset: &'a StatefulSetRef,
    ) -> BoxFuture<'a, Result<u32, ClusterError>>;
    fn write_scale<'a>(
        &'a self,
        statefulset: &'a StatefulSetRef,
        replicas: u32,
    ) -> BoxFuture<'a, Result<(), ClusterError>>;
    fn create_job_network_policy<'a>(
        &'a self,
        policy: NetworkPolicy,
        owner: &'a CreatedJob,
    ) -> BoxFuture<'a, Result<(), ClusterError>>;
    fn create_job_secret<'a>(
        &'a self,
        secret: &'a SecretName,
        owner: &'a CreatedJob,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), ClusterError>>;
}
