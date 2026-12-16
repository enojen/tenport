use k8s_openapi::api::core::v1::{Container, Pod};
use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::{FakeCluster, JobPhase, PodName, SecretName};

use crate::runs::{build, post_run, project_of};
use crate::server::{REGISTRY, SIDECAR_IMAGE, TestServer, buildkitd};

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

const MANIFEST: &str = "id: \"0bh4gb\"
project: demo
checks:
  full:
    test: \"true\"
try:
  database:
    service: demo
    path: /data/demo.db
";

const COMPOSE: &str = "services:
  demo:
    build: .
    ports:
      - \"18080:8080\"
    environment:
      DATABASE_URL: postgres://postgres:demo@db:5432/postgres
    healthcheck:
      test: [\"CMD\", \"true\"]
      interval: 2s
      timeout: 3s
      retries: 20
  db:
    image: postgres:16
    environment:
      POSTGRES_PASSWORD: demo
    ports:
      - \"5432:5432\"
";

fn project_runtime(project: &str) -> Value {
    json!({ "kind": "project-runtime", "project": project, "task": "TEN-301", "sha": SHA })
}

async fn server_with_project_runtime_files() -> (TestServer, Token, String) {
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

async fn started(server: &TestServer, token: &Token, project: &str) -> String {
    let response = post_run(server, token, &project_runtime(project)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let run: Value = response.json().await.unwrap();
    run["name"].as_str().unwrap().to_owned()
}

fn pod_of(server: &TestServer, run: &str) -> Pod {
    server
        .cluster
        .project_runtime(&PodName::new(run))
        .unwrap()
        .pod
}

fn container<'a>(containers: &'a [Container], name: &str) -> &'a Container {
    containers.iter().find(|c| c.name == name).unwrap()
}

async fn get_run(server: &TestServer, token: &str, run: &str) -> reqwest::Response {
    reqwest::Client::new()
        .get(server.url(&format!("/runs/{run}")))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}

async fn delete_run(server: &TestServer, token: &str, run: &str) -> reqwest::Response {
    reqwest::Client::new()
        .delete(server.url(&format!("/runs/{run}")))
        .bearer_auth(token)
        .send()
        .await
        .unwrap()
}

async fn problem_detail(response: reqwest::Response) -> String {
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem: Value = response.json().await.unwrap();
    problem["detail"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_project_runtime_makes_a_pod_and_a_service_from_the_template_and_compose_yaml() {
    let (server, token, project) = server_with_project_runtime_files().await;

    let run = started(&server, &token, &project).await;

    let objects = server
        .cluster
        .project_runtime(&PodName::new(run.as_str()))
        .unwrap();
    assert_eq!(objects.service.metadata.name.as_deref(), Some(run.as_str()));
    let spec = objects.pod.spec.as_ref().unwrap();
    let image = format!("{REGISTRY}/Tenport:{SHA}");
    let project_container = container(&spec.containers, "project");
    assert_eq!(project_container.image.as_deref(), Some(image.as_str()));
    let env = project_container.env.as_ref().unwrap();
    assert_eq!(env[0].name, "DATABASE_URL");
    assert_eq!(
        env[0].value.as_deref(),
        Some("postgres://postgres:demo@db:5432/postgres")
    );
    let probe = project_container.readiness_probe.as_ref().unwrap();
    assert_eq!(probe.period_seconds, Some(2));
    assert_eq!(probe.failure_threshold, Some(20));
    let db = container(spec.init_containers.as_ref().unwrap(), "db");
    assert_eq!(db.image.as_deref(), Some("postgres:16"));
    let aliases = &spec.host_aliases.as_ref().unwrap()[0];
    assert_eq!(aliases.ip, "127.0.0.1");
    assert_eq!(aliases.hostnames.as_ref().unwrap(), &["demo", "db"]);
    let sidecar = container(&spec.containers, "try-sidecar");
    assert_eq!(sidecar.image.as_deref(), Some(SIDECAR_IMAGE));
    assert_eq!(
        sidecar.args.as_ref().unwrap(),
        &[
            "--project",
            "127.0.0.1:8080",
            "--database",
            "sqlite:///data/demo.db"
        ]
    );
    assert_eq!(spec.volumes.as_ref().unwrap()[0].name, "try-database");
    let mount = &project_container.volume_mounts.as_ref().unwrap()[0];
    assert_eq!(mount.mount_path, "/data");
    assert_ne!(mount.read_only, Some(true));
    let sidecar_mount = &sidecar.volume_mounts.as_ref().unwrap()[0];
    assert_eq!(sidecar_mount.mount_path, "/data");
    assert_eq!(sidecar_mount.read_only, Some(true));
    assert!(server.cluster.jobs().is_empty());
}

#[tokio::test]
async fn a_project_runtime_with_no_try_database_mounts_nothing_and_a_secret_is_not_made() {
    let server = TestServer::start().await;
    server.github.install("enojen/tenport");
    server.github.add_compose(SHA, COMPOSE);
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;

    let run = started(&server, &token, &project).await;

    let pod = pod_of(&server, &run);
    let spec = pod.spec.as_ref().unwrap();
    let sidecar = container(&spec.containers, "try-sidecar");
    assert_eq!(
        sidecar.args.as_ref().unwrap(),
        &["--project", "127.0.0.1:8080"]
    );
    assert!(spec.volumes.is_none());
    assert!(
        server
            .cluster
            .secret(&SecretName::new(format!("{run}-token")))
            .is_none()
    );
}

#[tokio::test]
async fn a_compose_key_outside_the_subset_is_refused_and_no_pod_is_made() {
    let (server, token, project) = server_with_project_runtime_files().await;
    server.github.add_compose(
        SHA,
        "services:\n  demo:\n    build: .\n    volumes: [\"a:/b\"]\n",
    );

    let detail = problem_detail(post_run(&server, &token, &project_runtime(&project)).await).await;

    assert!(
        detail.contains("demo") && detail.contains("volumes"),
        "{detail}"
    );
    assert!(server.cluster.project_runtimes().is_empty());
}

#[tokio::test]
async fn a_compose_yaml_with_no_build_service_or_no_port_is_refused() {
    let (server, token, project) = server_with_project_runtime_files().await;
    server
        .github
        .add_compose(SHA, "services:\n  db:\n    image: postgres:16\n");
    let no_project =
        problem_detail(post_run(&server, &token, &project_runtime(&project)).await).await;
    server
        .github
        .add_compose(SHA, "services:\n  demo:\n    build: .\n");
    let no_port = problem_detail(post_run(&server, &token, &project_runtime(&project)).await).await;

    assert!(no_project.contains("no service with build"), "{no_project}");
    assert!(no_port.contains("no port"), "{no_port}");
    assert!(server.cluster.project_runtimes().is_empty());
}

#[tokio::test]
async fn a_project_runtime_does_not_take_what_is_not_its_own() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let mut body = project_runtime(&project);
    body["command"] = json!(["tenbox", "build", "TEN-301"]);
    body["build_image"] = json!(true);

    let detail = problem_detail(post_run(&server, &token, &body).await).await;

    assert!(
        detail.contains("command") && detail.contains("build_image"),
        "{detail}"
    );
}

#[tokio::test]
async fn the_run_has_no_address_before_its_pod_is_ready_and_two_urls_after() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let run = started(&server, &token, &project).await;

    let before: Value = get_run(&server, token.expose(), &run)
        .await
        .json()
        .await
        .unwrap();
    server
        .cluster
        .set_project_runtime_ready(&PodName::new(run.as_str()));
    let after: Value = get_run(&server, token.expose(), &run)
        .await
        .json()
        .await
        .unwrap();

    assert_eq!(before["kind"], "project-runtime");
    assert_eq!(before["phase"], "Running");
    assert!(before["address"].is_null() && before["sidecar"].is_null());
    let host = format!("{run}.tenbox.svc.cluster.local");
    assert_eq!(after["address"], format!("http://{host}:7700"));
    assert_eq!(after["sidecar"], format!("http://{host}:7701"));
}

#[tokio::test]
async fn deleting_the_run_removes_the_pod_and_records_it_stopped() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let run = started(&server, &token, &project).await;

    let response = delete_run(&server, token.expose(), &run).await;
    let again = delete_run(&server, token.expose(), &run).await;

    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(again.status(), StatusCode::NO_CONTENT);
    assert!(server.cluster.project_runtimes().is_empty());
    let state: Value = get_run(&server, token.expose(), &run)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(state["phase"], "Succeeded");
    assert_eq!(state["reason"], "Stopped");
}

#[tokio::test]
async fn a_second_project_runtime_of_one_task_in_the_same_second_answers_conflict() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let mut statuses = Vec::new();

    for _ in 0..5 {
        let first = post_run(&server, &token, &project_runtime(&project)).await;
        let second = post_run(&server, &token, &project_runtime(&project)).await;
        statuses.extend([first.status(), second.status()]);
        if second.status() != StatusCode::CREATED {
            let body: Value = second.json().await.unwrap();
            assert_eq!(body["code"], "conflict");
            break;
        }
    }

    assert!(
        statuses
            .iter()
            .all(|s| *s != StatusCode::INTERNAL_SERVER_ERROR)
    );
    assert!(statuses.contains(&StatusCode::CONFLICT));
}

async fn worker_run_token(server: &TestServer, token: &Token, project: &str, task: &str) -> String {
    let mut body = build(project);
    body["task"] = json!(task);
    body["command"] = json!(["tenbox", "build", task]);
    let run: Value = post_run(server, token, &body).await.json().await.unwrap();
    let secret = SecretName::new(format!("{}-token", run["name"].as_str().unwrap()));
    server.cluster.secret(&secret).unwrap()["token"].clone()
}

#[tokio::test]
async fn the_run_token_of_the_same_task_starts_reads_and_removes_a_project_runtime() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let run_token = worker_run_token(&server, &token, &project, "TEN-301").await;

    let response = reqwest::Client::new()
        .post(server.url("/runs"))
        .bearer_auth(&run_token)
        .json(&project_runtime(&project))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    let run: Value = response.json().await.unwrap();
    let run = run["name"].as_str().unwrap();
    let read = get_run(&server, &run_token, run).await;
    let removed = delete_run(&server, &run_token, run).await;

    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(removed.status(), StatusCode::NO_CONTENT);
    assert!(server.cluster.project_runtimes().is_empty());
}

#[tokio::test]
async fn the_run_token_of_another_task_starts_reads_and_removes_nothing_of_this_one() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let run = started(&server, &token, &project).await;
    let other_token = worker_run_token(&server, &token, &project, "TEN-302").await;

    let start = reqwest::Client::new()
        .post(server.url("/runs"))
        .bearer_auth(&other_token)
        .json(&project_runtime(&project))
        .send()
        .await
        .unwrap();
    let read = get_run(&server, &other_token, &run).await;
    let removed = delete_run(&server, &other_token, &run).await;

    assert_eq!(start.status(), StatusCode::FORBIDDEN);
    assert_eq!(read.status(), StatusCode::FORBIDDEN);
    assert_eq!(removed.status(), StatusCode::FORBIDDEN);
    assert_eq!(server.cluster.project_runtimes().len(), 1);
}

#[tokio::test]
async fn a_run_token_reaches_no_run_that_is_not_a_project_runtime() {
    let (server, token, project) = server_with_project_runtime_files().await;
    worker_run_token(&server, &token, &project, "TEN-301").await;
    let jobs = server.cluster.jobs();
    let job = jobs[0].metadata.name.clone().unwrap();
    let run_token = server
        .cluster
        .secret(&SecretName::new(format!("{job}-token")))
        .unwrap()["token"]
        .clone();

    let read = get_run(&server, &run_token, &job).await;
    let removed = delete_run(&server, &run_token, &job).await;

    assert_eq!(read.status(), StatusCode::FORBIDDEN);
    assert_eq!(removed.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn a_pod_that_ended_is_removed_and_its_run_finished_at_the_tick() {
    let cluster = FakeCluster::default();
    cluster.set_scale(&buildkitd(), 0);
    let server = TestServer::start_in_try_mode(cluster).await;
    server.github.install("enojen/tenport");
    server.github.add_compose(SHA, COMPOSE);
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    let run = started(&server, &token, &project).await;
    server.cluster.end_project_runtime(
        &PodName::new(run.as_str()),
        JobPhase::Failed,
        Some("DeadlineExceeded"),
    );

    let tick: Value = reqwest::Client::new()
        .post(server.url("/try/tick"))
        .bearer_auth(token.expose())
        .json(&json!({}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();

    assert_eq!(tick["finished_runs"], 1);
    assert!(server.cluster.project_runtimes().is_empty());
    let state: Value = get_run(&server, token.expose(), &run)
        .await
        .json()
        .await
        .unwrap();
    assert_eq!(state["phase"], "Failed");
    assert_eq!(state["reason"], "DeadlineExceeded");
}

#[tokio::test]
async fn the_service_and_the_policy_of_a_project_runtime_select_the_pods_of_its_project_only() {
    let (server, token, project) = server_with_project_runtime_files().await;

    let run = started(&server, &token, &project).await;

    let objects = server
        .cluster
        .project_runtime(&PodName::new(run.as_str()))
        .unwrap();
    let service = objects.service.spec.unwrap().selector.unwrap();
    assert_eq!(service.get("project-id"), Some(&project));
    let policy = objects.network_policy.spec.unwrap();
    let pods = policy.pod_selector.unwrap().match_labels.unwrap();
    assert_eq!(pods.get("project-id"), Some(&project));
    let from = policy.ingress.unwrap()[0].from.clone().unwrap();
    let agents = from[0].pod_selector.clone().unwrap().match_labels.unwrap();
    assert_eq!(agents.get("project-id"), Some(&project));
}

#[tokio::test]
async fn a_second_project_runtime_of_a_task_takes_the_place_of_the_first() {
    let (server, token, project) = server_with_project_runtime_files().await;
    let run_token = worker_run_token(&server, &token, &project, "TEN-301").await;
    let start = || {
        reqwest::Client::new()
            .post(server.url("/runs"))
            .bearer_auth(&run_token)
            .json(&project_runtime(&project))
            .send()
    };

    let first = start().await.unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    let second = start().await.unwrap();

    assert_eq!(first.status(), StatusCode::CREATED);
    assert_eq!(second.status(), StatusCode::CREATED);
    assert_eq!(server.cluster.project_runtimes().len(), 1);
}
