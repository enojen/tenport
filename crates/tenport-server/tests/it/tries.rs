use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::FakeCluster;

use crate::runs::{get, started_run};
use crate::server::{TestServer, buildkitd};

async fn post(server: &TestServer, token: &Token, path: &str, body: &Value) -> reqwest::Response {
    reqwest::Client::new()
        .post(server.url(path))
        .bearer_auth(token.expose())
        .json(body)
        .send()
        .await
        .unwrap()
}

async fn try_server() -> (TestServer, Token) {
    let cluster = FakeCluster::default();
    cluster.set_scale(&buildkitd(), 0);
    let server = TestServer::start_in_try_mode(cluster).await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    (server, token)
}

#[tokio::test]
async fn outside_try_mode_every_try_path_is_not_found() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let (_, name) = started_run(&server, &token).await;
    let end = post(
        &server,
        &token,
        &format!("/try/jobs/{name}"),
        &json!({ "phase": "Succeeded" }),
    )
    .await;
    assert_eq!(end.status(), StatusCode::NOT_FOUND);
    let tick = post(&server, &token, "/try/tick", &json!({})).await;
    assert_eq!(tick.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_failed_job_ends_its_run_failed_with_the_reason_at_the_tick() {
    let (server, token) = try_server().await;
    let (_, name) = started_run(&server, &token).await;
    let end = post(
        &server,
        &token,
        &format!("/try/jobs/{name}"),
        &json!({ "phase": "Failed", "reason": "DeadlineExceeded" }),
    )
    .await;
    assert_eq!(end.status(), StatusCode::NO_CONTENT);
    let tick: Value = post(&server, &token, "/try/tick", &json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(
        tick,
        json!({ "finished_runs": 1, "buildkit_scaled_down": false })
    );
    let run: Value = get(&server, &token, &format!("/runs/{name}"))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(run["phase"], "Failed");
    assert_eq!(run["reason"], "DeadlineExceeded");
}

#[tokio::test]
async fn a_succeeded_job_ends_its_run_and_a_second_tick_finds_nothing() {
    let (server, token) = try_server().await;
    let (_, name) = started_run(&server, &token).await;
    let end = post(
        &server,
        &token,
        &format!("/try/jobs/{name}"),
        &json!({ "phase": "Succeeded" }),
    )
    .await;
    assert_eq!(end.status(), StatusCode::NO_CONTENT);
    let first: Value = post(&server, &token, "/try/tick", &json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(first["finished_runs"], 1);
    let second: Value = post(&server, &token, "/try/tick", &json!({}))
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(second["finished_runs"], 0);
}

#[tokio::test]
async fn an_unknown_job_is_not_found() {
    let (server, token) = try_server().await;
    let end = post(
        &server,
        &token,
        "/try/jobs/no-such-job",
        &json!({ "phase": "Succeeded" }),
    )
    .await;
    assert_eq!(end.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_running_phase_or_a_reason_with_succeeded_is_a_bad_request() {
    let (server, token) = try_server().await;
    let (_, name) = started_run(&server, &token).await;
    let path = format!("/try/jobs/{name}");
    let running = post(&server, &token, &path, &json!({ "phase": "Running" })).await;
    assert_eq!(running.status(), StatusCode::BAD_REQUEST);
    let succeeded_with_reason = post(
        &server,
        &token,
        &path,
        &json!({ "phase": "Succeeded", "reason": "Completed" }),
    )
    .await;
    assert_eq!(succeeded_with_reason.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_try_path_needs_a_token() {
    let (server, _) = try_server().await;
    let tick = reqwest::Client::new()
        .post(server.url("/try/tick"))
        .send()
        .await
        .unwrap();
    assert_eq!(tick.status(), StatusCode::UNAUTHORIZED);
}
