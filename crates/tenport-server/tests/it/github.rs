use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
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
            .route(
                "/repos/{owner}/{repo}/issues/{number}/comments",
                get(issue_comments),
            )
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

    pub fn issue(&self, number: u64) -> Value {
        self.seen.lock().unwrap().issues[&number].clone()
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
