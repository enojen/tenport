use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::lock;

const BODY_LIMIT: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum FakeService {
    Github,
    ClickUp,
    Bucket,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct FakeRequest {
    pub service: FakeService,
    #[schema(example = "POST")]
    pub method: String,
    #[schema(example = "/repos/enojen/tenport/pulls")]
    pub path: String,
    #[schema(value_type = Option<Object>)]
    pub body: Option<Value>,
    #[schema(example = 201)]
    pub status: u16,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    pub at: OffsetDateTime,
}

#[derive(Clone, Default)]
pub struct FakeRequests(Arc<Mutex<Vec<FakeRequest>>>);

impl FakeRequests {
    pub fn list(&self, service: Option<FakeService>) -> Vec<FakeRequest> {
        lock(&self.0)
            .iter()
            .filter(|request| service.is_none_or(|service| request.service == service))
            .cloned()
            .collect()
    }

    pub(super) fn record(&self, app: Router, service: FakeService) -> Router {
        app.layer(from_fn_with_state((self.clone(), service), record))
    }
}

async fn record(
    State((requests, service)): State<(FakeRequests, FakeService)>,
    request: Request,
    next: Next,
) -> Response {
    let (parts, body) = request.into_parts();
    let bytes = to_bytes(body, BODY_LIMIT).await.unwrap_or_default();
    let method = parts.method.to_string();
    let path = parts
        .uri
        .path_and_query()
        .map_or_else(|| parts.uri.path().to_owned(), ToString::to_string);
    let body = body_value(&bytes);
    let response = next
        .run(Request::from_parts(parts, Body::from(bytes)))
        .await;
    lock(&requests.0).push(FakeRequest {
        service,
        method,
        path,
        body,
        status: response.status().as_u16(),
        at: OffsetDateTime::now_utc(),
    });
    response
}

fn body_value(bytes: &Bytes) -> Option<Value> {
    if bytes.is_empty() {
        return None;
    }
    let value = serde_json::from_slice(bytes)
        .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(bytes).into_owned()));
    Some(value)
}
