use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{get, post};
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Default)]
struct Seen {
    tasks: BTreeMap<String, Value>,
    comments: BTreeMap<String, Vec<Value>>,
    authorizations: Vec<String>,
    lists: BTreeMap<String, Value>,
    status_changes: Vec<(String, String)>,
    failures_left: usize,
    created: Vec<(String, Value)>,
}

#[derive(Clone)]
pub struct FakeClickUp {
    pub url: String,
    seen: Arc<Mutex<Seen>>,
}

impl FakeClickUp {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Seen::default()));
        let app = Router::new()
            .route("/task/{id}", get(task).put(change_task))
            .route("/list/{id}", get(list))
            .route("/list/{id}/task", post(create_task))
            .route("/task/{id}/comment", get(comments))
            .with_state(seen.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, seen }
    }

    pub fn add_task(&self, id: &str, task: Value, newest_comments_first: Vec<Value>) {
        let mut seen = self.seen.lock().unwrap();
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
        self.seen.lock().unwrap().lists.insert(id.to_owned(), list);
    }

    pub fn created(&self) -> Vec<(String, Value)> {
        self.seen.lock().unwrap().created.clone()
    }

    pub fn fail_next(&self, requests: usize) {
        self.seen.lock().unwrap().failures_left = requests;
    }

    pub fn status_changes(&self) -> Vec<(String, String)> {
        self.seen.lock().unwrap().status_changes.clone()
    }

    pub fn authorizations(&self) -> Vec<String> {
        self.seen.lock().unwrap().authorizations.clone()
    }
}

fn note_authorization(seen: &Mutex<Seen>, headers: &HeaderMap) {
    let authorization = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    seen.lock().unwrap().authorizations.push(authorization);
}

fn take_failure(seen: &Mutex<Seen>) -> Result<(), StatusCode> {
    let mut seen = seen.lock().unwrap();
    if seen.failures_left == 0 {
        return Ok(());
    }
    seen.failures_left -= 1;
    Err(StatusCode::SERVICE_UNAVAILABLE)
}

async fn list(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, StatusCode> {
    take_failure(&seen)?;
    let seen = seen.lock().unwrap();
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
    let mut seen = seen.lock().unwrap();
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
    let mut seen = seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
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
    let seen = seen.lock().unwrap();
    let comments = seen.comments.get(&id).cloned().unwrap_or_default();
    Json(json!({ "comments": comments }))
}
