use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::{FakeCluster, JobName, PodName, SecretName};
use tenport_server::run_credentials::RunCredentialKey;

use crate::runs::{post_run, project_of};
use crate::server::{INJECTOR_TOKEN, RUN_CREDENTIAL_KEY, TestServer};

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

const MANIFEST: &str = "id: \"0bh4gb\"
project: demo
checks:
  full:
    test: \"true\"
";

const COMPOSE: &str = "services:
  demo:
    build: .
    ports:
      - \"18080:8080\"
";

const PROMPT: &str =
    "Try the running project of task TEN-301.\nRun `tenbox try show TEN-301` first.";

async fn server_with_runtime_files() -> (TestServer, Token, String) {
    let server = TestServer::start().await;
    server.github.install("enojen/tenport");
    server.github.add_manifest(SHA, MANIFEST);
    server.github.add_compose(SHA, COMPOSE);
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    (server, token, project)
}

async fn started_runtime(server: &TestServer, token: &Token, project: &str) -> String {
    let body =
        json!({ "kind": "project-runtime", "project": project, "task": "TEN-301", "sha": SHA });
    let response = post_run(server, token, &body).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let run: Value = response.json().await.unwrap();
    run["name"].as_str().unwrap().to_owned()
}

fn try_agent(project: &str, task: &str, runtime: &str) -> Value {
    json!({
        "kind": "try-agent",
        "project": project,
        "task": task,
        "sha": SHA,
        "runtime": runtime,
        "prompt": PROMPT,
    })
}

#[tokio::test]
async fn a_try_agent_is_refused_when_its_project_runtime_is_not_ready() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = started_runtime(&server, &token, &project).await;

    let response = post_run(&server, &token, &try_agent(&project, "TEN-301", &runtime)).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem: Value = response.json().await.unwrap();
    assert!(
        problem["detail"].as_str().unwrap().contains("not ready"),
        "{problem}"
    );
    assert!(server.cluster.jobs().is_empty());
}

#[tokio::test]
async fn a_try_agent_is_refused_when_the_project_runtime_belongs_to_another_task() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = started_runtime(&server, &token, &project).await;
    server
        .cluster
        .set_project_runtime_ready(&PodName::new(runtime.as_str()));

    let response = post_run(&server, &token, &try_agent(&project, "TEN-302", &runtime)).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert!(server.cluster.jobs().is_empty());
}

async fn ready_runtime(server: &TestServer, token: &Token, project: &str) -> String {
    let runtime = started_runtime(server, token, project).await;
    server
        .cluster
        .set_project_runtime_ready(&PodName::new(runtime.as_str()));
    runtime
}

async fn started_try_agent(server: &TestServer, token: &Token, body: &Value) -> Value {
    let response = post_run(server, token, body).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    response.json().await.unwrap()
}

fn try_agent_job(server: &TestServer) -> k8s_openapi::api::batch::v1::Job {
    server.cluster.jobs().remove(0)
}

fn box_env(job: &k8s_openapi::api::batch::v1::Job) -> Vec<k8s_openapi::api::core::v1::EnvVar> {
    let pod = job.spec.as_ref().unwrap().template.spec.as_ref().unwrap();
    pod.containers[0].env.clone().unwrap()
}

fn env_value(job: &k8s_openapi::api::batch::v1::Job, name: &str) -> String {
    let env = box_env(job);
    let found = env.iter().find(|entry| entry.name == name).unwrap();
    found.value.clone().unwrap()
}

fn env_secret(job: &k8s_openapi::api::batch::v1::Job, name: &str) -> String {
    let env = box_env(job);
    let found = env.iter().find(|entry| entry.name == name).unwrap();
    let source = found.value_from.as_ref().unwrap();
    source.secret_key_ref.as_ref().unwrap().name.clone()
}

#[tokio::test]
async fn a_try_agent_job_is_filled_with_the_sha_the_runtime_addresses_the_prompt_and_its_secrets() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;

    let run = started_try_agent(&server, &token, &try_agent(&project, "TEN-301", &runtime)).await;

    let job = try_agent_job(&server);
    let name = run["name"].as_str().unwrap();
    assert!(name.starts_with("try-agent-ten-301-"), "{name}");
    let labels = job.metadata.labels.as_ref().unwrap();
    assert_eq!(labels["kind"], "try-agent");
    assert_eq!(labels["app.kubernetes.io/managed-by"], "tenport");
    assert_eq!(env_value(&job, "TENBOX_SHA"), SHA);
    let host = format!("{runtime}.tenbox.svc.cluster.local");
    assert_eq!(
        env_value(&job, "TENBOX_ADDRESS"),
        format!("http://{host}:7700")
    );
    assert_eq!(
        env_value(&job, "TENBOX_SIDECAR"),
        format!("http://{host}:7701")
    );
    assert_eq!(env_value(&job, "TENBOX_PROMPT"), PROMPT);
    assert_eq!(env_secret(&job, "TENPORT_TOKEN"), format!("{name}-token"));
    assert_eq!(
        env_secret(&job, "TENBOX_CLONE_TOKEN"),
        format!("{name}-placeholder")
    );
    assert!(env_secret(&job, "CLAUDE_CREDENTIALS").starts_with("agent-"));
    assert!(
        box_env(&job)
            .iter()
            .all(|entry| entry.name != "GITHUB_TOKEN")
    );
}

#[tokio::test]
async fn a_prompt_with_placeholders_of_the_template_reaches_the_job_unchanged() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;
    let mut body = try_agent(&project, "TEN-301", &runtime);
    body["prompt"] = json!("line one\n  line two: __SHA__ __ADDRESS__\n- three");

    started_try_agent(&server, &token, &body).await;

    let prompt = env_value(&try_agent_job(&server), "TENBOX_PROMPT");
    assert_eq!(prompt, "line one\n  line two: __SHA__ __ADDRESS__\n- three");
}

#[tokio::test]
async fn a_try_agent_gets_a_network_policy_that_goes_with_its_job() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;

    let run = started_try_agent(&server, &token, &try_agent(&project, "TEN-301", &runtime)).await;

    let policies = server.cluster.job_network_policies();
    assert_eq!(policies.len(), 1);
    let (policy, owner) = &policies[0];
    let name = run["name"].as_str().unwrap();
    assert_eq!(policy.metadata.name.as_deref(), Some(name));
    assert_eq!(owner.name, JobName::new(name));
    assert_eq!(owner.uid, FakeCluster::uid_of(&owner.name));
}

#[tokio::test]
async fn the_placeholder_of_a_try_agent_gives_a_token_that_only_reads_the_contents() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;
    let run = started_try_agent(&server, &token, &try_agent(&project, "TEN-301", &runtime)).await;
    let job = JobName::new(run["name"].as_str().unwrap());
    let secret = SecretName::new(format!("{}-placeholder", job.as_str()));
    let placeholder =
        RunCredentialKey::new(RUN_CREDENTIAL_KEY).placeholder(&FakeCluster::uid_of(&job));
    assert_eq!(
        server.cluster.secret(&secret),
        Some([("placeholder".to_owned(), placeholder.clone())].into())
    );

    let response = reqwest::Client::new()
        .post(server.url("/run-credentials"))
        .bearer_auth(INJECTOR_TOKEN)
        .json(&json!({ "placeholder": placeholder, "host": "api.github.com" }))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::OK);
    let permissions: Vec<Value> = server
        .github
        .mints()
        .into_iter()
        .map(|mint| mint["permissions"].clone())
        .collect();
    assert!(!permissions.is_empty());
    assert!(
        permissions
            .iter()
            .all(|each| each == &json!({ "contents": "read" }))
    );
}

fn memory_limit(job: &k8s_openapi::api::batch::v1::Job) -> String {
    let pod = job.spec.as_ref().unwrap().template.spec.as_ref().unwrap();
    let limits = pod.containers[0]
        .resources
        .as_ref()
        .unwrap()
        .limits
        .as_ref()
        .unwrap();
    limits["memory"].0.clone()
}

#[tokio::test]
async fn a_try_agent_takes_the_build_class_when_the_request_names_none() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;

    let run = started_try_agent(&server, &token, &try_agent(&project, "TEN-301", &runtime)).await;

    assert_eq!(memory_limit(&try_agent_job(&server)), "2Gi");
    let state = run_state(&server, &token, &run).await;
    assert_eq!(state["class"], "build");
    assert_eq!(state["kind"], "try-agent");
}

#[tokio::test]
async fn a_try_agent_takes_the_class_that_the_request_names() {
    let (server, token, project) = server_with_runtime_files().await;
    let runtime = ready_runtime(&server, &token, &project).await;
    let mut body = try_agent(&project, "TEN-301", &runtime);
    body["class"] = json!("heavy");

    let run = started_try_agent(&server, &token, &body).await;

    assert_eq!(memory_limit(&try_agent_job(&server)), "3Gi");
    assert_eq!(run_state(&server, &token, &run).await["class"], "heavy");
}

async fn run_state(server: &TestServer, token: &Token, run: &Value) -> Value {
    reqwest::Client::new()
        .get(server.url(&format!("/runs/{}", run["name"].as_str().unwrap())))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap()
}
