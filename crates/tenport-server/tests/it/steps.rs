use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Map, Value, json};
use tenport_server::accounts::{self, Email, GithubLogin, NewUser, Role, Token};
use tenport_server::cluster::{FakeCluster, JobName, JobPhase, PodName};
use tenport_server::events::{self, Actor, Event};
use tenport_server::name::Name;
use tenport_server::projects::ProjectId;
use tenport_server::tasks::{CommitSha, GatePassed, TaskId, TasksEvent};

use crate::client;
use crate::runs::project_of;
use crate::server::{TestServer, buildkitd};

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const RUN_NAME_PERIOD: Duration = Duration::from_millis(1100);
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
        Self::start_with(runs_on, true).await
    }

    async fn start_with(runs_on: &str, scenarios: bool) -> Self {
        let mut task = Self::start_on(TestServer::start().await, runs_on).await;
        if scenarios {
            let written = json!({ "scenarios": ["GET / answers 200"] });
            task.post("try.written", written).await;
        }
        task.write_gate_passed().await;
        task
    }

    async fn start_with_a_worker_agent() -> Self {
        let cluster = FakeCluster::default();
        cluster.set_scale(&buildkitd(), 0);
        let server = TestServer::start_in_try_mode(cluster).await;
        let task = Self::start_on(server, "cluster").await;
        assert_eq!(task.post_next().await.status(), StatusCode::OK);
        task
    }

    async fn start_on(server: TestServer, runs_on: &str) -> Self {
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
        task
    }

    fn running_job(&self) -> JobName {
        let jobs = self.server.cluster.jobs();
        let last = jobs
            .iter()
            .filter_map(|job| job.metadata.name.as_deref())
            .max()
            .unwrap();
        JobName::new(last)
    }

    async fn end_worker_agent(&self) {
        self.server
            .cluster
            .set_phase(&self.running_job(), JobPhase::Succeeded);
        tokio::time::sleep(RUN_NAME_PERIOD).await;
        self.tick().await;
    }

    async fn tick(&self) {
        let tick = client::tick(&self.server, &self.token).await;
        assert_eq!(tick.status(), StatusCode::OK);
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
        client::record_events(&self.server, &self.token, &json!([event]))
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
        let query = [("project", self.project.as_str())];
        client::start_next_step(&self.server, &self.token, "TEN-301", &query).await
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
    let agent = json!({ "kind": "claude-code", "name": "personal" });
    let response = client::add_agent(server, &token, &agent).await;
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
    assert_eq!(task.count_of("step.run_failed").await, 0);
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
async fn a_try_agent_refused_while_a_job_runs_starts_when_that_job_ends() {
    let mut task = ClusterTask::start("cluster").await;
    assert_eq!(task.post_next().await.status(), StatusCode::OK);
    let job = JobName::new(
        task.server.cluster.jobs()[0]
            .metadata
            .name
            .as_deref()
            .unwrap(),
    );
    task.post_green_full_check().await;
    let runtime = task.server.cluster.project_runtimes().remove(0);
    let pod = PodName::new(runtime.pod.metadata.name.as_deref().unwrap());
    task.server.cluster.set_project_runtime_ready(&pod);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(task.server.cluster.jobs().len(), 1);

    task.server.cluster.set_phase(&job, JobPhase::Succeeded);

    wait_for(|| Some(task.server.cluster.jobs()).filter(|jobs| jobs.len() == 2)).await;
    assert_eq!(task.count_of("step.run_failed").await, 0);
    assert_eq!(task.count_of("runtime.failed").await, 0);
    assert_eq!(task.server.cluster.project_runtimes().len(), 1);
}

#[tokio::test]
async fn a_worker_run_refused_while_a_job_runs_starts_when_that_job_ends() {
    let mut task = ClusterTask::start_with("cluster", false).await;
    assert_eq!(task.post_next().await.status(), StatusCode::OK);
    let job = JobName::new(
        task.server.cluster.jobs()[0]
            .metadata
            .name
            .as_deref()
            .unwrap(),
    );
    task.post_green_full_check().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(task.server.cluster.jobs().len(), 1);

    task.server.cluster.set_phase(&job, JobPhase::Succeeded);

    wait_for(|| Some(task.server.cluster.jobs()).filter(|jobs| jobs.len() == 2)).await;
    assert_eq!(task.count_of("step.run_failed").await, 0);
}

#[tokio::test]
async fn a_run_that_a_job_keeps_refused_until_the_time_limit_is_written_as_step_run_failed() {
    let mut task = ClusterTask::start_with("cluster", false).await;
    assert_eq!(task.post_next().await.status(), StatusCode::OK);
    let job = task.server.cluster.jobs()[0].metadata.name.clone().unwrap();

    task.post_green_full_check().await;

    for _ in 0..300 {
        if task.count_of("step.run_failed").await == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(task.count_of("step.run_failed").await, 1);
    let reason: String = sqlx::query_scalar(
        "select json_extract(body, '$.reason') from events where type = 'step.run_failed'",
    )
    .fetch_one(&task.server.db)
    .await
    .unwrap();
    assert!(reason.contains(&job), "{reason}");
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

    let response = client::start_run(&task.server, &task.token, &body).await;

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
    let runs = client::list_runs(
        &task.server,
        &task.token,
        &[("project", &task.project), ("task", "TEN-301")],
    )
    .await;
    let runs: Value = runs.json().await.unwrap();
    assert!(runs.as_array().unwrap().is_empty());
}

#[tokio::test]
async fn a_worker_agent_that_ends_before_the_gate_is_replaced_until_three_ended_in_a_row() {
    let task = ClusterTask::start_with_a_worker_agent().await;

    task.end_worker_agent().await;
    task.tick().await;
    assert_eq!(task.server.cluster.jobs().len(), 2);
    task.end_worker_agent().await;
    assert_eq!(task.server.cluster.jobs().len(), 3);
    assert_eq!(task.count_of("step.run_failed").await, 0);

    task.end_worker_agent().await;
    task.tick().await;

    assert_eq!(task.server.cluster.jobs().len(), 3);
    assert_eq!(task.count_of("step.run_started").await, 3);
    assert_eq!(task.count_of("step.run_failed").await, 1);
}

#[tokio::test]
async fn an_answer_that_arrives_while_the_worker_agent_ends_starts_the_next_one() {
    let mut task = ClusterTask::start_with_a_worker_agent().await;
    let card = event_id(task.next_event);
    let question = json!({ "question": "Keep it?", "options": ["yes", "no"] });
    assert_eq!(task.post("card.opened", question).await, StatusCode::OK);
    task.end_worker_agent().await;
    assert_eq!(task.server.cluster.jobs().len(), 1);

    let answer = json!({ "card": card, "answer": "yes" });
    assert_eq!(task.post("card.answered", answer).await, StatusCode::OK);
    task.tick().await;

    assert_eq!(task.server.cluster.jobs().len(), 2);
    assert_eq!(task.count_of("step.run_failed").await, 0);
}

#[tokio::test]
async fn a_worker_agent_of_a_closed_task_is_not_replaced() {
    let mut task = ClusterTask::start_with_a_worker_agent().await;
    assert_eq!(task.post("task.closed", json!({})).await, StatusCode::OK);

    task.end_worker_agent().await;

    assert_eq!(task.server.cluster.jobs().len(), 1);
}

#[tokio::test]
async fn a_worker_agent_that_a_user_stopped_is_not_replaced() {
    let task = ClusterTask::start_with_a_worker_agent().await;
    let run = task.running_job();

    let stopped = client::stop_run(&task.server, &task.token, run.as_str()).await;
    assert!(stopped.status().is_success());
    task.tick().await;

    assert_eq!(task.count_of("step.run_started").await, 1);
    assert!(task.server.cluster.jobs().is_empty());
}
