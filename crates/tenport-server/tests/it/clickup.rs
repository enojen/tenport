use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use serde_json::{Value, json};
use tokio::net::TcpListener;

#[derive(Default)]
struct Seen {
    tasks: BTreeMap<String, Value>,
    comments: BTreeMap<String, Vec<Value>>,
    authorizations: Vec<String>,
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
            .route("/task/{id}", get(task))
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

async fn task(
    State(seen): State<Arc<Mutex<Seen>>>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> Result<Json<Value>, StatusCode> {
    note_authorization(&seen, &headers);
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
