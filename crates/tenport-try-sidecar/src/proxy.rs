use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{Request, State};
use axum::http::header::{CONTENT_LENGTH, TRANSFER_ENCODING};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use http_body_util::{BodyExt, Full, LengthLimitError, Limited};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use time::OffsetDateTime;

use crate::records::{CallRecord, Record, Records, json_or_text, milliseconds_since};

const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
const BODY_LIMIT_BYTES: usize = 8 * 1024 * 1024;
const PROJECT_TIME: Duration = Duration::from_secs(60);

pub struct Proxy {
    project: String,
    client: Client<HttpConnector, Full<Bytes>>,
    records: Arc<Records>,
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: Bytes,
}

impl Proxy {
    pub fn new(project: String, records: Arc<Records>) -> Self {
        Self {
            project,
            client: Client::builder(TokioExecutor::new()).build_http(),
            records,
        }
    }
}

pub fn router(proxy: Arc<Proxy>) -> Router {
    Router::new().fallback(forward).with_state(proxy)
}

async fn forward(State(proxy): State<Arc<Proxy>>, request: Request) -> Response {
    let started_at = OffsetDateTime::now_utc();
    let started = Instant::now();
    let scenario = proxy.records.scenario();
    let (mut parts, body) = request.into_parts();
    let request_id = request_id_of(&mut parts.headers);
    let body = match to_bytes(body, BODY_LIMIT_BYTES).await {
        Ok(body) => body,
        Err(why) => return refused_body(why),
    };
    let path = parts
        .uri
        .path_and_query()
        .map_or("/", |p| p.as_str())
        .to_string();
    let method = parts.method.to_string();
    let answer = send(&proxy, parts, body.clone(), &path).await;
    proxy.records.push(Record::Call(CallRecord {
        method,
        path,
        body: json_or_text(&body),
        status: answer.status.as_u16(),
        answer: json_or_text(&answer.body),
        started_at,
        duration_ms: milliseconds_since(started),
        scenario,
        request_id,
    }));
    respond(answer)
}

fn request_id_of(headers: &mut HeaderMap) -> String {
    if let Some(id) = headers.get(REQUEST_ID).and_then(|id| id.to_str().ok()) {
        return id.to_owned();
    }
    let id = uuid::Uuid::now_v7().to_string();
    if let Ok(value) = HeaderValue::from_str(&id) {
        headers.insert(REQUEST_ID, value);
    }
    id
}

async fn send(proxy: &Proxy, parts: Parts, body: Bytes, path: &str) -> Answer {
    let mut request = axum::http::Request::new(Full::new(body));
    *request.method_mut() = parts.method;
    *request.headers_mut() = parts.headers;
    request.headers_mut().remove(TRANSFER_ENCODING);
    match format!("http://{}{path}", proxy.project).parse() {
        Ok(uri) => {
            *request.uri_mut() = uri;
            ask_project(proxy, request).await
        }
        Err(why) => failed(format!("the path {path} is not valid: {why}")),
    }
}

fn refused_body(why: axum::Error) -> Response {
    let text = why.to_string();
    let status = if why.into_inner().is::<LengthLimitError>() {
        StatusCode::PAYLOAD_TOO_LARGE
    } else {
        StatusCode::BAD_REQUEST
    };
    (status, text).into_response()
}

async fn ask_project(proxy: &Proxy, request: axum::http::Request<Full<Bytes>>) -> Answer {
    match tokio::time::timeout(PROJECT_TIME, read_answer(proxy, request)).await {
        Ok(answer) => answer,
        Err(_) => failed(format!(
            "the project did not answer in {} seconds",
            PROJECT_TIME.as_secs()
        )),
    }
}

async fn read_answer(proxy: &Proxy, request: axum::http::Request<Full<Bytes>>) -> Answer {
    let response = match proxy.client.request(request).await {
        Ok(response) => response,
        Err(why) => return failed(format!("the project did not answer: {why}")),
    };
    let (parts, body) = response.into_parts();
    match Limited::new(body, BODY_LIMIT_BYTES).collect().await {
        Ok(body) => Answer {
            status: parts.status,
            headers: parts.headers,
            body: body.to_bytes(),
        },
        Err(why) => failed(format!("the project's answer broke off: {why}")),
    }
}

fn failed(why: String) -> Answer {
    tracing::warn!("{why}");
    Answer {
        status: StatusCode::BAD_GATEWAY,
        headers: HeaderMap::new(),
        body: Bytes::from(why),
    }
}

fn respond(answer: Answer) -> Response {
    let mut response = Response::new(Body::from(answer.body));
    *response.status_mut() = answer.status;
    *response.headers_mut() = answer.headers;
    response.headers_mut().remove(TRANSFER_ENCODING);
    response.headers_mut().remove(CONTENT_LENGTH);
    response
}

#[cfg(test)]
mod tests;
