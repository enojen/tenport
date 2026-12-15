use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Map, Value, json};
use tenport_server::accounts::{self, Email, GithubLogin, NewUser, Role, Token};
use tenport_server::cluster::PodName;
use tenport_server::events::{self, Actor, Event};
use tenport_server::name::Name;
use tenport_server::projects::ProjectId;
use tenport_server::tasks::{CommitSha, GatePassed, TaskId, TasksEvent};

use crate::runs::{get, post_run, project_of};
use crate::server::TestServer;
use crate::tasks::post_events;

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

struct ClusterTask {
    server: TestServer,
    token: Token,
    project: String,
    next_event: u32,
}

fn event_id(n: u32) -> String {
    format!("019a8f2e-7c4b-7d21-9a3e-5b8c1d2e{n:04x}")
}

impl ClusterTask {
    async fn start(runs_on: &str) -> Self {
        let server = TestServer::start().await;
        server.github.install("enojen/tenport");
        server.github.add_manifest(SHA, MANIFEST);
        server.github.add_compose(SHA, COMPOSE);
        let token = user_with_email_and_agent(&server).await;
        let project = project_of(&server, &token).await;
        let mut task = Self {
            server,
            token,
            project,
            next_event: 1,
        };
        let started = json!({ "runs_on": runs_on, "base": "main", "branch": "TEN-301" });
        task.post("task.started", started).await;
        let scenarios = json!({ "scenarios": ["GET / answers 200"] });
        task.post("try.written", scenarios).await;
        task.write_gate_passed().await;
        task
    }

    async fn post(&mut self, kind: &str, fields: Value) -> StatusCode {
        let mut event = json!({
            "id": event_id(self.next_event),
            "at": "2026-12-15T10:00:00Z",
            "type": kind,
            "project": self.project,
            "task": "TEN-301",
        });
        self.next_event += 1;
        event
            .as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        post_events(&self.server, &self.token, json!([event]))
            .await
            .status()
    }

    async fn write_gate_passed(&self) {
        let passed = GatePassed {
            project: ProjectId::parse(&self.project).unwrap(),
            task: TaskId::parse("TEN-301").unwrap(),
            sha: Some(CommitSha::parse(SHA).unwrap()),
            fields: Map::new(),
        };
        let event = Event::Tasks(TasksEvent::GatePassed(passed));
        events::append(&self.server.db, Actor::Server, event)
            .await
            .unwrap();
    }

    async fn post_green_full_check(&mut self) {
        let check = json!({ "sha": SHA, "tier": "full", "ok": true, "summary": "all pass" });
        let status = self.post("check.finished", check).await;
        assert_eq!(status, StatusCode::OK);
    }

    async fn event_types(&self) -> Vec<String> {
        sqlx::query_scalar("select type from events where subject like '%TEN-301' order by rowid")
            .fetch_all(&self.server.db)
            .await
            .unwrap()
    }

    async fn count_of(&self, kind: &str) -> usize {
        let types = self.event_types().await;
        types.iter().filter(|found| *found == kind).count()
    }

    async fn post_next(&self) -> reqwest::Response {
        let path = format!("/tasks/TEN-301/next?project={}", self.project);
        reqwest::Client::new()
            .post(self.server.url(&path))
            .bearer_auth(self.token.expose())
            .send()
            .await
            .unwrap()
    }
}

async fn user_with_email_and_agent(server: &TestServer) -> Token {
    let new_user = NewUser {
        organization_name: Name::parse("Wegobi").unwrap(),
        name: Name::parse("Enes").unwrap(),
        email: Some(Email::parse("1+enojen@users.noreply.github.com").unwrap()),
        github: GithubLogin::parse("enojen").unwrap(),
        role: Role::Admin,
        token_name: Name::parse("test").unwrap(),
    };
    let token = accounts::add_user(&server.db, Actor::Server, new_user)
        .await
        .unwrap()
        .token;
    let response = reqwest::Client::new()
        .post(server.url("/agents"))
        .bearer_auth(token.expose())
        .json(&json!({ "kind": "claude-code", "name": "personal" }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::CREATED);
    token
}

async fn wait_for<T>(mut found: impl FnMut() -> Option<T>) -> T {
    for _ in 0..300 {
        if let Some(value) = found() {
            return value;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("it did not happen in time");
}

#[tokio::test]
async fn a_full_check_of_a_cluster_task_starts_one_project_runtime_and_a_second_starts_nothing() {
    let mut task = ClusterTask::start("cluster").await;

    task.post_green_full_check().await;
    let second = json!({ "sha": SHA, "tier": "full", "ok": true, "summary": "all pass" });
    task.post("check.finished", second).await;

    assert_eq!(task.server.cluster.project_runtimes().len(), 1);
    assert_eq!(task.count_of("step.run_started").await, 1);
}

#[tokio::test]
async fn a_full_check_of_a_local_task_starts_no_run() {
    let mut task = ClusterTask::start("local").await;

    task.post_green_full_check().await;

    assert!(task.server.cluster.project_runtimes().is_empty());
    assert!(task.server.cluster.jobs().is_empty());
    assert_eq!(task.count_of("step.run_started").await, 0);
}

#[tokio::test]
async fn the_project_runtime_that_becomes_ready_gets_a_try_agent() {
    let mut task = ClusterTask::start("cluster").await;
    task.post_green_full_check().await;
    let runtime = task.server.cluster.project_runtimes().remove(0);
    let pod = PodName::new(runtime.pod.metadata.name.as_deref().unwrap());

    task.server.cluster.set_project_runtime_ready(&pod);

    wait_for(|| task.server.cluster.jobs().first().cloned()).await;
    assert_eq!(task.count_of("step.run_started").await, 2);
}

#[tokio::test]
async fn a_project_runtime_that_is_not_ready_in_time_is_removed_and_the_worker_step_starts() {
    let mut task = ClusterTask::start("cluster").await;

    task.post_green_full_check().await;

    let jobs = wait_for(|| Some(task.server.cluster.jobs()).filter(|jobs| !jobs.is_empty())).await;
    let labels = jobs[0].metadata.labels.as_ref().unwrap();
    assert_eq!(labels["kind"], "worker-agent");
    assert_eq!(task.count_of("runtime.failed").await, 1);
    assert!(
        wait_for(|| Some(task.server.cluster.project_runtimes()).filter(Vec::is_empty))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_run_that_tenport_cannot_start_is_written_as_step_run_failed() {
    let mut task = ClusterTask::start("cluster").await;
    task.server.github.add_compose(SHA, "services: {}");

    task.post_green_full_check().await;

    assert_eq!(task.count_of("step.run_failed").await, 1);
    assert!(task.server.cluster.project_runtimes().is_empty());
}

#[tokio::test]
async fn a_run_post_for_a_step_that_tenport_started_is_refused_with_step_already_started() {
    let mut task = ClusterTask::start("cluster").await;
    task.post_green_full_check().await;
    let body = json!({
        "kind": "project-runtime",
        "project": task.project,
        "task": "TEN-301",
        "sha": SHA,
    });

    let response = post_run(&task.server, &task.token, &body).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "step-already-started");
    assert_eq!(task.server.cluster.project_runtimes().len(), 1);
}

#[tokio::test]
async fn the_next_endpoint_starts_the_check_run_of_a_chain_that_stopped() {
    let task = ClusterTask::start("cluster").await;

    let response = task.post_next().await;

    assert_eq!(response.status(), StatusCode::OK);
    let started: Value = response.json().await.unwrap();
    assert_eq!(started["step"], "check");
    assert!(started["run"].as_str().unwrap().starts_with("check-run-"));
    assert_eq!(task.count_of("step.run_started").await, 1);
}

#[tokio::test]
async fn the_next_endpoint_starts_nothing_while_a_run_is_running() {
    let task = ClusterTask::start("cluster").await;
    assert_eq!(task.post_next().await.status(), StatusCode::OK);

    let again = task.post_next().await;

    assert_eq!(again.status(), StatusCode::CONFLICT);
    let problem: Value = again.json().await.unwrap();
    assert_eq!(problem["code"], "machine-busy");
    assert_eq!(task.server.cluster.jobs().len(), 1);
}

#[tokio::test]
async fn the_next_endpoint_starts_nothing_for_a_local_task() {
    let task = ClusterTask::start("local").await;

    let response = task.post_next().await;

    assert_eq!(response.status(), StatusCode::OK);
    let started: Value = response.json().await.unwrap();
    assert!(started["run"].is_null());
    assert!(task.server.cluster.jobs().is_empty());
    let runs = get(
        &task.server,
        &task.token,
        &format!("/runs?project={}&task=TEN-301", task.project),
    )
    .await;
    let runs: Value = runs.json().await.unwrap();
    assert!(runs.as_array().unwrap().is_empty());
}
