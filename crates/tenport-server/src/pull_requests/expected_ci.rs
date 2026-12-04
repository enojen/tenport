use std::collections::BTreeMap;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Deserialize;
use serde::de::IgnoredAny;

use super::PullRequestsError;
use super::github_pulls::GithubPulls;

const REQUIRED_STATUS_CHECKS: &str = "required_status_checks";
const WORKFLOWS_FOLDER: &str = ".github/workflows";
const WORKFLOW_EXTENSIONS: [&str; 2] = [".yml", ".yaml"];
const PULL_REQUEST_TRIGGERS: [&str; 2] = ["pull_request", "pull_request_target"];
const FILE_TYPE: &str = "file";
const BASE64_ENCODING: &str = "base64";

#[derive(Debug, Deserialize)]
pub struct BranchRule {
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Deserialize)]
pub struct FileEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub kind: String,
}

#[derive(Debug, Deserialize)]
pub struct FileContent {
    pub content: String,
    pub encoding: String,
}

#[derive(Deserialize)]
struct Workflow {
    #[serde(rename = "on")]
    triggers: Option<Triggers>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Triggers {
    One(String),
    Many(Vec<String>),
    Named(BTreeMap<String, IgnoredAny>),
}

impl Triggers {
    fn names(&self) -> Vec<&str> {
        match self {
            Self::One(name) => vec![name.as_str()],
            Self::Many(names) => names.iter().map(String::as_str).collect(),
            Self::Named(named) => named.keys().map(String::as_str).collect(),
        }
    }
}

pub async fn expects_ci(
    pulls: &GithubPulls<'_>,
    base: &str,
    sha: &str,
) -> Result<bool, PullRequestsError> {
    let rules = pulls.read_branch_rules(base).await?;
    if has_required_status_checks(&rules) {
        return Ok(true);
    }
    for entry in pulls.read_folder(WORKFLOWS_FOLDER, sha).await? {
        if is_workflow_file(&entry) && workflow_runs_on_pull_requests(pulls, &entry, sha).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn has_required_status_checks(rules: &[BranchRule]) -> bool {
    rules.iter().any(|rule| rule.kind == REQUIRED_STATUS_CHECKS)
}

pub fn is_workflow_file(entry: &FileEntry) -> bool {
    entry.kind == FILE_TYPE
        && WORKFLOW_EXTENSIONS
            .iter()
            .any(|extension| entry.path.ends_with(extension))
}

pub fn runs_on_pull_requests(workflow: &str) -> Result<bool, serde_saphyr::Error> {
    let parsed: Workflow = serde_saphyr::from_str(workflow)?;
    Ok(parsed.triggers.is_some_and(|triggers| {
        triggers
            .names()
            .iter()
            .any(|name| PULL_REQUEST_TRIGGERS.contains(name))
    }))
}

pub fn decoded_text(file: &FileContent) -> Option<String> {
    if file.encoding != BASE64_ENCODING {
        return None;
    }
    let packed: String = file.content.split_whitespace().collect();
    let bytes = STANDARD.decode(packed).ok()?;
    String::from_utf8(bytes).ok()
}

async fn workflow_runs_on_pull_requests(
    pulls: &GithubPulls<'_>,
    entry: &FileEntry,
    sha: &str,
) -> Result<bool, PullRequestsError> {
    let Some(file) = pulls.read_file(&entry.path, sha).await? else {
        return Ok(false);
    };
    let Some(text) = decoded_text(&file) else {
        tracing::warn!(path = %entry.path, "a workflow file is not base64 text: Tenport waits for its CI");
        return Ok(true);
    };
    Ok(runs_on_pull_requests(&text).unwrap_or_else(|error| {
        tracing::warn!(path = %entry.path, %error, "a workflow file is not YAML that Tenport reads: Tenport waits for its CI");
        true
    }))
}
