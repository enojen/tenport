use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::FakeCluster;

use crate::github_webhooks::{events_of_type, post_webhook, pull_request_changed};
use crate::pull_requests::{
    HEAD, MERGE_COMMIT, NEW_HEAD, post_pull_request, task_with_checks, wanted,
};
use crate::runs::{get, post_run, project_of, started_run};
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
    let requests = get(&server, &token, "/try/requests").await;
    assert_eq!(requests.status(), StatusCode::NOT_FOUND);
    let merge = post(
        &server,
        &token,
        "/try/github/pulls/12/merge",
        &json!({ "merge_commit_sha": MERGE_COMMIT }),
    )
    .await;
    assert_eq!(merge.status(), StatusCode::NOT_FOUND);
    let push = put(
        &server,
        &token,
        "/try/github/branches/TEN-301",
        &json!({ "sha": HEAD }),
    )
    .await;
    assert_eq!(push.status(), StatusCode::NOT_FOUND);
}

async fn put(server: &TestServer, token: &Token, path: &str, body: &Value) -> reqwest::Response {
    reqwest::Client::new()
        .put(server.url(path))
        .bearer_auth(token.expose())
        .json(body)
        .send()
        .await
        .unwrap()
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
async fn the_job_of_a_run_is_shown_as_json() {
    let (server, token) = try_server().await;
    let (_, name) = started_run(&server, &token).await;

    let shown = get(&server, &token, &format!("/try/jobs/{name}")).await;

    assert_eq!(shown.status(), StatusCode::OK);
    let job: Value = shown.json().await.unwrap();
    assert_eq!(job["metadata"]["name"], name);
    assert!(!job.to_string().contains("__ARCHIVE_"));
}

#[tokio::test]
async fn a_check_run_of_any_sha_has_a_job_when_the_fake_github_serves_a_tenbox_yaml() {
    let (server, token) = try_server().await;
    server.github.install_every_repo();
    server.github.answer_every_sha_with_a_tenbox_yaml();
    let project = project_of(&server, &token).await;

    let created = post_run(
        &server,
        &token,
        &json!({
            "project": project,
            "task": "TEN-1",
            "kind": "check-run",
            "sha": HEAD,
        }),
    )
    .await;

    assert_eq!(created.status(), StatusCode::CREATED);
    let run: Value = created.json().await.unwrap();
    let name = run["name"].as_str().unwrap();
    let job: Value = get(&server, &token, &format!("/try/jobs/{name}"))
        .await
        .json()
        .await
        .unwrap();
    assert!(!job.to_string().contains("__ARCHIVE_"));
}

#[tokio::test]
async fn showing_an_unknown_job_is_not_found() {
    let (server, token) = try_server().await;
    let shown = get(&server, &token, "/try/jobs/no-such-job").await;
    assert_eq!(shown.status(), StatusCode::NOT_FOUND);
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

async fn opened_pull_request(server: &TestServer, token: &Token) {
    let project = task_with_checks(server, token, Some("Open the PR from Tenport")).await;
    let opened = post_pull_request(server, token, wanted(&project, "Adds it.\n", false)).await;
    assert_eq!(opened.status(), StatusCode::CREATED);
}

#[tokio::test]
async fn the_requests_show_what_tenport_sent_to_the_fakes() {
    let (server, token) = try_server().await;
    opened_pull_request(&server, &token).await;

    let requests: Vec<Value> = get(&server, &token, "/try/requests?service=github")
        .await
        .json()
        .await
        .unwrap();

    let pull = requests
        .iter()
        .find(|request| {
            request["method"] == "POST" && request["path"] == "/repos/enojen/tenport/pulls"
        })
        .unwrap();
    assert_eq!(pull["service"], "github");
    assert_eq!(pull["status"], 201);
    assert_eq!(pull["body"]["title"], "Open the PR from Tenport");
    assert!(pull["at"].is_string());
    assert!(
        requests
            .iter()
            .all(|request| request["service"] == "github")
    );
    let clickup: Vec<Value> = get(&server, &token, "/try/requests?service=clickup")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(clickup, Vec::<Value>::new());
}

#[tokio::test]
async fn an_unknown_service_is_a_bad_request() {
    let (server, token) = try_server().await;
    let requests = get(&server, &token, "/try/requests?service=gitlab").await;
    assert_eq!(requests.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn a_merge_shows_the_pull_request_merged_with_its_head_in_its_base() {
    let (server, token) = try_server().await;
    opened_pull_request(&server, &token).await;

    let merge = post(
        &server,
        &token,
        "/try/github/pulls/12/merge",
        &json!({ "merge_commit_sha": MERGE_COMMIT }),
    )
    .await;

    assert_eq!(merge.status(), StatusCode::NO_CONTENT);
    let pull = server.github.pull(12);
    assert_eq!(pull["merged"], true);
    assert_eq!(pull["state"], "closed");
    assert_eq!(pull["merge_commit_sha"], MERGE_COMMIT);
    post_webhook(&server, "pull_request", &pull_request_changed("closed", 12)).await;
    let merged = events_of_type(&server, "pr.merged").await;
    assert_eq!(merged[0]["merge_commit_sha"], MERGE_COMMIT);
    assert_eq!(merged[0]["head_in_base"], true);
}

#[tokio::test]
async fn a_merge_of_an_unknown_pull_request_is_not_found() {
    let (server, token) = try_server().await;
    let merge = post(
        &server,
        &token,
        "/try/github/pulls/12/merge",
        &json!({ "merge_commit_sha": MERGE_COMMIT }),
    )
    .await;
    assert_eq!(merge.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn a_pushed_branch_is_on_the_fake_github_and_moves_the_head_of_its_pull_request() {
    let (server, token) = try_server().await;
    opened_pull_request(&server, &token).await;

    let push = put(
        &server,
        &token,
        "/try/github/branches/TEN-301",
        &json!({ "sha": NEW_HEAD }),
    )
    .await;

    assert_eq!(push.status(), StatusCode::NO_CONTENT);
    assert_eq!(server.github.pull(12)["head"]["sha"], NEW_HEAD);
}

#[tokio::test]
async fn a_branch_with_a_slash_is_pushed_with_the_slash_written_as_percent_2f() {
    let (server, token) = try_server().await;
    let push = put(
        &server,
        &token,
        "/try/github/branches/feat%2F99",
        &json!({ "sha": HEAD }),
    )
    .await;
    assert_eq!(push.status(), StatusCode::NO_CONTENT);
    let requests: Vec<Value> = get(&server, &token, "/try/requests")
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(requests, Vec::<Value>::new());
    assert_eq!(server.github.branch("feat/99"), Some(HEAD.to_owned()));
}
