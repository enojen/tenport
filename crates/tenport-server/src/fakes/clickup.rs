use std::collections::BTreeMap;
use std::io;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use serde_json::{Value, json};

use super::{FakeRequests, FakeService, listen, lock, serve};

#[derive(Default)]
struct Seen {
    tasks: BTreeMap<String, Value>,
    comments: BTreeMap<String, Vec<Value>>,
    authorizations: Vec<String>,
    lists: BTreeMap<String, Value>,
    status_changes: Vec<(String, String)>,
    failures_left: usize,
    failures_served: usize,
    created: Vec<(String, Value)>,
}

#[derive(Clone)]
pub struct FakeClickUp {
    pub url: String,
    seen: Arc<Mutex<Seen>>,
}

impl FakeClickUp {
    pub async fn start(requests: &FakeRequests) -> io::Result<Self> {
        let (listener, address) = listen().await?;
        let url = format!("http://{address}");
        let seen = Arc::new(Mutex::new(Seen::default()));
        let app = Router::new()
            .route("/task/{id}", get(task).put(change_task))
            .route("/list/{id}", get(list))
            .route("/list/{id}/task", post(create_task))
            .route("/task/{id}/comment", get(comments))
            .with_state(seen.clone());
        let app = requests.record(app, FakeService::ClickUp);
        tokio::spawn(serve(listener, app, FakeService::ClickUp));
        Ok(Self { url, seen })
    }

    pub fn add_task(&self, id: &str, task: Value, newest_comments_first: Vec<Value>) {
        let mut seen = lock(&self.seen);
        seen.tasks.insert(id.to_owned(), task);
        seen.comments.insert(id.to_owned(), newest_comments_first);
    }

    pub fn add_list(&self, id: &str, statuses: &[&str]) {
        let statuses: Vec<Value> = statuses
            .iter()
            .enumerate()
            .map(|(index, status)| json!({ "status": status, "type": "custom", "orderindex": index }))
            .collect();
        let list = json!({ "id": id, "statuses": statuses });
        lock(&self.seen).lists.insert(id.to_owned(), list);
    }

    pub fn created(&self) -> Vec<(String, Value)> {
        lock(&self.seen).created.clone()
    }

    pub fn fail_next(&self, requests: usize) {
        lock(&self.seen).failures_left = requests;
    }

    pub fn failures_served(&self) -> usize {
        lock(&self.seen).failures_served
    }

    pub fn status_changes(&self) -> Vec<(String, String)> {
        lock(&self.seen).status_changes.clone()
    }

    pub fn authorizations(&self) -> Vec<String> {
        lock(&self.seen).authorizations.clone()
    }
}

fn note_authorization(seen: &Mutex<Seen>, headers: &HeaderMap) {
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    lock(seen).authorizations.push(authorization);
}

fn take_failure(seen: &Mutex<Seen>) -> Result<(), StatusCode> {
    let mut seen = lock(seen);
    if seen.failures_left == 0 {
        return Ok(());
    }
    seen.failures_left -= 1;
    seen.failures_served += 1;
    Err(StatusCode::SERVICE_UNAVAILABLE)
}

async fn list(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    take_failure(&seen)?;
    let seen = lock(&seen);
    seen.lists
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn create_task(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(list): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    let mut seen = lock(&seen);
    if !seen.lists.contains_key(&list) {
        return Err(StatusCode::NOT_FOUND);
    }
    seen.created.push((list, body));
    let id = format!("86c1new{}", seen.created.len());
    let url = format!("https://app.clickup.com/t/{id}");
    Ok(Json(json!({ "id": id, "url": url })))
}

async fn change_task(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, StatusCode> {
    take_failure(&seen)?;
    let mut seen = lock(&seen);
    let status = body["status"].as_str().unwrap_or_default().to_owned();
    seen.status_changes.push((id.clone(), status.clone()));
    let task = seen.tasks.get_mut(&id).ok_or(StatusCode::NOT_FOUND)?;
    task["status"]["status"] = json!(status);
    Ok(Json(task.clone()))
}

async fn task(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
    take_failure(&seen)?;
    let seen = lock(&seen);
    seen.tasks
        .get(&id)
        .cloned()
        .map(Json)
        .ok_or(StatusCode::NOT_FOUND)
}

async fn comments(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Json<Value> {
    note_authorization(&seen, &headers);
    let seen = lock(&seen);
    let comments = seen.comments.get(&id).cloned().unwrap_or_default();
    Json(json!({ "comments": comments }))
}
