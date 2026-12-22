use std::future::Future;

use reqwest::{Method, RequestBuilder, Response, Url};
use serde_json::Value;
use tenport_server::accounts::Token;
use uuid::Uuid;

use crate::query_record::{self, CALL_HEADER, QueryRecord};
use crate::server::TestServer;

tokio::task_local! {
    static QUERY_RECORD_CALL: String;
}

pub async fn record_queries<F: Future>(server: &TestServer, call: F) -> (F::Output, QueryRecord) {
    query_record::install();
    let id = Uuid::now_v7().to_string();
    let output = QUERY_RECORD_CALL.scope(id.clone(), call).await;
    (output, query_record::take(&id, &server.db).await)
}

type Query<'a> = &'a [(&'a str, &'a str)];

fn url(server: &TestServer, path: &str, query: Query<'_>) -> Url {
    Url::parse_with_params(&server.url(path), query).unwrap()
}

fn request(method: Method, url: Url, token: &Token) -> RequestBuilder {
    let request = reqwest::Client::new()
        .request(method, url)
        .bearer_auth(token.expose());
    match QUERY_RECORD_CALL.try_with(Clone::clone) {
        Ok(call) => request.header(CALL_HEADER, call),
        Err(_) => request,
    }
}

async fn send(request: RequestBuilder) -> Response {
    request.send().await.unwrap()
}

pub async fn list_agents(server: &TestServer, token: &Token) -> Response {
    send(request(Method::GET, url(server, "/agents", &[]), token)).await
}

pub async fn add_agent(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/agents", &[]), token).json(body)).await
}

pub async fn write_login_by_name(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::PUT, url(server, "/agents/login", &[]), token).json(body)).await
}

pub async fn write_login(
    server: &TestServer,
    token: &Token,
    agent: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::PUT,
            url(server, &format!("/agents/{agent}/login"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn record_events(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/events", &[]), token).json(body)).await
}

pub async fn list_lanes(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(Method::GET, url(server, "/lanes", query), token)).await
}

pub async fn read_lane(
    server: &TestServer,
    token: &Token,
    lane: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/lanes/{lane}"), query),
        token,
    ))
    .await
}

pub async fn list_lane_events(
    server: &TestServer,
    token: &Token,
    lane: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/lanes/{lane}/events"), query),
        token,
    ))
    .await
}

pub async fn plan_phase(server: &TestServer, token: &Token, lane: &str, body: &Value) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/lanes/{lane}/phases"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn order_lane_tasks(
    server: &TestServer,
    token: &Token,
    lane: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/lanes/{lane}/task-orders"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn add_lane_task(
    server: &TestServer,
    token: &Token,
    lane: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/lanes/{lane}/tasks"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn me(server: &TestServer, token: &Token) -> Response {
    send(request(Method::GET, url(server, "/me", &[]), token)).await
}

pub async fn list_projects(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(Method::GET, url(server, "/projects", query), token)).await
}

pub async fn add_project(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/projects", &[]), token).json(body)).await
}

pub async fn list_secrets(server: &TestServer, token: &Token, project: &str) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/projects/{project}/secrets"), &[]),
        token,
    ))
    .await
}

pub async fn delete_secret(
    server: &TestServer,
    token: &Token,
    project: &str,
    name: &str,
) -> Response {
    send(request(
        Method::DELETE,
        url(server, &format!("/projects/{project}/secrets/{name}"), &[]),
        token,
    ))
    .await
}

pub async fn write_secret(
    server: &TestServer,
    token: &Token,
    project: &str,
    name: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::PUT,
            url(server, &format!("/projects/{project}/secrets/{name}"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn delete_tracker(server: &TestServer, token: &Token, project: &str) -> Response {
    send(request(
        Method::DELETE,
        url(server, &format!("/projects/{project}/tracker"), &[]),
        token,
    ))
    .await
}

pub async fn find_tracker(server: &TestServer, token: &Token, project: &str) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/projects/{project}/tracker"), &[]),
        token,
    ))
    .await
}

pub async fn write_tracker(
    server: &TestServer,
    token: &Token,
    project: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::PUT,
            url(server, &format!("/projects/{project}/tracker"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn list_pull_requests(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(
        Method::GET,
        url(server, "/pull-requests", query),
        token,
    ))
    .await
}

pub async fn open_pull_request(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/pull-requests", &[]), token).json(body)).await
}

pub async fn find_pull_request(
    server: &TestServer,
    token: &Token,
    number: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/pull-requests/{number}"), query),
        token,
    ))
    .await
}

pub async fn list_reports(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(Method::GET, url(server, "/reports", query), token)).await
}

pub async fn file_report(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/reports", &[]), token).json(body)).await
}

pub async fn read_report(server: &TestServer, token: &Token, report: &str) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/reports/{report}"), &[]),
        token,
    ))
    .await
}

pub async fn dismiss_report(
    server: &TestServer,
    token: &Token,
    report: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/reports/{report}/dismiss"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn open_issue(server: &TestServer, token: &Token, report: &str) -> Response {
    send(request(
        Method::POST,
        url(server, &format!("/reports/{report}/issue"), &[]),
        token,
    ))
    .await
}

pub async fn list_runs(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(Method::GET, url(server, "/runs", query), token)).await
}

pub async fn start_run(server: &TestServer, token: &Token, body: &Value) -> Response {
    send(request(Method::POST, url(server, "/runs", &[]), token).json(body)).await
}

pub async fn stop_run(server: &TestServer, token: &Token, name: &str) -> Response {
    send(request(
        Method::DELETE,
        url(server, &format!("/runs/{name}"), &[]),
        token,
    ))
    .await
}

pub async fn find_run(server: &TestServer, token: &Token, name: &str) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/runs/{name}"), &[]),
        token,
    ))
    .await
}

pub async fn read_log(
    server: &TestServer,
    token: &Token,
    name: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/runs/{name}/log"), query),
        token,
    ))
    .await
}

pub async fn create_task(
    server: &TestServer,
    token: &Token,
    query: Query<'_>,
    body: &Value,
) -> Response {
    send(request(Method::POST, url(server, "/tasks", query), token).json(body)).await
}

pub async fn delete_task(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::DELETE,
        url(server, &format!("/tasks/{task}"), query),
        token,
    ))
    .await
}

pub async fn read_task(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/tasks/{task}"), query),
        token,
    ))
    .await
}

pub async fn list_task_events(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/tasks/{task}/events"), query),
        token,
    ))
    .await
}

pub async fn pass_gate(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
    body: &Value,
) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/tasks/{task}/gate"), query),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn fold_task(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/tasks/{task}/state"), query),
        token,
    ))
    .await
}

pub async fn start_next_step(
    server: &TestServer,
    token: &Token,
    task: &str,
    query: Query<'_>,
) -> Response {
    send(request(
        Method::POST,
        url(server, &format!("/tasks/{task}/next"), query),
        token,
    ))
    .await
}

pub async fn push_branch(
    server: &TestServer,
    token: &Token,
    branch: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::PUT,
            url(server, &format!("/try/github/branches/{branch}"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn merge_pull_request(
    server: &TestServer,
    token: &Token,
    number: &str,
    body: &Value,
) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/try/github/pulls/{number}/merge"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn show_job(server: &TestServer, token: &Token, name: &str) -> Response {
    send(request(
        Method::GET,
        url(server, &format!("/try/jobs/{name}"), &[]),
        token,
    ))
    .await
}

pub async fn end_job(server: &TestServer, token: &Token, name: &str, body: &Value) -> Response {
    send(
        request(
            Method::POST,
            url(server, &format!("/try/jobs/{name}"), &[]),
            token,
        )
        .json(body),
    )
    .await
}

pub async fn list_fake_requests(server: &TestServer, token: &Token, query: Query<'_>) -> Response {
    send(request(
        Method::GET,
        url(server, "/try/requests", query),
        token,
    ))
    .await
}

pub async fn tick(server: &TestServer, token: &Token) -> Response {
    send(request(Method::POST, url(server, "/try/tick", &[]), token)).await
}

pub async fn follow_link(server: &TestServer, token: &Token, link: &str) -> Response {
    send(request(
        Method::GET,
        Url::parse(&server.url(link)).unwrap(),
        token,
    ))
    .await
}

pub async fn health(server: &TestServer) -> Response {
    send(reqwest::Client::new().get(server.url("/health"))).await
}

pub async fn receive_github_webhook(
    server: &TestServer,
    event: &str,
    signature: Option<&str>,
    payload: &Value,
) -> Response {
    let mut request = reqwest::Client::new()
        .post(server.url("/github/webhook"))
        .header("x-github-event", event)
        .header("x-github-delivery", "72d3162e-cc78-11e3-81ab-4c9367dc0958")
        .json(payload);
    if let Some(signature) = signature {
        request = request.header("x-hub-signature-256", signature);
    }
    send(request).await
}

pub async fn run_credential(server: &TestServer, injector_token: &str, body: &Value) -> Response {
    let request = reqwest::Client::new()
        .post(server.url("/run-credentials"))
        .bearer_auth(injector_token)
        .json(body);
    send(request).await
}

#[cfg(test)]
mod tests;
