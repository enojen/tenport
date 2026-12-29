use reqwest::StatusCode;
use serde_json::{Value, json};
use tenport_server::accounts::Role;
use tenport_server::cluster::JobName;
use tenport_server::events::{self, Actor, Event};
use tenport_server::projects::ProjectId;
use tenport_server::runs::{ClassName, RunKind, RunName, RunStarted, RunsEvent};
use tenport_server::tasks::TaskId;

use crate::client;
use crate::runs::project_of;
use crate::server::TestServer;

const SHA: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[tokio::test]
async fn a_run_of_kind_try_agent_is_refused_because_tenport_starts_no_try_agent() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    let body = json!({
        "kind": "try-agent",
        "project": project,
        "task": "TEN-301",
        "sha": SHA,
        "runtime": "project-runtime-ten-301-1213-101500",
        "prompt": "Try it.",
    });

    let response = client::start_run(&server, &token, &body).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    let problem: Value = response.json().await.unwrap();
    assert_eq!(problem["code"], "bad-request");
    assert!(
        problem["detail"]
            .as_str()
            .unwrap()
            .contains("starts no try agent"),
        "{problem}"
    );
    assert!(server.cluster.jobs().is_empty());
}

#[tokio::test]
async fn a_stored_run_of_kind_try_agent_is_still_listed_and_read() {
    let server = TestServer::start().await;
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(&server, &token).await;
    let started = RunStarted {
        project: ProjectId::parse(&project).unwrap(),
        task: TaskId::parse("TEN-301").unwrap(),
        run: RunName::from(JobName::new("try-agent-ten-301-1213-101500")),
        kind: RunKind::TryAgent,
        command: None,
        class: ClassName::parse("build").unwrap(),
        agent: None,
        build_image: false,
    };
    let event = Event::Runs(RunsEvent::RunStarted(started));
    events::append(&server.db, Actor::Server, event)
        .await
        .unwrap();

    let listed = client::list_runs(
        &server,
        &token,
        &[("project", &project), ("task", "TEN-301")],
    )
    .await;

    assert_eq!(listed.status(), StatusCode::OK);
    let list: Value = listed.json().await.unwrap();
    assert_eq!(list[0]["kind"], "try-agent");
    let read = client::find_run(&server, &token, "try-agent-ten-301-1213-101500").await;
    assert_eq!(read.status(), StatusCode::OK);
    let run: Value = read.json().await.unwrap();
    assert_eq!(run["kind"], "try-agent");
}
