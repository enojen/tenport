use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use super::{FakeRequests, FakeService, listen, lock, serve};

pub const INSTALLATION: u64 = 42;

#[derive(Default)]
struct Seen {
    every_repo_installed: bool,
    installed: BTreeSet<String>,
    mints: Vec<Value>,
    authorizations: Vec<String>,
    issues: BTreeMap<u64, Value>,
    issue_comments: BTreeMap<u64, Vec<Value>>,
    labels: BTreeSet<String>,
    labels_forbidden: bool,
    labels_rate_limited: Option<u64>,
    created_labels: Vec<String>,
    created_issues: Vec<Value>,
    branches: BTreeMap<String, String>,
    pulls: BTreeMap<u64, Value>,
    pull_writes: Vec<Value>,
    marked_ready: Vec<String>,
    check_runs: BTreeMap<String, Vec<Value>>,
    statuses: BTreeMap<String, Vec<Value>>,
    status_writes_rate_limited: usize,
    status_writes_unprocessable: usize,
    status_writes_retry_after: u64,
    comparisons: BTreeMap<String, String>,
    workflows: BTreeMap<String, String>,
    manifests: BTreeMap<String, String>,
    manifest_of_every_sha: Option<&'static str>,
    composes: BTreeMap<String, String>,
    branches_with_required_checks: BTreeSet<String>,
    branch_rules_answer: Option<BranchRulesAnswer>,
}

#[derive(Clone, Copy)]
enum BranchRulesAnswer {
    Forbidden,
    RateLimited(u64),
}

#[derive(Clone)]
pub struct FakeGithub {
    pub url: String,
    seen: Arc<Mutex<Seen>>,
}

impl FakeGithub {
    pub async fn start(requests: &FakeRequests) -> io::Result<Self> {
        let (listener, address) = listen().await?;
        let url = format!("http://{address}");
        let seen = Arc::new(Mutex::new(Seen::default()));
        let app = Router::new()
            .route("/repos/{owner}/{repo}/installation", get(installation))
            .route("/app/installations/{id}/access_tokens", post(access_token))
            .route(
                "/repos/{owner}/{repo}/issues/{number}",
                get(issue).patch(change_issue),
            )
            .route("/repos/{owner}/{repo}/issues", post(create_issue))
            .route("/repos/{owner}/{repo}/labels", post(create_label))
            .route("/repos/{owner}/{repo}/labels/{name}", get(label))
            .route(
                "/repos/{owner}/{repo}/issues/{number}/comments",
                get(issue_comments),
            )
            .route(
                "/repos/{owner}/{repo}/git/ref/heads/{*branch}",
                get(branch_reference),
            )
            .route(
                "/repos/{owner}/{repo}/pulls",
                get(list_pulls).post(create_pull),
            )
            .route(
                "/repos/{owner}/{repo}/pulls/{number}",
                get(read_pull).patch(change_pull),
            )
            .route(
                "/repos/{owner}/{repo}/commits/{sha}/check-runs",
                get(check_runs),
            )
            .route("/repos/{owner}/{repo}/commits/{sha}/status", get(status))
            .route("/repos/{owner}/{repo}/statuses/{sha}", post(write_status))
            .route("/repos/{owner}/{repo}/compare/{range}", get(compare))
            .route(
                "/repos/{owner}/{repo}/rules/branches/{*branch}",
                get(branch_rules),
            )
            .route("/repos/{owner}/{repo}/contents/{*path}", get(contents))
            .route("/graphql", post(graphql))
            .with_state(seen.clone());
        let app = requests.record(app, FakeService::Github);
        tokio::spawn(serve(listener, app, FakeService::Github));
        Ok(Self { url, seen })
    }

    pub fn install_every_repo(&self) {
        lock(&self.seen).every_repo_installed = true;
    }

    pub fn install(&self, repo: &str) {
        lock(&self.seen).installed.insert(repo.to_owned());
    }

    pub fn mints(&self) -> Vec<Value> {
        lock(&self.seen).mints.clone()
    }

    pub fn authorizations(&self) -> Vec<String> {
        lock(&self.seen).authorizations.clone()
    }

    pub fn add_label(&self, name: &str) {
        lock(&self.seen).labels.insert(name.to_owned());
    }

    pub fn forbid_labels(&self) {
        lock(&self.seen).labels_forbidden = true;
    }

    pub fn rate_limit_labels(&self, retry_after: u64) {
        lock(&self.seen).labels_rate_limited = Some(retry_after);
    }

    pub fn created_labels(&self) -> Vec<String> {
        lock(&self.seen).created_labels.clone()
    }

    pub fn created_issues(&self) -> Vec<Value> {
        lock(&self.seen).created_issues.clone()
    }

    pub fn issue(&self, number: u64) -> Value {
        lock(&self.seen)
            .issues
            .get(&number)
            .cloned()
            .unwrap_or_default()
    }

    pub fn push_branch(&self, branch: &str, sha: &str) {
        let mut seen = lock(&self.seen);
        seen.branches.insert(branch.to_owned(), sha.to_owned());
        for pull in seen.pulls.values_mut() {
            if pull["head"]["ref"] == branch {
                pull["head"]["sha"] = json!(sha);
            }
        }
    }

    pub fn branch(&self, branch: &str) -> Option<String> {
        lock(&self.seen).branches.get(branch).cloned()
    }

    pub fn push_branch_before_the_pull_sees_it(&self, branch: &str, sha: &str) {
        let mut seen = lock(&self.seen);
        seen.branches.insert(branch.to_owned(), sha.to_owned());
    }

    pub fn pull(&self, number: u64) -> Value {
        lock(&self.seen)
            .pulls
            .get(&number)
            .cloned()
            .unwrap_or_default()
    }

    pub fn pull_writes(&self) -> Vec<Value> {
        lock(&self.seen).pull_writes.clone()
    }

    pub fn marked_ready(&self) -> Vec<String> {
        lock(&self.seen).marked_ready.clone()
    }

    pub fn set_check_runs(&self, sha: &str, runs: Vec<Value>) {
        let mut seen = lock(&self.seen);
        seen.check_runs.insert(sha.to_owned(), runs);
    }

    pub fn set_statuses(&self, sha: &str, statuses: Vec<Value>) {
        let mut seen = lock(&self.seen);
        seen.statuses.insert(sha.to_owned(), statuses);
    }

    pub fn statuses(&self, sha: &str) -> Vec<Value> {
        let seen = lock(&self.seen);
        seen.statuses.get(sha).cloned().unwrap_or_default()
    }

    pub fn all_statuses(&self) -> Vec<Value> {
        let seen = lock(&self.seen);
        seen.statuses.values().flatten().cloned().collect()
    }

    pub fn rate_limit_status_writes(&self, times: usize, retry_after: u64) {
        let mut seen = lock(&self.seen);
        seen.status_writes_rate_limited = times;
        seen.status_writes_retry_after = retry_after;
    }

    pub fn unprocessable_commit_status_writes(&self, times: usize) {
        lock(&self.seen).status_writes_unprocessable = times;
    }

    pub fn unprocessable_commit_status_writes_left(&self) -> usize {
        lock(&self.seen).status_writes_unprocessable
    }

    pub fn rate_limited_status_writes_left(&self) -> usize {
        lock(&self.seen).status_writes_rate_limited
    }

    pub fn set_comparison(&self, base: &str, head: &str, status: &str) {
        let mut seen = lock(&self.seen);
        seen.comparisons
            .insert(format!("{base}...{head}"), status.to_owned());
    }

    pub fn merge_pull(&self, number: u64, merge_commit_sha: &str) -> Option<Value> {
        self.change_pull(number, |pull| {
            pull["state"] = json!("closed");
            pull["merged"] = json!(true);
            pull["merged_at"] = json!("2026-12-04T12:00:00Z");
            pull["merge_commit_sha"] = json!(merge_commit_sha);
        })
    }

    pub fn set_draft(&self, number: u64, draft: bool) {
        self.change_pull(number, |pull| pull["draft"] = json!(draft));
    }

    pub fn set_mergeable(&self, number: u64, mergeable: Option<bool>, mergeable_state: &str) {
        self.change_pull(number, |pull| {
            pull["mergeable"] = json!(mergeable);
            pull["mergeable_state"] = json!(mergeable_state);
        });
    }

    pub fn close_pull(&self, number: u64) {
        self.change_pull(number, |pull| pull["state"] = json!("closed"));
    }

    fn change_pull(&self, number: u64, change: impl FnOnce(&mut Value)) -> Option<Value> {
        let mut seen = lock(&self.seen);
        let pull = seen.pulls.get_mut(&number)?;
        change(pull);
        Some(pull.clone())
    }

    pub fn add_workflow(&self, name: &str, text: &str) {
        let mut seen = lock(&self.seen);
        seen.workflows.insert(name.to_owned(), text.to_owned());
    }

    pub fn add_manifest(&self, sha: &str, text: &str) {
        let mut seen = lock(&self.seen);
        seen.manifests.insert(sha.to_owned(), text.to_owned());
    }

    pub fn answer_every_sha_with_a_tenbox_yaml(&self) {
        lock(&self.seen).manifest_of_every_sha = Some(TENBOX_YAML_OF_EVERY_SHA);
    }

    pub fn add_compose(&self, sha: &str, text: &str) {
        let mut seen = lock(&self.seen);
        seen.composes.insert(sha.to_owned(), text.to_owned());
    }

    pub fn require_status_checks(&self, branch: &str) {
        let mut seen = lock(&self.seen);
        seen.branches_with_required_checks.insert(branch.to_owned());
    }

    pub fn forbid_branch_rules(&self) {
        lock(&self.seen).branch_rules_answer = Some(BranchRulesAnswer::Forbidden);
    }

    pub fn rate_limit_branch_rules(&self, retry_after: u64) {
        lock(&self.seen).branch_rules_answer = Some(BranchRulesAnswer::RateLimited(retry_after));
    }

    pub fn add_issue(&self, number: u64, issue: Value, comments: Vec<Value>) {
        let mut seen = lock(&self.seen);
        seen.issues.insert(number, issue);
        seen.issue_comments.insert(number, comments);
    }
}

async fn issue(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
    let seen = lock(&seen);
    seen.issues
        .get(&number)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn label(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, name)): Path<(String, String, String)>,
) -> Response {
    let seen = lock(&seen);
    if let Some(retry_after) = seen.labels_rate_limited {
        return rate_limited(retry_after);
    }
    if seen.labels.contains(&name) {
        Json(json!({ "name": name })).into_response()
    } else {
        StatusCode::NOT_FOUND.into_response()
    }
}

fn rate_limited(retry_after: u64) -> Response {
    let mut response = StatusCode::FORBIDDEN.into_response();
    response
        .headers_mut()
        .insert("retry-after", HeaderValue::from(retry_after));
    response
}

async fn create_label(
    State(seen): State<Arc<Mutex<Seen>>>,
    Json(body): Json<Value>,
) -> Result<(StatusCode, Json<Value>), StatusCode> {
    let mut seen = lock(&seen);
    if seen.labels_forbidden {
        return Err(StatusCode::FORBIDDEN);
    }
    let name = body["name"].as_str().unwrap_or_default().to_owned();
    seen.labels.insert(name.clone());
    seen.created_labels.push(name);
    Ok((StatusCode::CREATED, Json(body)))
}

async fn create_issue(
    State(seen): State<Arc<Mutex<Seen>>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut seen = lock(&seen);
    seen.created_issues.push(body.clone());
    let number = 100 + seen.created_issues.len();
    let issue = json!({
        "number": number,
        "title": body["title"],
        "body": body["body"],
        "html_url": format!("https://github.com/enojen/tenport/issues/{number}"),
        "state": "open",
        "labels": body["labels"]
    });
    seen.issues.insert(number as u64, issue.clone());
    (StatusCode::CREATED, Json(issue))
}

async fn change_issue(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut seen = lock(&seen);
    let issue = seen.issues.get_mut(&number).ok_or(StatusCode::NOT_FOUND)?;
    issue["state"] = body["state"].clone();
    Ok(Json(issue.clone()))
}

async fn issue_comments(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
    Query(paging): Query<BTreeMap<String, usize>>,
    headers: HeaderMap,
) -> Json<Value> {
    note_authorization(&seen, &headers);
    let per_page = paging.get("per_page").copied().unwrap_or(30);
    let page = paging.get("page").copied().unwrap_or(1);
    let seen = lock(&seen);
    let comments: Vec<Value> = seen
        .issue_comments
        .get(&number)
        .into_iter()
        .flatten()
        .skip((page - 1) * per_page)
        .take(per_page)
        .cloned()
        .collect();
    Json(Value::Array(comments))
}

fn note_authorization(seen: &Mutex<Seen>, headers: &HeaderMap) {
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    lock(seen).authorizations.push(authorization);
}

async fn installation(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((owner, repo)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
    let seen = lock(&seen);
    if seen.every_repo_installed || seen.installed.contains(&format!("{owner}/{repo}")) {
        Ok(Json(json!({ "id": INSTALLATION })))
    } else {
        Err(StatusCode::NOT_FOUND)
    }
}

async fn access_token(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<u64>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
    if id != INSTALLATION {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut seen = lock(&seen);
    seen.mints.push(body);
    let expires = (OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&Rfc3339)
        .unwrap_or_default();
    Ok(Json(json!({
        "token": format!("ghs_test_{}", seen.mints.len()),
        "expires_at": expires,
    })))
}

async fn branch_reference(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, branch)): Path<(String, String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let seen = lock(&seen);
    let sha = seen.branches.get(&branch).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({
        "ref": format!("refs/heads/{branch}"),
        "object": { "sha": sha, "type": "commit" }
    })))
}

async fn list_pulls(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((owner, _)): Path<(String, String)>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Json<Value> {
    let seen = lock(&seen);
    let found: Vec<Value> = seen
        .pulls
        .values()
        .filter(|pull| {
            let head = format!(
                "{owner}:{}",
                pull["head"]["ref"].as_str().unwrap_or_default()
            );
            query.get("head") == Some(&head)
                && query.get("state").map(String::as_str) == pull["state"].as_str()
        })
        .cloned()
        .collect();
    Json(Value::Array(found))
}

async fn create_pull(
    State(seen): State<Arc<Mutex<Seen>>>,
    Json(body): Json<Value>,
) -> (StatusCode, Json<Value>) {
    let mut seen = lock(&seen);
    seen.pull_writes.push(body.clone());
    let number = 12 + seen.pulls.len() as u64;
    let branch = body["head"].as_str().unwrap_or_default().to_owned();
    let sha = seen.branches.get(&branch).cloned().unwrap_or_default();
    let pull = json!({
        "number": number,
        "node_id": format!("PR_node_{number}"),
        "html_url": format!("https://github.com/enojen/tenport/pull/{number}"),
        "state": "open",
        "draft": body["draft"],
        "title": body["title"],
        "body": body["body"],
        "head": { "ref": branch, "sha": sha },
        "base": { "ref": body["base"] },
        "merged": false,
        "merged_at": null,
        "merge_commit_sha": null,
        "mergeable": null,
        "mergeable_state": "unknown"
    });
    seen.pulls.insert(number, pull.clone());
    (StatusCode::CREATED, Json(pull))
}

async fn change_pull(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut seen = lock(&seen);
    seen.pull_writes.push(body.clone());
    let pull = seen.pulls.get_mut(&number).ok_or(StatusCode::NOT_FOUND)?;
    pull["title"] = body["title"].clone();
    pull["body"] = body["body"].clone();
    Ok(Json(pull.clone()))
}

async fn graphql(State(seen): State<Arc<Mutex<Seen>>>, Json(body): Json<Value>) -> Json<Value> {
    let mut seen = lock(&seen);
    let id = body["variables"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let Some(pull) = seen.pulls.values_mut().find(|pull| pull["node_id"] == id) else {
        return Json(json!({ "data": null, "errors": [{ "message": "no such pull request" }] }));
    };
    pull["draft"] = json!(false);
    seen.marked_ready.push(id);
    Json(json!({
        "data": { "markPullRequestReadyForReview": { "pullRequest": { "isDraft": false } } }
    }))
}

async fn read_pull(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
) -> Response {
    let pull = lock(&seen).pulls.get(&number).cloned();
    match pull {
        Some(pull) => Json(pull).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn check_runs(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, sha)): Path<(String, String, String)>,
) -> Json<Value> {
    let runs = lock(&seen)
        .check_runs
        .get(&sha)
        .cloned()
        .unwrap_or_default();
    let body = json!({ "total_count": runs.len(), "check_runs": runs });
    Json(body)
}

async fn status(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, sha)): Path<(String, String, String)>,
) -> Json<Value> {
    let statuses = lock(&seen).statuses.get(&sha).cloned().unwrap_or_default();
    let body = json!({
        "state": "pending",
        "sha": sha,
        "total_count": statuses.len(),
        "statuses": statuses
    });
    Json(body)
}

async fn write_status(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, sha)): Path<(String, String, String)>,
    Json(body): Json<Value>,
) -> Response {
    let mut seen = lock(&seen);
    if seen.status_writes_rate_limited > 0 {
        seen.status_writes_rate_limited -= 1;
        return rate_limited(seen.status_writes_retry_after);
    }
    if seen.status_writes_unprocessable > 0 {
        seen.status_writes_unprocessable -= 1;
        return StatusCode::UNPROCESSABLE_ENTITY.into_response();
    }
    seen.statuses.entry(sha).or_default().push(body.clone());
    (StatusCode::CREATED, Json(body)).into_response()
}

async fn compare(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, range)): Path<(String, String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let seen = lock(&seen);
    let status = seen.comparisons.get(&range).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({ "status": status })))
}

const WORKFLOWS_FOLDER: &str = ".github/workflows";
const MANIFEST_FILE: &str = "tenbox.yaml";
const COMPOSE_FILE: &str = "compose.yaml";
const TENBOX_YAML_OF_EVERY_SHA: &str = "checks:
  full:
    test: \"true\"
";

async fn branch_rules(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, branch)): Path<(String, String, String)>,
) -> Response {
    let seen = lock(&seen);
    match seen.branch_rules_answer {
        Some(BranchRulesAnswer::Forbidden) => return StatusCode::FORBIDDEN.into_response(),
        Some(BranchRulesAnswer::RateLimited(retry_after)) => return rate_limited(retry_after),
        None => {}
    }
    if !seen.branches_with_required_checks.contains(&branch) {
        return Json(json!([])).into_response();
    }
    Json(json!([{
        "type": "required_status_checks",
        "parameters": { "required_status_checks": [{ "context": "build" }] }
    }]))
    .into_response()
}

async fn contents(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, path)): Path<(String, String, String)>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let seen = lock(&seen);
    let files = match path.as_str() {
        MANIFEST_FILE => Some(&seen.manifests),
        COMPOSE_FILE => Some(&seen.composes),
        _ => None,
    };
    if let Some(files) = files {
        let sha = query.get("ref").ok_or(StatusCode::NOT_FOUND)?;
        let text = files
            .get(sha)
            .map(String::as_str)
            .or_else(|| {
                (path == MANIFEST_FILE)
                    .then_some(seen.manifest_of_every_sha)
                    .flatten()
            })
            .ok_or(StatusCode::NOT_FOUND)?;
        return Ok(Json(json!({
            "type": "file",
            "path": path,
            "encoding": "base64",
            "content": base64_in_lines(text)
        })));
    }
    if path == WORKFLOWS_FOLDER {
        return workflow_entries(&seen.workflows);
    }
    let name = path
        .strip_prefix(WORKFLOWS_FOLDER)
        .and_then(|rest| rest.strip_prefix('/'))
        .ok_or(StatusCode::NOT_FOUND)?;
    let text = seen.workflows.get(name).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({
        "type": "file",
        "path": path,
        "encoding": "base64",
        "content": base64_in_lines(text)
    })))
}

fn workflow_entries(workflows: &BTreeMap<String, String>) -> Result<Json<Value>, StatusCode> {
    if workflows.is_empty() {
        return Err(StatusCode::NOT_FOUND);
    }
    let entries: Vec<Value> = workflows
        .keys()
        .map(|name| json!({ "name": name, "path": format!("{WORKFLOWS_FOLDER}/{name}"), "type": "file" }))
        .collect();
    Ok(Json(Value::Array(entries)))
}

fn base64_in_lines(text: &str) -> String {
    let encoded = STANDARD.encode(text);
    let lines: Vec<String> = encoded
        .as_bytes()
        .chunks(60)
        .map(|chunk| String::from_utf8_lossy(chunk).into_owned())
        .collect();
    lines.join("\n")
}
