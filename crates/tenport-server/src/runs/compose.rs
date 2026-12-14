use std::collections::BTreeMap;

use serde_json::Value;

const SUPPORTED_KEYS: [&str; 6] = [
    "image",
    "build",
    "environment",
    "ports",
    "healthcheck",
    "depends_on",
];
const SUPPORTED_HEALTHCHECK_KEYS: [&str; 4] = ["test", "interval", "timeout", "retries"];
const DEFAULT_INTERVAL_SECONDS: u32 = 5;
const DEFAULT_TIMEOUT_SECONDS: u32 = 5;
const DEFAULT_RETRIES: u32 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Healthcheck {
    pub command: Vec<String>,
    pub interval_seconds: u32,
    pub timeout_seconds: u32,
    pub retries: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackingService {
    pub name: String,
    pub image: String,
    pub environment: Vec<(String, String)>,
    pub ports: Vec<u16>,
    pub healthcheck: Option<Healthcheck>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectService {
    pub name: String,
    pub environment: Vec<(String, String)>,
    pub ports: Vec<u16>,
    pub healthcheck: Option<Healthcheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComposeFile {
    project: Option<(String, Keys)>,
    pub backing_services: Vec<BackingService>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ComposeError {
    #[error("compose.yaml is not valid: {0}")]
    Invalid(String),
    #[error("the service {service} of compose.yaml uses {key}, which Tenport does not support")]
    UnsupportedKey { service: String, key: String },
    #[error("the service {service} of compose.yaml has a {key} that Tenport cannot read: {detail}")]
    UnreadableValue {
        service: String,
        key: String,
        detail: String,
    },
    #[error(
        "the service {service} of compose.yaml publishes {port}: the host port must be the container port"
    )]
    PortsDiffer { service: String, port: String },
    #[error(
        "the service {service} of compose.yaml has build, but the service {first} has it already: only one service is the project"
    )]
    SecondBuild { service: String, first: String },
    #[error("the service {service} of compose.yaml has neither image nor build")]
    NoImage { service: String },
    #[error("compose.yaml has no service with build: a project runtime needs the project")]
    NoProject,
    #[error(
        "the service {service} of compose.yaml has build, but no port in ports: a project runtime needs the port of the project"
    )]
    NoProjectPort { service: String },
}

type Keys = BTreeMap<String, Value>;

impl ComposeFile {
    pub fn parse(text: &str) -> Result<Self, ComposeError> {
        let file: BTreeMap<String, Value> = serde_saphyr::from_str(text)
            .map_err(|error| ComposeError::Invalid(error.to_string()))?;
        let services: BTreeMap<String, Keys> = match file.get("services") {
            None => BTreeMap::new(),
            Some(value) => serde_json::from_value(value.clone())
                .map_err(|error| ComposeError::Invalid(error.to_string()))?,
        };
        let mut backing_services = Vec::new();
        let mut project: Option<(String, Keys)> = None;
        for (name, keys) in &services {
            check_keys(name, keys)?;
            if keys.contains_key("build") {
                if let Some((first, _)) = &project {
                    return Err(ComposeError::SecondBuild {
                        service: name.clone(),
                        first: first.clone(),
                    });
                }
                project = Some((name.clone(), keys.clone()));
                continue;
            }
            backing_services.push(backing_service(name, keys)?);
        }
        Ok(Self {
            project,
            backing_services,
        })
    }

    pub fn project_service(&self) -> Result<ProjectService, ComposeError> {
        let (name, keys) = self.project.as_ref().ok_or(ComposeError::NoProject)?;
        let ports = project_ports(name, keys.get("ports"))?;
        if ports.is_empty() {
            return Err(ComposeError::NoProjectPort {
                service: name.clone(),
            });
        }
        Ok(ProjectService {
            name: name.clone(),
            environment: environment(name, keys.get("environment"))?,
            ports,
            healthcheck: healthcheck(name, keys.get("healthcheck"))?,
        })
    }

    pub fn service_names(&self) -> Vec<String> {
        let project = self.project.iter().map(|(name, _)| name.clone());
        let backing = self
            .backing_services
            .iter()
            .map(|service| service.name.clone());
        project.chain(backing).collect()
    }
}

fn check_keys(service: &str, keys: &Keys) -> Result<(), ComposeError> {
    match keys
        .keys()
        .find(|key| !SUPPORTED_KEYS.contains(&key.as_str()))
    {
        Some(key) => Err(ComposeError::UnsupportedKey {
            service: service.to_owned(),
            key: key.clone(),
        }),
        None => Ok(()),
    }
}

fn backing_service(name: &str, keys: &Keys) -> Result<BackingService, ComposeError> {
    let image = keys
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| ComposeError::NoImage {
            service: name.to_owned(),
        })?;
    Ok(BackingService {
        name: name.to_owned(),
        image: image.to_owned(),
        environment: environment(name, keys.get("environment"))?,
        ports: ports(name, keys.get("ports"))?,
        healthcheck: healthcheck(name, keys.get("healthcheck"))?,
    })
}

fn unreadable(service: &str, key: &str, detail: impl Into<String>) -> ComposeError {
    ComposeError::UnreadableValue {
        service: service.to_owned(),
        key: key.to_owned(),
        detail: detail.into(),
    }
}

fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(flag.to_string()),
        Value::Null => Some(String::new()),
        _ => None,
    }
}

fn environment(
    service: &str,
    value: Option<&Value>,
) -> Result<Vec<(String, String)>, ComposeError> {
    let to_error = || unreadable(service, "environment", "use name: value or NAME=value");
    match value {
        None => Ok(Vec::new()),
        Some(Value::Object(map)) => map
            .iter()
            .map(|(name, value)| Ok((name.clone(), scalar_text(value).ok_or_else(to_error)?)))
            .collect(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                let line = item.as_str().ok_or_else(to_error)?;
                let (name, value) = line.split_once('=').ok_or_else(to_error)?;
                Ok((name.to_owned(), value.to_owned()))
            })
            .collect(),
        Some(_) => Err(to_error()),
    }
}

fn ports(service: &str, value: Option<&Value>) -> Result<Vec<u16>, ComposeError> {
    list_ports(service, value, port)
}

fn project_ports(service: &str, value: Option<&Value>) -> Result<Vec<u16>, ComposeError> {
    list_ports(service, value, project_port)
}

fn list_ports(
    service: &str,
    value: Option<&Value>,
    read: fn(&str, &Value) -> Result<u16, ComposeError>,
) -> Result<Vec<u16>, ComposeError> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let items = value
        .as_array()
        .ok_or_else(|| unreadable(service, "ports", "use a list"))?;
    items.iter().map(|item| read(service, item)).collect()
}

struct PortText {
    text: String,
    host: String,
    container: String,
}

fn port_text(service: &str, item: &Value) -> Result<PortText, ComposeError> {
    let text =
        scalar_text(item).ok_or_else(|| unreadable(service, "ports", "use \"5432:5432\""))?;
    let bare = text.split('/').next().unwrap_or_default();
    let (host, container) = bare.split_once(':').unwrap_or((bare, bare));
    Ok(PortText {
        host: host.to_owned(),
        container: container.to_owned(),
        text,
    })
}

fn port(service: &str, item: &Value) -> Result<u16, ComposeError> {
    let port = port_text(service, item)?;
    if port.host != port.container {
        return Err(ComposeError::PortsDiffer {
            service: service.to_owned(),
            port: port.text,
        });
    }
    container_port(service, &port)
}

fn project_port(service: &str, item: &Value) -> Result<u16, ComposeError> {
    container_port(service, &port_text(service, item)?)
}

fn container_port(service: &str, port: &PortText) -> Result<u16, ComposeError> {
    port.container
        .parse()
        .map_err(|_| unreadable(service, "ports", format!("{} is not a port", port.text)))
}

fn healthcheck(service: &str, value: Option<&Value>) -> Result<Option<Healthcheck>, ComposeError> {
    let Some(value) = value else {
        return Ok(None);
    };
    let keys = value
        .as_object()
        .ok_or_else(|| unreadable(service, "healthcheck", "use a map"))?;
    if let Some(key) = keys
        .keys()
        .find(|key| !SUPPORTED_HEALTHCHECK_KEYS.contains(&key.as_str()))
    {
        return Err(ComposeError::UnsupportedKey {
            service: service.to_owned(),
            key: format!("healthcheck.{key}"),
        });
    }
    let command = healthcheck_command(service, keys.get("test"))?;
    Ok(Some(Healthcheck {
        command,
        interval_seconds: seconds(service, keys.get("interval"), DEFAULT_INTERVAL_SECONDS)?,
        timeout_seconds: seconds(service, keys.get("timeout"), DEFAULT_TIMEOUT_SECONDS)?,
        retries: retries(service, keys.get("retries"))?,
    }))
}

fn healthcheck_command(service: &str, test: Option<&Value>) -> Result<Vec<String>, ComposeError> {
    let to_error = || {
        unreadable(
            service,
            "healthcheck.test",
            "use [\"CMD\", ...] or [\"CMD-SHELL\", \"command\"]",
        )
    };
    let words: Vec<String> = match test.ok_or_else(to_error)? {
        Value::String(line) => vec!["CMD-SHELL".to_owned(), line.clone()],
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned).ok_or_else(to_error))
            .collect::<Result<_, _>>()?,
        _ => return Err(to_error()),
    };
    match words.split_first() {
        Some((kind, rest)) if kind == "CMD" && !rest.is_empty() => Ok(rest.to_vec()),
        Some((kind, [line])) if kind == "CMD-SHELL" => {
            Ok(vec!["sh".to_owned(), "-c".to_owned(), line.clone()])
        }
        _ => Err(to_error()),
    }
}

fn seconds(service: &str, value: Option<&Value>, default: u32) -> Result<u32, ComposeError> {
    let Some(value) = value else {
        return Ok(default);
    };
    value
        .as_str()
        .and_then(|text| text.strip_suffix('s'))
        .and_then(|number| number.parse().ok())
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| {
            unreadable(
                service,
                "healthcheck",
                "use a duration in whole seconds, as 5s",
            )
        })
}

fn retries(service: &str, value: Option<&Value>) -> Result<u32, ComposeError> {
    let Some(value) = value else {
        return Ok(DEFAULT_RETRIES);
    };
    value
        .as_u64()
        .and_then(|retries| u32::try_from(retries).ok())
        .filter(|retries| *retries > 0)
        .ok_or_else(|| unreadable(service, "healthcheck.retries", "use a whole number above 0"))
}

#[cfg(test)]
mod tests;
