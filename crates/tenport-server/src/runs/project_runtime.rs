use std::path::Path;

use k8s_openapi::api::core::v1::{Pod, Service};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};

use super::compose::{BackingService, ProjectService};
use super::job::{
    CONTAINERS, INIT_CONTAINERS, NAME_KEY, NO_ENV, RunTemplate, TemplateError, TemplateFields,
    add_backing_services_to_pod, fill, invalid, mark_managed, placeholders, startup_probe,
};
use super::manifest::TryDatabase;
use super::model::RunKind;
use crate::cluster::ProjectRuntimeObjects;

const PROJECT_RUNTIME_FILE: &str = "project-runtime.yaml";
const PROJECT_CONTAINER: &str = "project";
const TRY_SIDECAR_CONTAINER: &str = "try-sidecar";
const LOOPBACK: &str = "127.0.0.1";
const DATABASE_VOLUME: &str = "try-database";
const POD_KIND: &str = "Pod";
const SERVICE_KIND: &str = "Service";
pub(super) const NETWORK_POLICY_KIND: &str = "NetworkPolicy";

pub struct ProjectRuntimePlan<'a> {
    pub project: &'a ProjectService,
    pub backing_services: &'a [BackingService],
    pub service_names: Vec<String>,
    pub database: Option<&'a TryDatabase>,
}

impl RunTemplate {
    pub async fn project_runtime(
        &self,
        fields: &TemplateFields,
        plan: &ProjectRuntimePlan<'_>,
    ) -> Result<ProjectRuntimeObjects, TemplateError> {
        let resources = self.resources(&fields.class).await?;
        let pairs = placeholders(fields, &resources, NO_ENV);
        let path = self.dir.join(PROJECT_RUNTIME_FILE);
        let documents = read_documents(&path).await?;
        let mut documents: Vec<Value> = documents
            .into_iter()
            .map(|document| fill(document, &pairs))
            .collect();
        let mut pod = take_of_kind(&mut documents, POD_KIND, &path)?;
        fit_pod(&mut pod, plan)?;
        mark_managed(&mut pod, RunKind::ProjectRuntime);
        let objects = ProjectRuntimeObjects {
            pod: from_value(pod, &path)?,
            service: from_value(take_of_kind(&mut documents, SERVICE_KIND, &path)?, &path)?,
            network_policy: from_value(
                take_of_kind(&mut documents, NETWORK_POLICY_KIND, &path)?,
                &path,
            )?,
        };
        require_service_named_as_pod(&objects.pod, &objects.service, &path)?;
        Ok(objects)
    }
}

pub(super) async fn read_documents(path: &Path) -> Result<Vec<Value>, TemplateError> {
    let text = tokio::fs::read_to_string(path)
        .await
        .map_err(|source| TemplateError::Read {
            path: path.to_owned(),
            source,
        })?;
    serde_saphyr::from_multiple(&text).map_err(|error| invalid(path, error))
}

pub(super) fn take_of_kind(
    documents: &mut Vec<Value>,
    kind: &str,
    path: &Path,
) -> Result<Value, TemplateError> {
    let found = documents
        .iter()
        .position(|document| document.get("kind").and_then(Value::as_str) == Some(kind))
        .ok_or_else(|| invalid(path, format!("it has no {kind}")))?;
    Ok(documents.remove(found))
}

pub(super) fn from_value<T: DeserializeOwned>(
    value: Value,
    path: &Path,
) -> Result<T, TemplateError> {
    serde_json::from_value(value).map_err(|error| invalid(path, error))
}

fn require_service_named_as_pod(
    pod: &Pod,
    service: &Service,
    path: &Path,
) -> Result<(), TemplateError> {
    if pod.metadata.name.is_some() && pod.metadata.name == service.metadata.name {
        return Ok(());
    }
    Err(invalid(path, "the Pod and the Service must have one name"))
}

fn fit_pod(pod: &mut Value, plan: &ProjectRuntimePlan<'_>) -> Result<(), TemplateError> {
    let Some(spec) = pod.pointer_mut("/spec").and_then(Value::as_object_mut) else {
        return Ok(());
    };
    add_backing_services_to_pod(spec, plan.backing_services)?;
    spec.insert("hostAliases".to_owned(), host_aliases(&plan.service_names));
    fit_project_container(spec, plan.project);
    fit_try_sidecar(spec, plan);
    match plan.database {
        Some(database) => share_database(spec, plan, database),
        None => Ok(()),
    }
}

fn host_aliases(service_names: &[String]) -> Value {
    json!([{ "ip": LOOPBACK, "hostnames": service_names }])
}

fn container_mut<'a>(
    spec: &'a mut Map<String, Value>,
    key: &str,
    name: &str,
) -> Option<&'a mut Map<String, Value>> {
    spec.get_mut(key)?
        .as_array_mut()?
        .iter_mut()
        .filter_map(Value::as_object_mut)
        .find(|container| container.get(NAME_KEY).and_then(Value::as_str) == Some(name))
}

fn fit_project_container(spec: &mut Map<String, Value>, project: &ProjectService) {
    let Some(container) = container_mut(spec, CONTAINERS, PROJECT_CONTAINER) else {
        return;
    };
    let env: Vec<Value> = project
        .environment
        .iter()
        .map(|(name, value)| json!({ "name": name, "value": value }))
        .collect();
    container.insert("env".to_owned(), Value::Array(env));
    if let Some(healthcheck) = &project.healthcheck {
        container.insert("readinessProbe".to_owned(), startup_probe(healthcheck));
    }
}

fn fit_try_sidecar(spec: &mut Map<String, Value>, plan: &ProjectRuntimePlan<'_>) {
    let Some(container) = container_mut(spec, CONTAINERS, TRY_SIDECAR_CONTAINER) else {
        return;
    };
    let mut args = vec![
        "--project".to_owned(),
        format!("{LOOPBACK}:{}", first_port(plan.project)),
    ];
    if let Some(database) = plan.database {
        args.extend([
            "--database".to_owned(),
            format!("sqlite://{}", database.path),
        ]);
    }
    container.insert("args".to_owned(), json!(args));
}

fn first_port(project: &ProjectService) -> u16 {
    project.ports.first().copied().unwrap_or_default()
}

fn share_database(
    spec: &mut Map<String, Value>,
    plan: &ProjectRuntimePlan<'_>,
    database: &TryDatabase,
) -> Result<(), TemplateError> {
    let directory = database_directory(&database.path)?;
    let owner_list = if database.service == plan.project.name {
        CONTAINERS
    } else {
        INIT_CONTAINERS
    };
    let owner = container_mut(spec, owner_list, owner_name(plan, database));
    let Some(owner) = owner else {
        return Err(TemplateError::TryDatabaseServiceUnknown {
            service: database.service.clone(),
        });
    };
    mount(owner, &directory, false);
    if let Some(sidecar) = container_mut(spec, CONTAINERS, TRY_SIDECAR_CONTAINER) {
        mount(sidecar, &directory, true);
    }
    let volumes = spec
        .entry("volumes")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(volumes) = volumes {
        volumes.push(json!({ "name": DATABASE_VOLUME, "emptyDir": {} }));
    }
    Ok(())
}

fn owner_name<'a>(plan: &'a ProjectRuntimePlan<'_>, database: &'a TryDatabase) -> &'a str {
    if database.service == plan.project.name {
        PROJECT_CONTAINER
    } else {
        &database.service
    }
}

fn database_directory(path: &str) -> Result<String, TemplateError> {
    let directory = Path::new(path)
        .parent()
        .filter(|directory| path.starts_with('/') && *directory != Path::new("/"))
        .and_then(Path::to_str);
    directory
        .map(str::to_owned)
        .ok_or_else(|| TemplateError::TryDatabasePathUnusable {
            path: path.to_owned(),
        })
}

fn mount(container: &mut Map<String, Value>, directory: &str, read_only: bool) {
    let mounts = container
        .entry("volumeMounts")
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Value::Array(mounts) = mounts {
        mounts.push(
            json!({ "name": DATABASE_VOLUME, "mountPath": directory, "readOnly": read_only }),
        );
    }
}
