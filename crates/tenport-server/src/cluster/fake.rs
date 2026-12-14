use std::collections::BTreeMap;
use std::pin::Pin;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use futures::FutureExt;
use futures::future::{BoxFuture, ready};
use futures::io::{AsyncRead, AsyncReadExt, BufReader, Cursor};
use k8s_openapi::api::batch::v1::Job;
use k8s_openapi::api::networking::v1::NetworkPolicy;

use super::Cluster;
use super::model::{
    ClusterError, CreatedJob, JobName, JobPhase, JobState, JobUid, LogReader, PodName, PodState,
    ProjectRuntimeObjects, ProjectRuntimeState, SecretName, StatefulSetRef,
};

const FAKE_NAMESPACE: &str = "tenbox";

type SecretData = BTreeMap<String, String>;

#[derive(Default)]
pub struct FakeCluster {
    jobs: Mutex<BTreeMap<JobName, FakeJob>>,
    project_runtimes: Mutex<BTreeMap<PodName, FakeProjectRuntime>>,
    secrets: Mutex<BTreeMap<SecretName, SecretData>>,
    secret_owners: Mutex<BTreeMap<SecretName, CreatedJob>>,
    job_network_policies: Mutex<Vec<(NetworkPolicy, CreatedJob)>>,
    scales: Mutex<BTreeMap<StatefulSetRef, u32>>,
    scale_writes: Mutex<Vec<u32>>,
    scale_broken: Mutex<bool>,
    create_time: Duration,
}

struct FakeJob {
    job: Job,
    phase: JobPhase,
    failed_reason: Option<String>,
    pod: Option<FakePod>,
}

struct FakeProjectRuntime {
    objects: ProjectRuntimeObjects,
    phase: JobPhase,
    ready: bool,
    reason: Option<String>,
}

struct FakePod {
    state: PodState,
    log: String,
}

impl FakeCluster {
    pub fn with_create_time(create_time: Duration) -> Self {
        Self {
            create_time,
            ..Self::default()
        }
    }

    pub fn jobs(&self) -> Vec<Job> {
        lock(&self.jobs)
            .values()
            .map(|fake| fake.job.clone())
            .collect()
    }

    pub fn job(&self, job: &JobName) -> Option<Job> {
        lock(&self.jobs).get(job).map(|fake| fake.job.clone())
    }

    pub fn has_job(&self, job: &JobName) -> bool {
        lock(&self.jobs).contains_key(job)
    }

    pub fn set_phase(&self, job: &JobName, phase: JobPhase) {
        if let Some(fake) = lock(&self.jobs).get_mut(job) {
            fake.phase = phase;
        }
    }

    pub fn fail(&self, job: &JobName, reason: &str) {
        if let Some(fake) = lock(&self.jobs).get_mut(job) {
            fake.phase = JobPhase::Failed;
            fake.failed_reason = Some(reason.to_owned());
        }
    }

    pub fn set_pod(&self, job: &JobName, state: PodState, log: &str) {
        if let Some(fake) = lock(&self.jobs).get_mut(job) {
            fake.pod = Some(FakePod {
                state,
                log: log.to_owned(),
            });
        }
    }

    pub fn project_runtime(&self, pod: &PodName) -> Option<ProjectRuntimeObjects> {
        lock(&self.project_runtimes)
            .get(pod)
            .map(|fake| fake.objects.clone())
    }

    pub fn project_runtimes(&self) -> Vec<ProjectRuntimeObjects> {
        lock(&self.project_runtimes)
            .values()
            .map(|fake| fake.objects.clone())
            .collect()
    }

    pub fn set_project_runtime_ready(&self, pod: &PodName) {
        if let Some(fake) = lock(&self.project_runtimes).get_mut(pod) {
            fake.ready = true;
        }
    }

    pub fn end_project_runtime(&self, pod: &PodName, phase: JobPhase, reason: Option<&str>) {
        if let Some(fake) = lock(&self.project_runtimes).get_mut(pod) {
            fake.phase = phase;
            fake.ready = false;
            fake.reason = reason.map(str::to_owned);
        }
    }

    pub fn job_network_policies(&self) -> Vec<(NetworkPolicy, CreatedJob)> {
        lock(&self.job_network_policies).clone()
    }

    pub fn secret(&self, name: &SecretName) -> Option<SecretData> {
        lock(&self.secrets).get(name).cloned()
    }

    pub fn secret_owner(&self, name: &SecretName) -> Option<CreatedJob> {
        lock(&self.secret_owners).get(name).cloned()
    }

    pub fn set_scale(&self, statefulset: &StatefulSetRef, replicas: u32) {
        lock(&self.scales).insert(statefulset.clone(), replicas);
    }

    pub fn scale_of(&self, statefulset: &StatefulSetRef) -> Option<u32> {
        lock(&self.scales).get(statefulset).copied()
    }

    pub fn scale_writes(&self) -> Vec<u32> {
        lock(&self.scale_writes).clone()
    }

    pub fn break_scale(&self) {
        *lock(&self.scale_broken) = true;
    }

    pub fn uid_of(job: &JobName) -> JobUid {
        JobUid::new(format!("uid-of-{}", job.as_str()))
    }
}

impl FakeCluster {
    fn working_scale(&self, statefulset: &StatefulSetRef) -> Result<u32, ClusterError> {
        if *lock(&self.scale_broken) {
            return Err(ClusterError::NoStatefulSet(statefulset.clone()));
        }
        lock(&self.scales)
            .get(statefulset)
            .copied()
            .ok_or_else(|| ClusterError::NoStatefulSet(statefulset.clone()))
    }
}

impl Cluster for FakeCluster {
    fn create_job(&self, job: Job) -> BoxFuture<'_, Result<CreatedJob, ClusterError>> {
        async move {
            tokio::time::sleep(self.create_time).await;
            let name = JobName::new(job.metadata.name.clone().ok_or(ClusterError::NoName)?);
            let mut jobs = lock(&self.jobs);
            if jobs.contains_key(&name) {
                return Err(ClusterError::Exists(name));
            }
            let fake = FakeJob {
                job,
                phase: JobPhase::Running,
                failed_reason: None,
                pod: None,
            };
            jobs.insert(name.clone(), fake);
            Ok(CreatedJob {
                uid: Self::uid_of(&name),
                name,
            })
        }
        .boxed()
    }

    fn list_jobs<'a>(
        &'a self,
        labels: &'a [(&'a str, &'a str)],
    ) -> BoxFuture<'a, Result<Vec<JobState>, ClusterError>> {
        let states = lock(&self.jobs)
            .iter()
            .map(|(name, fake)| job_state(name, fake))
            .filter(|state| {
                labels
                    .iter()
                    .all(|(key, value)| state.labels.get(*key).map(String::as_str) == Some(*value))
            })
            .collect();
        ready(Ok(states)).boxed()
    }

    fn find_job<'a>(
        &'a self,
        job: &'a JobName,
    ) -> BoxFuture<'a, Result<Option<JobState>, ClusterError>> {
        let state = lock(&self.jobs).get(job).map(|fake| job_state(job, fake));
        ready(Ok(state)).boxed()
    }

    fn find_pod<'a>(
        &'a self,
        job: &'a JobName,
    ) -> BoxFuture<'a, Result<Option<PodState>, ClusterError>> {
        let pod = lock(&self.jobs)
            .get(job)
            .and_then(|fake| fake.pod.as_ref())
            .map(|pod| pod.state.clone());
        ready(Ok(pod)).boxed()
    }

    fn read_log<'a>(
        &'a self,
        pod: &'a PodName,
        follow: bool,
    ) -> BoxFuture<'a, Result<LogReader, ClusterError>> {
        let found = lock(&self.jobs).values().find_map(|fake| {
            let found = fake.pod.as_ref().filter(|found| found.state.name == *pod)?;
            Some((fake.phase, found.log.clone()))
        });
        let reader = found
            .map(|(phase, log)| log_reader(log, follow && phase == JobPhase::Running))
            .ok_or_else(|| ClusterError::NoPod(pod.clone()));
        ready(reader).boxed()
    }

    fn delete_job<'a>(&'a self, job: &'a JobName) -> BoxFuture<'a, Result<(), ClusterError>> {
        lock(&self.jobs).remove(job);
        ready(Ok(())).boxed()
    }

    fn create_project_runtime(
        &self,
        objects: ProjectRuntimeObjects,
    ) -> BoxFuture<'_, Result<PodName, ClusterError>> {
        let created = objects
            .pod
            .metadata
            .name
            .clone()
            .map(PodName::new)
            .ok_or(ClusterError::NoName)
            .and_then(|name| {
                let mut runtimes = lock(&self.project_runtimes);
                if runtimes.contains_key(&name) {
                    return Err(ClusterError::PodExists(name));
                }
                let fake = FakeProjectRuntime {
                    objects,
                    phase: JobPhase::Running,
                    ready: false,
                    reason: None,
                };
                runtimes.insert(name.clone(), fake);
                Ok(name)
            });
        ready(created).boxed()
    }

    fn find_project_runtime<'a>(
        &'a self,
        pod: &'a PodName,
    ) -> BoxFuture<'a, Result<Option<ProjectRuntimeState>, ClusterError>> {
        let state = lock(&self.project_runtimes)
            .get(pod)
            .map(|fake| ProjectRuntimeState {
                name: pod.clone(),
                phase: fake.phase,
                ready: fake.ready,
                reason: fake.reason.clone(),
                host: format!("{}.{FAKE_NAMESPACE}.svc.cluster.local", pod.as_str()),
            });
        ready(Ok(state)).boxed()
    }

    fn delete_project_runtime<'a>(
        &'a self,
        pod: &'a PodName,
    ) -> BoxFuture<'a, Result<(), ClusterError>> {
        lock(&self.project_runtimes).remove(pod);
        ready(Ok(())).boxed()
    }

    fn write_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), ClusterError>> {
        lock(&self.secrets)
            .entry(secret.clone())
            .or_default()
            .insert(key.to_owned(), value.to_owned());
        ready(Ok(())).boxed()
    }

    fn read_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
    ) -> BoxFuture<'a, Result<Option<String>, ClusterError>> {
        let value = lock(&self.secrets)
            .get(secret)
            .and_then(|data| data.get(key).cloned());
        ready(Ok(value)).boxed()
    }

    fn delete_secret_key<'a>(
        &'a self,
        secret: &'a SecretName,
        key: &'a str,
    ) -> BoxFuture<'a, Result<bool, ClusterError>> {
        let deleted = lock(&self.secrets)
            .get_mut(secret)
            .is_some_and(|data| data.remove(key).is_some());
        ready(Ok(deleted)).boxed()
    }

    fn read_scale<'a>(
        &'a self,
        statefulset: &'a StatefulSetRef,
    ) -> BoxFuture<'a, Result<u32, ClusterError>> {
        let scale = self.working_scale(statefulset);
        ready(scale).boxed()
    }

    fn write_scale<'a>(
        &'a self,
        statefulset: &'a StatefulSetRef,
        replicas: u32,
    ) -> BoxFuture<'a, Result<(), ClusterError>> {
        let written = self.working_scale(statefulset).map(|_| {
            lock(&self.scales).insert(statefulset.clone(), replicas);
            lock(&self.scale_writes).push(replicas);
        });
        ready(written).boxed()
    }

    fn create_job_network_policy<'a>(
        &'a self,
        policy: NetworkPolicy,
        owner: &'a CreatedJob,
    ) -> BoxFuture<'a, Result<(), ClusterError>> {
        lock(&self.job_network_policies).push((policy, owner.clone()));
        ready(Ok(())).boxed()
    }

    fn create_job_secret<'a>(
        &'a self,
        secret: &'a SecretName,
        owner: &'a CreatedJob,
        key: &'a str,
        value: &'a str,
    ) -> BoxFuture<'a, Result<(), ClusterError>> {
        async move {
            self.write_secret_key(secret, key, value).await?;
            lock(&self.secret_owners).insert(secret.clone(), owner.clone());
            Ok(())
        }
        .boxed()
    }
}

fn log_reader(log: String, still_running: bool) -> LogReader {
    let written = Cursor::new(log.into_bytes());
    if still_running {
        return Box::pin(BufReader::new(written.chain(StillRunning)));
    }
    Box::pin(written)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

struct StillRunning;

impl AsyncRead for StillRunning {
    fn poll_read(
        self: Pin<&mut Self>,
        _context: &mut Context<'_>,
        _buffer: &mut [u8],
    ) -> Poll<std::io::Result<usize>> {
        Poll::Pending
    }
}

fn job_state(name: &JobName, fake: &FakeJob) -> JobState {
    JobState {
        name: name.clone(),
        uid: FakeCluster::uid_of(name),
        labels: fake.job.metadata.labels.clone().unwrap_or_default(),
        phase: fake.phase,
        failed_reason: fake.failed_reason.clone(),
    }
}

#[cfg(test)]
mod tests;
