use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use k8s_openapi::api::batch::v1::Job;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use time::OffsetDateTime;

use super::compose::{BackingService, Healthcheck};
use super::manifest::Manifest;
use super::model::{ClassName, RunKind, ServiceName};
use super::{NewCheckRun, NewWorkerAgent};
use crate::agents::AgentId;
use crate::cluster::{BOX_CONTAINER, KIND_LABEL, MANAGED_BY_LABEL, MANAGER};
use crate::projects::Project;
use crate::task_archives::TaskArchiveUrls;
use crate::tasks::TaskId;

const GITHUB: &str = "https://github.com";
const LABEL_VALUE_MAX: usize = 63;
const JOB_FILE: &str = "job.yaml";
const CHECK_RUN_FILE: &str = "check-run.yaml";
const NO_ENV: &str = "{}";
const CLASSES_FILE: &str = "classes.yaml";
const SERVICE_EXTENSION: &str = "yaml";
const APP_LABEL: &str = "app";
const LABEL_POINTERS: [&str; 2] = ["/metadata/labels", "/spec/template/metadata/labels"];
const POD_SPEC_POINTER: &str = "/spec/template/spec";
const INIT_CONTAINERS: &str = "initContainers";
const CONTAINERS: &str = "containers";
const VOLUMES: &str = "volumes";
const NAME_KEY: &str = "name";
const BACKING_SERVICE_CPU_REQUEST: &str = "100m";
const BACKING_SERVICE_MEMORY_REQUEST: &str = "128Mi";
const BACKING_SERVICE_MEMORY_LIMIT: &str = "512Mi";

#[derive(Debug, Clone)]
pub struct RunTemplate {
    pub dir: PathBuf,
    pub services_dir: PathBuf,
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
    pub archive_get: String,
    pub archive_put: String,
    pub setup: String,
    pub sha: String,
    pub checks: String,
    pub build_image: String,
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
    #[error("there is no service {service}")]
    NoService { service: ServiceName },
    #[error("the service {service} of compose.yaml has the name of a container of the pod")]
    BackingServiceNameTaken { service: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Resources {
    cpu: String,
    memory: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServicePatch {
    spec: ServiceJobSpec,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceJobSpec {
    template: ServicePod,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServicePod {
    spec: ServicePodSpec,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct ServicePodSpec {
    #[serde(default)]
    init_containers: Vec<Map<String, Value>>,
    #[serde(default)]
    containers: Vec<ServiceBox>,
    #[serde(default)]
    volumes: Vec<Map<String, Value>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ServiceBox {
    name: String,
    env: Vec<EnvValue>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EnvValue {
    name: String,
    value: String,
}

impl RunTemplate {
    pub async fn job(
        &self,
        fields: &TemplateFields,
        services: &[ServiceName],
    ) -> Result<Job, TemplateError> {
        let resources = self.resources(&fields.class).await?;
        let mut patches = Vec::with_capacity(services.len());
        for service in services {
            patches.push(self.service(service).await?);
        }
        let pairs = placeholders(fields, &resources, &box_env(fields, &patches));
        let path = self.dir.join(JOB_FILE);
        let mut job = fill(read_yaml::<Value>(&path).await?, &pairs);
        add_services(&mut job, patches);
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

    async fn resources(&self, class: &ClassName) -> Result<Resources, TemplateError> {
        let path = self.dir.join(CLASSES_FILE);
        let mut classes: BTreeMap<String, Resources> = read_yaml(&path).await?;
        classes
            .remove(class.as_str())
            .ok_or_else(|| TemplateError::NoClass {
                path,
                class: class.clone(),
            })
    }

    async fn service(&self, service: &ServiceName) -> Result<ServicePodSpec, TemplateError> {
        let path = self
            .services_dir
            .join(service.as_str())
            .with_extension(SERVICE_EXTENSION);
        let spec = match read_yaml::<ServicePatch>(&path).await {
            Err(TemplateError::Read { source, .. }) if source.kind() == ErrorKind::NotFound => {
                return Err(TemplateError::NoService {
                    service: service.clone(),
                });
            }
            other => other?.spec.template.spec,
        };
        if spec
            .containers
            .iter()
            .any(|container| container.name != BOX_CONTAINER)
        {
            return Err(invalid(
                &path,
                "a service adds env only to the container box",
            ));
        }
        Ok(spec)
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

fn invalid(path: &Path, error: impl std::fmt::Display) -> TemplateError {
    TemplateError::Invalid {
        path: path.to_owned(),
        detail: error.to_string(),
    }
}

fn box_env(fields: &TemplateFields, patches: &[ServicePodSpec]) -> String {
    let services = patches
        .iter()
        .flat_map(|patch| &patch.containers)
        .flat_map(|container| &container.env)
        .map(|env| (env.name.clone(), env.value.clone()));
    let merged: BTreeMap<String, String> = services.chain(fields.env.clone()).collect();
    Value::from(Map::from_iter(
        merged.into_iter().map(|(k, v)| (k, Value::from(v))),
    ))
    .to_string()
}

fn placeholders(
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
        ("__ARCHIVE_GET__", fields.archive_get.clone()),
        ("__ARCHIVE_PUT__", fields.archive_put.clone()),
        ("__SETUP__", fields.setup.clone()),
        ("__SHA__", fields.sha.clone()),
        ("__CHECKS__", fields.checks.clone()),
        ("__BUILD_IMAGE__", fields.build_image.clone()),
    ]
}

fn fill(value: Value, pairs: &[(&str, String)]) -> Value {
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

fn add_services(job: &mut Value, patches: Vec<ServicePodSpec>) {
    let Some(pod) = job
        .pointer_mut(POD_SPEC_POINTER)
        .and_then(Value::as_object_mut)
    else {
        return;
    };
    for patch in patches {
        replace_by_name(pod, INIT_CONTAINERS, patch.init_containers);
        replace_by_name(pod, VOLUMES, patch.volumes);
    }
}

fn add_backing_services(
    job: &mut Value,
    backing_services: &[BackingService],
) -> Result<(), TemplateError> {
    let Some(pod) = job
        .pointer_mut(POD_SPEC_POINTER)
        .and_then(Value::as_object_mut)
    else {
        return Ok(());
    };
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

fn container_names(pod: &Map<String, Value>) -> Vec<String> {
    [INIT_CONTAINERS, CONTAINERS]
        .iter()
        .filter_map(|key| pod.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(|container| container.get(NAME_KEY).and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

fn backing_service_sidecar(service: &BackingService) -> Map<String, Value> {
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

fn startup_probe(healthcheck: &Healthcheck) -> Value {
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

fn mark_managed(job: &mut Value, kind: RunKind) {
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
    archive: TaskArchiveUrls,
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
        archive_get: archive.get,
        archive_put: archive.put,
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
        archive_get: String::new(),
        archive_put: String::new(),
        setup: String::new(),
        sha: String::new(),
        checks: String::new(),
        build_image: String::new(),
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
