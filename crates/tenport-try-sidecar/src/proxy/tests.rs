use std::sync::Arc;

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Request, StatusCode};
use axum::routing::{get, post};
use http_body_util::{BodyExt, Full};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use serde_json::json;
use tokio::net::TcpListener;

use super::{Proxy, router};
use crate::records::Records;

async fn serve(router: Router) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap().to_string();
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    address
}

async fn project() -> String {
    serve(Router::new().route(
        "/projects",
        post(|body: String| async move { (StatusCode::CREATED, format!(r#"{{"got":{body}}}"#)) }),
    ))
    .await
}

async fn call(address: &str, method: &str, path: &str, body: &str) -> (StatusCode, Bytes) {
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let request = Request::builder()
        .method(method)
        .uri(format!("http://{address}{path}"))
        .body(Full::new(Bytes::from(body.to_string())))
        .unwrap();
    let response = client.request(request).await.unwrap();
    let status = response.status();
    (
        status,
        response.into_body().collect().await.unwrap().to_bytes(),
    )
}

#[tokio::test]
async fn passes_the_call_on_and_records_it() {
    let records = Arc::new(Records::default());
    let proxy = serve(router(Arc::new(Proxy::new(
        project().await,
        Arc::clone(&records),
    ))))
    .await;

    let (status, answer) = call(&proxy, "POST", "/projects?x=1", r#"{"name":"a"}"#).await;

    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(&answer[..], br#"{"got":{"name":"a"}}"#);
    let list = records.list();
    assert_eq!(list.len(), 1);
    let record = json!(list[0]);
    assert_eq!(record["kind"], "call");
    assert_eq!(record["method"], "POST");
    assert_eq!(record["path"], "/projects?x=1");
    assert_eq!(record["body"], json!({"name": "a"}));
    assert_eq!(record["status"], 201);
    assert_eq!(record["answer"], json!({"got": {"name": "a"}}));
    assert!(record["duration_ms"].is_u64());
    assert!(record["started_at"].is_string());
}

#[tokio::test]
async fn records_a_project_that_does_not_answer() {
    let records = Arc::new(Records::default());
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = closed.local_addr().unwrap().to_string();
    drop(closed);
    let proxy = serve(router(Arc::new(Proxy::new(address, Arc::clone(&records))))).await;

    let (status, _) = call(&proxy, "GET", "/me", "").await;

    assert_eq!(status, StatusCode::BAD_GATEWAY);
    assert_eq!(json!(records.list()[0])["status"], 502);
}

#[tokio::test]
async fn a_call_belongs_to_the_scenario_started_before_it() {
    let records = Arc::new(Records::default());
    let proxy = serve(router(Arc::new(Proxy::new(
        project().await,
        Arc::clone(&records),
    ))))
    .await;

    call(&proxy, "POST", "/projects", "{}").await;
    records.start_scenario(3);
    call(&proxy, "POST", "/projects", "{}").await;

    let list = json!(records.list());
    assert_eq!(list[0]["scenario"], json!(null));
    assert_eq!(list[1]["scenario"], 3);
}

async fn project_that_echoes_the_request_id() -> String {
    serve(Router::new().route(
        "/me",
        get(|headers: HeaderMap| async move {
            headers
                .get("x-request-id")
                .map_or(String::new(), |id| id.to_str().unwrap().to_string())
        }),
    ))
    .await
}

async fn call_with_header(address: &str, header: (&str, &str)) -> Bytes {
    let client = Client::builder(TokioExecutor::new()).build_http::<Full<Bytes>>();
    let request = Request::builder()
        .uri(format!("http://{address}/me"))
        .header(header.0, header.1)
        .body(Full::new(Bytes::new()))
        .unwrap();
    let response = client.request(request).await.unwrap();
    response.into_body().collect().await.unwrap().to_bytes()
}

#[tokio::test]
async fn gives_each_call_a_request_id_that_the_project_and_the_record_share() {
    let records = Arc::new(Records::default());
    let proxy = serve(router(Arc::new(Proxy::new(
        project_that_echoes_the_request_id().await,
        Arc::clone(&records),
    ))))
    .await;

    let (_, first) = call(&proxy, "GET", "/me", "").await;
    let (_, second) = call(&proxy, "GET", "/me", "").await;

    let list = json!(records.list());
    assert!(!first.is_empty());
    assert_eq!(
        list[0]["request_id"],
        String::from_utf8_lossy(&first).as_ref()
    );
    assert_eq!(
        list[1]["request_id"],
        String::from_utf8_lossy(&second).as_ref()
    );
    assert_ne!(first, second);
}

#[tokio::test]
async fn keeps_the_request_id_of_the_caller() {
    let records = Arc::new(Records::default());
    let proxy = serve(router(Arc::new(Proxy::new(
        project_that_echoes_the_request_id().await,
        Arc::clone(&records),
    ))))
    .await;

    let seen = call_with_header(&proxy, ("x-request-id", "from-the-caller")).await;

    assert_eq!(&seen[..], b"from-the-caller");
    assert_eq!(json!(records.list())[0]["request_id"], "from-the-caller");
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused_and_not_kept() {
    let records = Arc::new(Records::default());
    let proxy = serve(router(Arc::new(Proxy::new(
        project().await,
        Arc::clone(&records),
    ))))
    .await;
    let body = "a".repeat(9 * 1024 * 1024);

    let (status, _) = call(&proxy, "POST", "/projects", &body).await;

    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
    assert!(records.list().is_empty());
}

#[tokio::test(start_paused = true)]
async fn records_a_project_that_never_answers_as_a_failed_call() {
    let records = Arc::new(Records::default());
    let silent = serve(Router::new().route("/me", get(std::future::pending::<()>))).await;
    let proxy = serve(router(Arc::new(Proxy::new(silent, Arc::clone(&records))))).await;

    let answer = tokio::time::timeout(
        std::time::Duration::from_secs(600),
        call(&proxy, "GET", "/me", ""),
    )
    .await;

    assert_eq!(answer.unwrap().0, StatusCode::BAD_GATEWAY);
    assert_eq!(json!(records.list()[0])["status"], 502);
}
