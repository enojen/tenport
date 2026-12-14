use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use k8s_openapi::api::batch::v1::Job;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use time::OffsetDateTime;

use super::compose::{BackingService, Healthcheck};
use super::manifest::Manifest;
use super::model::{ClassName, RunKind};
use super::try_agent::ReadyRuntime;
use super::{NewCheckRun, NewProjectRuntime, NewTryAgent, NewWorkerAgent, ProjectRuntimeImages};
use crate::agents::AgentId;
use crate::cluster::{KIND_LABEL, MANAGED_BY_LABEL, MANAGER};
use crate::projects::Project;
use crate::tasks::TaskId;

const GITHUB: &str = "https://github.com";
const LABEL_VALUE_MAX: usize = 63;
const JOB_FILE: &str = "job.yaml";
const CHECK_RUN_FILE: &str = "check-run.yaml";
pub(super) const NO_ENV: &str = "{}";
const CLASSES_FILE: &str = "classes.yaml";
const APP_LABEL: &str = "app";
const LABEL_POINTERS: [&str; 2] = ["/metadata/labels", "/spec/template/metadata/labels"];
const POD_SPEC_POINTER: &str = "/spec/template/spec";
pub(super) const INIT_CONTAINERS: &str = "initContainers";
pub(super) const CONTAINERS: &str = "containers";
pub(super) const NAME_KEY: &str = "name";
const BACKING_SERVICE_CPU_REQUEST: &str = "100m";
const BACKING_SERVICE_MEMORY_REQUEST: &str = "128Mi";
const BACKING_SERVICE_MEMORY_LIMIT: &str = "512Mi";

#[derive(Debug, Clone)]
pub struct RunTemplate {
    pub dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateFields {
    pub name: String,
    pub task: String,
    pub run: String,
    pub project: String,
    pub project_id: String,
    pub agent_id: String,
    pub repo: String,
    pub base: String,
    pub git_name: String,
    pub git_email: String,
    pub image: String,
    pub command: String,
    pub cmd: String,
    pub env: BTreeMap<String, String>,
    pub class: ClassName,
    pub setup: String,
    pub sha: String,
    pub checks: String,
    pub build_image: String,
    pub sidecar_image: String,
    pub project_port: String,
    pub address: String,
    pub sidecar: String,
    pub prompt: String,
}

#[derive(Debug, thiserror::Error)]
pub enum TemplateError {
    #[error("cannot read {}: {source}", path.display())]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("{} is not what Tenport reads there: {detail}", path.display())]
    Invalid { path: PathBuf, detail: String },
    #[error("{} has no class {class}", path.display())]
    NoClass { path: PathBuf, class: ClassName },
    #[error("the service {service} of compose.yaml has the name of a container of the pod")]
    BackingServiceNameTaken { service: String },
    #[error("try.database of tenbox.yaml names the service {service}, which compose.yaml has not")]
    TryDatabaseServiceUnknown { service: String },
    #[error("try.database of tenbox.yaml has the path {path}: use the absolute path of a file")]
    TryDatabasePathUnusable { path: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Resources {
    cpu: String,
    memory: String,
}

impl RunTemplate {
    pub async fn job(&self, fields: &TemplateFields) -> Result<Job, TemplateError> {
        let resources = self.resources(&fields.class).await?;
        let pairs = placeholders(fields, &resources, &box_env(fields));
        let path = self.dir.join(JOB_FILE);
        let mut job = fill(read_yaml::<Value>(&path).await?, &pairs);
        mark_managed(&mut job, RunKind::WorkerAgent);
        serde_json::from_value(job).map_err(|error| invalid(&path, error))
    }

    pub async fn check_run_job(
        &self,
        fields: &TemplateFields,
        backing_services: &[BackingService],
    ) -> Result<Job, TemplateError> {
        let resources = self.resources(&fields.class).await?;
        let pairs = placeholders(fields, &resources, NO_ENV);
        let path = self.dir.join(CHECK_RUN_FILE);
        let mut job = fill(read_yaml::<Value>(&path).await?, &pairs);
        add_backing_services(&mut job, backing_services)?;
        mark_managed(&mut job, RunKind::CheckRun);
        serde_json::from_value(job).map_err(|error| invalid(&path, error))
    }

    pub(super) async fn resources(&self, class: &ClassName) -> Result<Resources, TemplateError> {
        let path = self.dir.join(CLASSES_FILE);
        let mut classes: BTreeMap<String, Resources> = read_yaml(&path).await?;
        classes
            .remove(class.as_str())
            .ok_or_else(|| TemplateError::NoClass {
                path,
                class: class.clone(),
            })
    }
}

async fn read_yaml<T: DeserializeOwned>(path: &Path) -> Result<T, TemplateError> {
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|source| TemplateError::Read {
            path: path.to_owned(),
            source,
        })?;
    serde_saphyr::from_str(&text).map_err(|error| invalid(path, error))
}

pub(super) fn invalid(path: &Path, error: impl std::fmt::Display) -> TemplateError {
    TemplateError::Invalid {
        path: path.to_owned(),
        detail: error.to_string(),
    }
}

fn box_env(fields: &TemplateFields) -> String {
    Value::from(Map::from_iter(
        fields
            .env
            .iter()
            .map(|(k, v)| (k.clone(), Value::from(v.clone()))),
    ))
    .to_string()
}

pub(super) fn placeholders(
    fields: &TemplateFields,
    resources: &Resources,
    env: &str,
) -> Vec<(&'static str, String)> {
    vec![
        ("__NAME__", fields.name.clone()),
        ("__TASK__", fields.task.clone()),
        ("__RUN__", fields.run.clone()),
        ("__PROJECT__", fields.project.clone()),
        ("__PROJECT_ID__", fields.project_id.clone()),
        ("__AGENT_ID__", fields.agent_id.clone()),
        ("__REPO__", fields.repo.clone()),
        ("__BASE__", fields.base.clone()),
        ("__GIT_NAME__", fields.git_name.clone()),
        ("__GIT_EMAIL__", fields.git_email.clone()),
        ("__IMAGE__", fields.image.clone()),
        ("__COMMAND__", fields.command.clone()),
        ("__CMD__", fields.cmd.clone()),
        ("__ENV__", env.to_owned()),
        ("__CLASS__", fields.class.as_str().to_owned()),
        ("__CPU__", resources.cpu.clone()),
        ("__MEMORY__", resources.memory.clone()),
        ("__SETUP__", fields.setup.clone()),
        ("__SHA__", fields.sha.clone()),
        ("__CHECKS__", fields.checks.clone()),
        ("__BUILD_IMAGE__", fields.build_image.clone()),
        ("__SIDECAR_IMAGE__", fields.sidecar_image.clone()),
        ("__PROJECT_PORT__", fields.project_port.clone()),
        ("__ADDRESS__", fields.address.clone()),
        ("__SIDECAR__", fields.sidecar.clone()),
        ("__PROMPT__", fields.prompt.clone()),
    ]
}

pub(super) fn fill(value: Value, pairs: &[(&str, String)]) -> Value {
    match value {
        Value::String(text) => Value::String(fill_text(text, pairs)),
        Value::Array(items) => {
            Value::Array(items.into_iter().map(|item| fill(item, pairs)).collect())
        }
        Value::Object(map) => {
            Value::Object(map.into_iter().map(|(k, v)| (k, fill(v, pairs))).collect())
        }
        other => other,
    }
}

fn fill_text(text: String, pairs: &[(&str, String)]) -> String {
    pairs
        .iter()
        .fold(text, |out, (field, value)| out.replace(field, value))
}

fn add_backing_services(
    job: &mut Value,
    backing_services: &[BackingService],
) -> Result<(), TemplateError> {
    match job
        .pointer_mut(POD_SPEC_POINTER)
        .and_then(Value::as_object_mut)
    {
        Some(pod) => add_backing_services_to_pod(pod, backing_services),
        None => Ok(()),
    }
}

pub(super) fn add_backing_services_to_pod(
    pod: &mut Map<String, Value>,
    backing_services: &[BackingService],
) -> Result<(), TemplateError> {
    let taken = container_names(pod);
    if let Some(service) = backing_services
        .iter()
        .find(|service| taken.contains(&service.name))
    {
        return Err(TemplateError::BackingServiceNameTaken {
            service: service.name.clone(),
        });
    }
    let sidecars = backing_services.iter().map(backing_service_sidecar);
    replace_by_name(pod, INIT_CONTAINERS, sidecars.collect());
    Ok(())
}

pub(super) fn container_names(pod: &Map<String, Value>) -> Vec<String> {
    [INIT_CONTAINERS, CONTAINERS]
        .iter()
        .filter_map(|key| pod.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(|container| container.get(NAME_KEY).and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

pub(super) fn backing_service_sidecar(service: &BackingService) -> Map<String, Value> {
    let env: Vec<Value> = service
        .environment
        .iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    let ports: Vec<Value> = service
        .ports
        .iter()
        .map(|port| json!({ "containerPort": port }))
        .collect();
    let mut sidecar = Map::new();
    sidecar.insert(NAME_KEY.to_owned(), json!(service.name));
    sidecar.insert("image".to_owned(), json!(service.image));
    sidecar.insert("restartPolicy".to_owned(), json!("Always"));
    sidecar.insert("env".to_owned(), Value::Array(env));
    sidecar.insert("ports".to_owned(), Value::Array(ports));
    sidecar.insert(
        "resources".to_owned(),
        json!({
            "requests": {
                "cpu": BACKING_SERVICE_CPU_REQUEST,
                "memory": BACKING_SERVICE_MEMORY_REQUEST
            },
            "limits": { "memory": BACKING_SERVICE_MEMORY_LIMIT }
        }),
    );
    if let Some(healthcheck) = &service.healthcheck {
        sidecar.insert("startupProbe".to_owned(), startup_probe(healthcheck));
    }
    sidecar
}

pub(super) fn startup_probe(healthcheck: &Healthcheck) -> Value {
    json!({
        "exec": { "command": healthcheck.command },
        "periodSeconds": healthcheck.interval_seconds,
        "timeoutSeconds": healthcheck.timeout_seconds,
        "failureThreshold": healthcheck.retries
    })
}

fn replace_by_name(pod: &mut Map<String, Value>, key: &str, added: Vec<Map<String, Value>>) {
    let names: Vec<Value> = added
        .iter()
        .filter_map(|entry| entry.get(NAME_KEY).cloned())
        .collect();
    let list = pod.entry(key).or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(items) = list {
        items.retain(|item| item.get(NAME_KEY).is_none_or(|name| !names.contains(name)));
        items.extend(added.into_iter().map(Value::Object));
    }
}

pub(super) fn mark_managed(job: &mut Value, kind: RunKind) {
    for pointer in LABEL_POINTERS {
        if let Some(labels) = job.pointer_mut(pointer).and_then(Value::as_object_mut) {
            labels.remove(APP_LABEL);
            labels.insert(MANAGED_BY_LABEL.to_owned(), Value::from(MANAGER));
            labels.insert(KIND_LABEL.to_owned(), Value::from(kind.as_str()));
        }
    }
}

pub fn fields(
    project: &Project,
    new: &NewWorkerAgent,
    agent: &AgentId,
    image: &str,
    now: OffsetDateTime,
) -> TemplateFields {
    TemplateFields {
        agent_id: agent.to_string(),
        base: new.base.as_str().to_owned(),
        git_name: new.author.name.as_str().to_owned(),
        git_email: new.author.email.to_string(),
        command: new.command.name().as_str().to_owned(),
        cmd: new.command.shell_line(),
        env: new.env.clone(),
        setup: new.setup.clone(),
        ..common_fields(project, &new.task, &new.class, image, now)
    }
}

pub fn check_run_fields(
    project: &Project,
    new: &NewCheckRun,
    manifest: &Manifest,
    image: &str,
    now: OffsetDateTime,
) -> TemplateFields {
    TemplateFields {
        setup: manifest.setup.clone(),
        sha: new.sha.as_str().to_owned(),
        checks: manifest.full_checks_text(),
        build_image: if new.build_image { "yes" } else { "no" }.to_owned(),
        git_name: new
            .author
            .as_ref()
            .map(|author| author.name.as_str().to_owned())
            .unwrap_or_default(),
        git_email: new
            .author
            .as_ref()
            .map(|author| author.email.to_string())
            .unwrap_or_default(),
        ..common_fields(project, &new.task, &new.class, image, now)
    }
}

pub fn project_runtime_fields(
    project: &Project,
    new: &NewProjectRuntime,
    runtime: &ProjectRuntimeImages,
    project_port: u16,
    now: OffsetDateTime,
) -> TemplateFields {
    let image = format!(
        "{}/{}:{}",
        runtime.registry,
        project_label(project),
        new.sha.as_str()
    );
    TemplateFields {
        sha: new.sha.as_str().to_owned(),
        sidecar_image: runtime.sidecar.clone(),
        project_port: project_port.to_string(),
        ..common_fields(project, &new.task, &new.class, &image, now)
    }
}

pub fn try_agent_fields(
    project: &Project,
    new: &NewTryAgent,
    runtime: &ReadyRuntime,
    agent: &AgentId,
    image: &str,
    now: OffsetDateTime,
) -> TemplateFields {
    TemplateFields {
        agent_id: agent.to_string(),
        sha: new.sha.as_str().to_owned(),
        address: runtime.address.clone(),
        sidecar: runtime.sidecar.clone(),
        prompt: new.prompt.clone(),
        ..common_fields(project, &new.task, &new.class, image, now)
    }
}

fn common_fields(
    project: &Project,
    task: &TaskId,
    class: &ClassName,
    image: &str,
    now: OffsetDateTime,
) -> TemplateFields {
    TemplateFields {
        name: kube_name(task),
        task: task.to_string(),
        run: run_stamp(now),
        project: project_label(project),
        project_id: project.id.to_string(),
        agent_id: String::new(),
        repo: format!("{GITHUB}/{}.git", project.repo.as_str()),
        base: String::new(),
        git_name: String::new(),
        git_email: String::new(),
        image: image.to_owned(),
        command: String::new(),
        cmd: String::new(),
        env: BTreeMap::new(),
        class: class.clone(),
        setup: String::new(),
        sha: String::new(),
        checks: String::new(),
        build_image: String::new(),
        sidecar_image: String::new(),
        project_port: String::new(),
        address: String::new(),
        sidecar: String::new(),
        prompt: String::new(),
    }
}

fn project_label(project: &Project) -> String {
    let mut value = String::new();
    for char in project.name.as_str().chars() {
        if is_label_char(char) {
            value.push(char);
        } else if !value.ends_with('-') {
            value.push('-');
        }
    }
    let value: String = value.chars().take(LABEL_VALUE_MAX).collect();
    let value = value.trim_matches(|char: char| !char.is_ascii_alphanumeric());
    if value.is_empty() {
        project.id.to_string()
    } else {
        value.to_owned()
    }
}

fn is_label_char(char: char) -> bool {
    char.is_ascii_alphanumeric() || matches!(char, '-' | '_' | '.')
}

fn kube_name(task: &TaskId) -> String {
    task.to_string().to_lowercase().replace('_', "-")
}

fn run_stamp(now: OffsetDateTime) -> String {
    format!(
        "{:02}{:02}-{:02}{:02}{:02}",
        u8::from(now.month()),
        now.day(),
        now.hour(),
        now.minute(),
        now.second()
    )
}

#[cfg(test)]
mod tests;
