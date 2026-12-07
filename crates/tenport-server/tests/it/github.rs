use std::collections::{BTreeMap, BTreeSet};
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
use tokio::net::TcpListener;

pub const INSTALLATION: u64 = 42;

#[derive(Default)]
struct Seen {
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
    status_writes_retry_after: u64,
    comparisons: BTreeMap<String, String>,
    workflows: BTreeMap<String, String>,
    manifests: BTreeMap<String, String>,
    composes: BTreeMap<String, String>,
    branches_with_required_checks: BTreeSet<String>,
}

#[derive(Clone)]
pub struct FakeGithub {
    pub url: String,
    seen: Arc<Mutex<Seen>>,
}

impl FakeGithub {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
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
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, seen }
    }

    pub fn install(&self, repo: &str) {
        self.seen.lock().unwrap().installed.insert(repo.to_owned());
    }

    pub fn mints(&self) -> Vec<Value> {
        self.seen.lock().unwrap().mints.clone()
    }

    pub fn authorizations(&self) -> Vec<String> {
        self.seen.lock().unwrap().authorizations.clone()
    }

    pub fn add_label(&self, name: &str) {
        self.seen.lock().unwrap().labels.insert(name.to_owned());
    }

    pub fn forbid_labels(&self) {
        self.seen.lock().unwrap().labels_forbidden = true;
    }

    pub fn rate_limit_labels(&self, retry_after: u64) {
        self.seen.lock().unwrap().labels_rate_limited = Some(retry_after);
    }

    pub fn created_labels(&self) -> Vec<String> {
        self.seen.lock().unwrap().created_labels.clone()
    }

    pub fn created_issues(&self) -> Vec<Value> {
        self.seen.lock().unwrap().created_issues.clone()
    }

    pub fn issue(&self, number: u64) -> Value {
        self.seen.lock().unwrap().issues[&number].clone()
    }

    pub fn push_branch(&self, branch: &str, sha: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.branches.insert(branch.to_owned(), sha.to_owned());
        for pull in seen.pulls.values_mut() {
            if pull["head"]["ref"] == branch {
                pull["head"]["sha"] = json!(sha);
            }
        }
    }

    pub fn push_branch_before_the_pull_sees_it(&self, branch: &str, sha: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.branches.insert(branch.to_owned(), sha.to_owned());
    }

    pub fn pull(&self, number: u64) -> Value {
        self.seen.lock().unwrap().pulls[&number].clone()
    }

    pub fn pull_writes(&self) -> Vec<Value> {
        self.seen.lock().unwrap().pull_writes.clone()
    }

    pub fn marked_ready(&self) -> Vec<String> {
        self.seen.lock().unwrap().marked_ready.clone()
    }

    pub fn set_check_runs(&self, sha: &str, runs: Vec<Value>) {
        let mut seen = self.seen.lock().unwrap();
        seen.check_runs.insert(sha.to_owned(), runs);
    }

    pub fn set_statuses(&self, sha: &str, statuses: Vec<Value>) {
        let mut seen = self.seen.lock().unwrap();
        seen.statuses.insert(sha.to_owned(), statuses);
    }

    pub fn statuses(&self, sha: &str) -> Vec<Value> {
        let seen = self.seen.lock().unwrap();
        seen.statuses.get(sha).cloned().unwrap_or_default()
    }

    pub fn all_statuses(&self) -> Vec<Value> {
        let seen = self.seen.lock().unwrap();
        seen.statuses.values().flatten().cloned().collect()
    }

    pub fn rate_limit_status_writes(&self, times: usize, retry_after: u64) {
        let mut seen = self.seen.lock().unwrap();
        seen.status_writes_rate_limited = times;
        seen.status_writes_retry_after = retry_after;
    }

    pub fn rate_limited_status_writes_left(&self) -> usize {
        self.seen.lock().unwrap().status_writes_rate_limited
    }

    pub fn set_comparison(&self, base: &str, head: &str, status: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.comparisons
            .insert(format!("{base}...{head}"), status.to_owned());
    }

    pub fn merge_pull(&self, number: u64, merge_commit_sha: &str) {
        let mut seen = self.seen.lock().unwrap();
        let pull = seen.pulls.get_mut(&number).unwrap();
        pull["state"] = json!("closed");
        pull["merged"] = json!(true);
        pull["merged_at"] = json!("2026-12-04T12:00:00Z");
        pull["merge_commit_sha"] = json!(merge_commit_sha);
    }

    pub fn set_draft(&self, number: u64, draft: bool) {
        let mut seen = self.seen.lock().unwrap();
        seen.pulls.get_mut(&number).unwrap()["draft"] = json!(draft);
    }

    pub fn set_mergeable(&self, number: u64, mergeable: Option<bool>, mergeable_state: &str) {
        let mut seen = self.seen.lock().unwrap();
        let pull = seen.pulls.get_mut(&number).unwrap();
        pull["mergeable"] = json!(mergeable);
        pull["mergeable_state"] = json!(mergeable_state);
    }

    pub fn close_pull(&self, number: u64) {
        let mut seen = self.seen.lock().unwrap();
        seen.pulls.get_mut(&number).unwrap()["state"] = json!("closed");
    }

    pub fn add_workflow(&self, name: &str, text: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.workflows.insert(name.to_owned(), text.to_owned());
    }

    pub fn add_manifest(&self, sha: &str, text: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.manifests.insert(sha.to_owned(), text.to_owned());
    }

    pub fn add_compose(&self, sha: &str, text: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.composes.insert(sha.to_owned(), text.to_owned());
    }

    pub fn require_status_checks(&self, branch: &str) {
        let mut seen = self.seen.lock().unwrap();
        seen.branches_with_required_checks.insert(branch.to_owned());
    }

    pub fn add_issue(&self, number: u64, issue: Value, comments: Vec<Value>) {
        let mut seen = self.seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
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
    let mut seen = seen.lock().unwrap();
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
    let mut seen = seen.lock().unwrap();
    seen.created_issues.push(body.clone());
    let number = 100 + seen.created_issues.len();
    let issue = json!({
        "number": number,
        "title": body["title"],
        "body": body["body"],
        "html_url": format!("https://github.com/enojen/tenport/issues/{number}"),
        "state": "open"
    });
    (StatusCode::CREATED, Json(issue))
}

async fn change_issue(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, number)): Path<(String, String, u64)>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut seen = seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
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
    seen.lock().unwrap().authorizations.push(authorization);
}

async fn installation(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((owner, repo)): Path<(String, String)>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
    if seen
        .lock()
        .unwrap()
        .installed
        .contains(&format!("{owner}/{repo}"))
    {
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
    let mut seen = seen.lock().unwrap();
    seen.mints.push(body);
    let expires = (OffsetDateTime::now_utc() + time::Duration::hours(1))
        .format(&Rfc3339)
        .unwrap();
    Ok(Json(json!({
        "token": format!("ghs_test_{}", seen.mints.len()),
        "expires_at": expires,
    })))
}

async fn branch_reference(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, branch)): Path<(String, String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let seen = seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
    let found: Vec<Value> = seen
        .pulls
        .values()
        .filter(|pull| {
            let head = format!("{owner}:{}", pull["head"]["ref"].as_str().unwrap());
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
    let mut seen = seen.lock().unwrap();
    seen.pull_writes.push(body.clone());
    let number = 12 + seen.pulls.len() as u64;
    let branch = body["head"].as_str().unwrap().to_owned();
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
    let mut seen = seen.lock().unwrap();
    seen.pull_writes.push(body.clone());
    let pull = seen.pulls.get_mut(&number).ok_or(StatusCode::NOT_FOUND)?;
    pull["title"] = body["title"].clone();
    pull["body"] = body["body"].clone();
    Ok(Json(pull.clone()))
}

async fn graphql(State(seen): State<Arc<Mutex<Seen>>>, Json(body): Json<Value>) -> Json<Value> {
    let mut seen = seen.lock().unwrap();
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
    let pull = seen.lock().unwrap().pulls.get(&number).cloned();
    match pull {
        Some(pull) => Json(pull).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn check_runs(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, sha)): Path<(String, String, String)>,
) -> Json<Value> {
    let runs = seen
        .lock()
        .unwrap()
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
    let statuses = seen
        .lock()
        .unwrap()
        .statuses
        .get(&sha)
        .cloned()
        .unwrap_or_default();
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
    let mut seen = seen.lock().unwrap();
    if seen.status_writes_rate_limited > 0 {
        seen.status_writes_rate_limited -= 1;
        return rate_limited(seen.status_writes_retry_after);
    }
    seen.statuses.entry(sha).or_default().push(body.clone());
    (StatusCode::CREATED, Json(body)).into_response()
}

async fn compare(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, range)): Path<(String, String, String)>,
) -> Result<Json<Value>, StatusCode> {
    let seen = seen.lock().unwrap();
    let status = seen.comparisons.get(&range).ok_or(StatusCode::NOT_FOUND)?;
    Ok(Json(json!({ "status": status })))
}

const WORKFLOWS_FOLDER: &str = ".github/workflows";
const MANIFEST_FILE: &str = "tenbox.yaml";
const COMPOSE_FILE: &str = "compose.yaml";

async fn branch_rules(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, branch)): Path<(String, String, String)>,
) -> Json<Value> {
    let seen = seen.lock().unwrap();
    if !seen.branches_with_required_checks.contains(&branch) {
        return Json(json!([]));
    }
    Json(json!([{
        "type": "required_status_checks",
        "parameters": { "required_status_checks": [{ "context": "build" }] }
    }]))
}

async fn contents(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path((_, _, path)): Path<(String, String, String)>,
    Query(query): Query<BTreeMap<String, String>>,
) -> Result<Json<Value>, StatusCode> {
    let seen = seen.lock().unwrap();
    let files = match path.as_str() {
        MANIFEST_FILE => Some(&seen.manifests),
        COMPOSE_FILE => Some(&seen.composes),
        _ => None,
    };
    if let Some(files) = files {
        let sha = query.get("ref").ok_or(StatusCode::NOT_FOUND)?;
        let text = files.get(sha).ok_or(StatusCode::NOT_FOUND)?;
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
    let lines: Vec<&str> = encoded
        .as_bytes()
        .chunks(60)
        .map(|chunk| std::str::from_utf8(chunk).unwrap())
        .collect();
    lines.join("\n")
}
