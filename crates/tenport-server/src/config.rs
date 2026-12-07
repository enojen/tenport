use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use crate::accounts::Token;

#[cfg(test)]
mod tests;

const MODE: &str = "TENPORT_MODE";
const TRY_TOKEN: &str = "TENPORT_TRY_TOKEN";
const LISTEN: &str = "TENPORT_LISTEN";
const DATABASE: &str = "TENPORT_DATABASE";
const RUN_TEMPLATE: &str = "TENPORT_RUN_TEMPLATE";
const RUN_SERVICES: &str = "TENPORT_RUN_SERVICES";
const RUN_NAMESPACE: &str = "TENPORT_RUN_NAMESPACE";
const BUILDKIT_NAMESPACE: &str = "TENPORT_BUILDKIT_NAMESPACE";
const BUILDKIT_STATEFULSET: &str = "TENPORT_BUILDKIT_STATEFULSET";
const BUILDKIT_IDLE_SECONDS: &str = "TENPORT_BUILDKIT_IDLE_SECONDS";
const BOX_IMAGE: &str = "TENPORT_BOX_IMAGE";
const RUN_CREDENTIAL_KEY_FILE: &str = "TENPORT_RUN_CREDENTIAL_KEY_FILE";
const INJECTOR_TOKEN_FILE: &str = "TENPORT_INJECTOR_TOKEN_FILE";
const GITHUB_APP_ID: &str = "TENPORT_GITHUB_APP_ID";
const GITHUB_APP_KEY_FILE: &str = "TENPORT_GITHUB_APP_KEY_FILE";
const GITHUB_WEBHOOK_SECRET_FILE: &str = "TENPORT_GITHUB_WEBHOOK_SECRET_FILE";
const TASK_ARCHIVE_BUCKET: &str = "TENPORT_TASK_ARCHIVE_BUCKET";
const TASK_ARCHIVE_BUCKET_REGION: &str = "TENPORT_TASK_ARCHIVE_BUCKET_REGION";
const TASK_ARCHIVE_BUCKET_KEY_FILE: &str = "TENPORT_TASK_ARCHIVE_BUCKET_KEY_FILE";
const TASK_ARCHIVE_BUCKET_SECRET_FILE: &str = "TENPORT_TASK_ARCHIVE_BUCKET_SECRET_FILE";
const DEFAULT_LISTEN: &str = "127.0.0.1:8080";
const DEFAULT_RUN_TEMPLATE: &str = "/etc/tenport/run-template";
const DEFAULT_RUN_SERVICES: &str = "/etc/tenport/run-services";
const DEFAULT_RUN_NAMESPACE: &str = "tenbox";
const DEFAULT_BUILDKIT_NAMESPACE: &str = "buildkit";
const DEFAULT_BUILDKIT_STATEFULSET: &str = "buildkitd";
const DEFAULT_BUILDKIT_IDLE_SECONDS: u64 = 30 * 60;
const DEFAULT_BOX_IMAGE: &str = "ghcr.io/enojen/tenbox-box:latest";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mode {
    Production,
    Try { token: Token },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub mode: Mode,
    pub listen: SocketAddr,
    pub database: PathBuf,
    pub run_template: PathBuf,
    pub run_services: PathBuf,
    pub run_namespace: String,
    pub box_image: String,
    pub buildkit_namespace: String,
    pub buildkit_statefulset: String,
    pub buildkit_idle: Duration,
    pub task_archive_bucket: Option<TaskArchiveBucketConfig>,
    pub run_credential_key_file: Option<PathBuf>,
    pub injector_token_file: Option<PathBuf>,
    pub github_app_id: Option<String>,
    pub github_app_key_file: Option<PathBuf>,
    pub github_webhook_secret_file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskArchiveBucketConfig {
    pub url: String,
    pub region: String,
    pub key_file: PathBuf,
    pub secret_file: PathBuf,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("{name} is not set")]
    Missing { name: &'static str },
    #[error("{name} is not an address and a port: {value}")]
    BadAddress { name: &'static str, value: String },
    #[error("{name} is not a number of seconds: {value}")]
    BadSeconds { name: &'static str, value: String },
    #[error("{name} is not a mode, only try is: {value}")]
    BadMode { name: &'static str, value: String },
    #[error("TENPORT_TRY_TOKEN is not a token: {0}")]
    BadToken(#[from] crate::accounts::TokenError),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| env::var(name).ok())
    }

    fn from_lookup(lookup: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        Ok(Self {
            mode: mode(lookup(MODE), lookup(TRY_TOKEN))?,
            listen: listen(lookup(LISTEN))?,
            database: database(lookup(DATABASE))?,
            run_template: PathBuf::from(or_default(lookup(RUN_TEMPLATE), DEFAULT_RUN_TEMPLATE)),
            run_services: PathBuf::from(or_default(lookup(RUN_SERVICES), DEFAULT_RUN_SERVICES)),
            run_namespace: or_default(lookup(RUN_NAMESPACE), DEFAULT_RUN_NAMESPACE),
            box_image: or_default(lookup(BOX_IMAGE), DEFAULT_BOX_IMAGE),
            buildkit_namespace: or_default(lookup(BUILDKIT_NAMESPACE), DEFAULT_BUILDKIT_NAMESPACE),
            buildkit_statefulset: or_default(
                lookup(BUILDKIT_STATEFULSET),
                DEFAULT_BUILDKIT_STATEFULSET,
            ),
            buildkit_idle: idle_seconds(lookup(BUILDKIT_IDLE_SECONDS), BUILDKIT_IDLE_SECONDS)?,
            task_archive_bucket: task_archive_bucket(&lookup)?,
            run_credential_key_file: lookup(RUN_CREDENTIAL_KEY_FILE).map(PathBuf::from),
            injector_token_file: lookup(INJECTOR_TOKEN_FILE).map(PathBuf::from),
            github_app_id: lookup(GITHUB_APP_ID),
            github_app_key_file: lookup(GITHUB_APP_KEY_FILE).map(PathBuf::from),
            github_webhook_secret_file: lookup(GITHUB_WEBHOOK_SECRET_FILE).map(PathBuf::from),
        })
    }
}

fn mode(value: Option<String>, try_token: Option<String>) -> Result<Mode, ConfigError> {
    match value.as_deref() {
        None => Ok(Mode::Production),
        Some("try") => try_mode(try_token),
        Some(_) => Err(ConfigError::BadMode {
            name: MODE,
            value: value.unwrap_or_default(),
        }),
    }
}

fn try_mode(try_token: Option<String>) -> Result<Mode, ConfigError> {
    let token = try_token.ok_or(ConfigError::Missing { name: TRY_TOKEN })?;
    Ok(Mode::Try {
        token: Token::parse(&token)?,
    })
}

fn listen(value: Option<String>) -> Result<SocketAddr, ConfigError> {
    let value = value.unwrap_or_else(|| DEFAULT_LISTEN.to_owned());
    value.parse().map_err(|_| ConfigError::BadAddress {
        name: LISTEN,
        value,
    })
}

fn idle_seconds(value: Option<String>, name: &'static str) -> Result<Duration, ConfigError> {
    let Some(value) = value else {
        return Ok(Duration::from_secs(DEFAULT_BUILDKIT_IDLE_SECONDS));
    };
    match value.parse() {
        Ok(seconds) => Ok(Duration::from_secs(seconds)),
        Err(_) => Err(ConfigError::BadSeconds { name, value }),
    }
}

fn database(value: Option<String>) -> Result<PathBuf, ConfigError> {
    value
        .map(PathBuf::from)
        .ok_or(ConfigError::Missing { name: DATABASE })
}

fn task_archive_bucket(
    lookup: &impl Fn(&str) -> Option<String>,
) -> Result<Option<TaskArchiveBucketConfig>, ConfigError> {
    let names = [
        TASK_ARCHIVE_BUCKET,
        TASK_ARCHIVE_BUCKET_REGION,
        TASK_ARCHIVE_BUCKET_KEY_FILE,
        TASK_ARCHIVE_BUCKET_SECRET_FILE,
    ];
    if names.iter().all(|name| lookup(name).is_none()) {
        return Ok(None);
    }
    let required = |name: &'static str| lookup(name).ok_or(ConfigError::Missing { name });
    Ok(Some(TaskArchiveBucketConfig {
        url: required(TASK_ARCHIVE_BUCKET)?,
        region: required(TASK_ARCHIVE_BUCKET_REGION)?,
        key_file: PathBuf::from(required(TASK_ARCHIVE_BUCKET_KEY_FILE)?),
        secret_file: PathBuf::from(required(TASK_ARCHIVE_BUCKET_SECRET_FILE)?),
    }))
}

fn or_default(value: Option<String>, default: &str) -> String {
    value.unwrap_or_else(|| default.to_owned())
}
