use std::time::Duration;

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::{FakeCluster, JobName, JobPhase, SecretName};

use crate::pull_requests::{post_pull_request, task_with_checks, wanted};
use crate::runs::{build, post_run, project_of};
use crate::server::TestServer;
use crate::tracker::with_clickup_tracker;

const FIRST_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40";
const SECOND_ID: &str = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f41";

struct Started {
    project: String,
    run: String,
    run_token: String,
}

fn run_token_of(server: &TestServer, run: &str) -> String {
    let secret = SecretName::new(format!("{run}-token"));
    server.cluster.secret(&secret).unwrap()["token"].clone()
}

async fn start_run(server: &TestServer) -> (Token, Started) {
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = project_of(server, &token).await;
    let run: Value = post_run(server, &token, &build(&project))
        .await
        .json()
        .await
        .unwrap();
    let run = run["name"].as_str().unwrap().to_owned();
    let run_token = run_token_of(server, &run);
    (
        token,
        Started {
            project,
            run,
            run_token,
        },
    )
}

async fn wait_for_a_new_run_name() {
    tokio::time::sleep(Duration::from_millis(1100)).await;
}

fn note(id: &str, project: &str, task: &str) -> Value {
    json!({
        "id": id,
        "at": "2026-11-18T10:00:00Z",
        "type": "note.added",
        "project": project,
        "task": task,
        "text": "hello"
    })
}

async fn send(
    server: &TestServer,
    bearer: &str,
    method: &str,
    path: &str,
    body: &Value,
) -> Response {
    let client = reqwest::Client::new();
    let url = server.url(path);
    let request = match method {
        "POST" => client.post(url).json(body),
        _ => client.get(url),
    };
    request.bearer_auth(bearer).send().await.unwrap()
}

async fn problem_code(response: Response) -> String {
    let problem: Value = response.json().await.unwrap();
    problem["code"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn every_run_gets_its_own_run_token_in_a_secret_that_goes_with_the_job() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;

    let secret = SecretName::new(format!("{}-token", started.run));
    assert!(
        started.run_token.starts_with("tbxr_"),
        "{}",
        started.run_token
    );
    let owner = server.cluster.secret_owner(&secret).unwrap();
    let job = JobName::new(&started.run);
    assert_eq!(owner.name, job);
    assert_eq!(owner.uid, FakeCluster::uid_of(&job));
    let stored: Vec<String> =
        sqlx::query_scalar("select body from events where type = 'run_token.added'")
            .fetch_all(&server.db)
            .await
            .unwrap();
    assert_eq!(stored.len(), 1);
    assert!(!stored[0].contains(&started.run_token));
    let placeholder = SecretName::new(format!("{}-placeholder", started.run));
    assert!(server.cluster.secret(&placeholder).is_some());
}

#[tokio::test]
async fn a_run_token_sends_an_event_of_its_task_and_reads_the_events_of_its_task() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let events = json!([note(FIRST_ID, &started.project, "TEN-301")]);

    let sent = send(&server, &started.run_token, "POST", "/events", &events).await;

    assert_eq!(sent.status(), StatusCode::OK);
    assert_eq!(
        sent.json::<Value>().await.unwrap(),
        json!({ "stored": 1, "skipped": 0 })
    );
    let path = format!("/tasks/TEN-301/events?project={}", started.project);
    let read = send(&server, &started.run_token, "GET", &path, &json!(null)).await;
    assert_eq!(read.status(), StatusCode::OK);
    let read: Value = read.json().await.unwrap();
    assert_eq!(read.as_array().unwrap().len(), 1);
    assert_eq!(read[0]["id"], FIRST_ID);
    let actor: String = sqlx::query_scalar("select actor from events where id = ?")
        .bind(FIRST_ID)
        .fetch_one(&server.db)
        .await
        .unwrap();
    assert_eq!(actor, format!("run:{}", started.run));
}

#[tokio::test]
async fn a_run_token_is_refused_for_an_event_or_a_read_of_another_task_or_project() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let other_task = json!([note(FIRST_ID, &started.project, "TEN-302")]);
    let other_project = json!([note(SECOND_ID, "zzzzzz", "TEN-301")]);
    let mixed = json!([
        note(FIRST_ID, &started.project, "TEN-301"),
        note(SECOND_ID, &started.project, "TEN-302")
    ]);

    for body in [other_task, other_project, mixed] {
        let sent = send(&server, &started.run_token, "POST", "/events", &body).await;
        assert_eq!(sent.status(), StatusCode::FORBIDDEN);
        assert_eq!(problem_code(sent).await, "forbidden");
    }
    for path in [
        format!("/tasks/TEN-302/events?project={}", started.project),
        "/tasks/TEN-301/events?project=zzzzzz".to_owned(),
    ] {
        let read = send(&server, &started.run_token, "GET", &path, &json!(null)).await;
        assert_eq!(read.status(), StatusCode::FORBIDDEN);
    }
    let stored: i64 = sqlx::query_scalar("select count(*) from events where type = 'note.added'")
        .fetch_one(&server.db)
        .await
        .unwrap();
    assert_eq!(stored, 0);
}

#[tokio::test]
async fn a_run_token_starts_the_next_run_of_its_task_while_its_own_job_runs() {
    let server = TestServer::start().await;
    let (user, started) = start_run(&server).await;
    wait_for_a_new_run_name().await;

    let next = send(
        &server,
        &started.run_token,
        "POST",
        "/runs",
        &build(&started.project),
    )
    .await;

    assert_eq!(next.status(), StatusCode::CREATED);
    assert_eq!(server.cluster.jobs().len(), 2);
    let actors: Vec<String> =
        sqlx::query_scalar("select actor from events where type = 'run.started' order by rowid")
            .fetch_all(&server.db)
            .await
            .unwrap();
    assert_eq!(actors[0], actors[1]);
    assert!(actors[1].starts_with("u-"), "{actors:?}");
    drop(user);
}

#[tokio::test]
async fn a_run_token_does_not_start_a_run_while_another_job_of_the_task_runs() {
    let server = TestServer::start().await;
    let (_, first) = start_run(&server).await;
    wait_for_a_new_run_name().await;
    let second: Value = send(
        &server,
        &first.run_token,
        "POST",
        "/runs",
        &build(&first.project),
    )
    .await
    .json()
    .await
    .unwrap();
    let second_token = run_token_of(&server, second["name"].as_str().unwrap());

    wait_for_a_new_run_name().await;
    let third = send(
        &server,
        &second_token,
        "POST",
        "/runs",
        &build(&first.project),
    )
    .await;

    assert_eq!(third.status(), StatusCode::CONFLICT);
    assert_eq!(problem_code(third).await, "machine-busy");
    assert_eq!(server.cluster.jobs().len(), 2);
}

#[tokio::test]
async fn a_run_token_does_not_start_a_run_of_another_task_or_project() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let mut other_task = build(&started.project);
    other_task["task"] = json!("TEN-302");
    other_task["command"] = json!(["tenbox", "build", "TEN-302"]);
    let other_project = build("zzzzzz");

    for body in [other_task, other_project] {
        let response = send(&server, &started.run_token, "POST", "/runs", &body).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }
    assert_eq!(server.cluster.jobs().len(), 1);
}

#[tokio::test]
async fn a_run_token_is_refused_on_every_other_endpoint_as_no_token_is() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let path = format!("/runs?project={}&task=TEN-301", started.project);

    for path in ["/me", path.as_str()] {
        let with_token = send(&server, &started.run_token, "GET", path, &json!(null)).await;
        let without = reqwest::get(server.url(path)).await.unwrap();
        assert_eq!(with_token.status(), StatusCode::UNAUTHORIZED, "{path}");
        assert_eq!(without.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(problem_code(with_token).await, problem_code(without).await);
    }
}

#[tokio::test]
async fn a_run_token_of_a_finished_run_is_refused() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    server
        .cluster
        .set_phase(&JobName::new(&started.run), JobPhase::Succeeded);
    let events = json!([note(FIRST_ID, &started.project, "TEN-301")]);
    let path = format!("/tasks/TEN-301/events?project={}", started.project);

    let sent = send(&server, &started.run_token, "POST", "/events", &events).await;
    let read = send(&server, &started.run_token, "GET", &path, &json!(null)).await;
    let next = send(
        &server,
        &started.run_token,
        "POST",
        "/runs",
        &build(&started.project),
    )
    .await;

    for response in [sent, read, next] {
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn a_run_token_of_a_run_whose_job_is_gone_is_refused() {
    let server = TestServer::start().await;
    let (user, started) = start_run(&server).await;
    let stopped = reqwest::Client::new()
        .delete(server.url(&format!("/runs/{}", started.run)))
        .bearer_auth(user.expose())
        .send()
        .await
        .unwrap();
    assert_eq!(stopped.status(), StatusCode::NO_CONTENT);
    let events = json!([note(FIRST_ID, &started.project, "TEN-301")]);

    let sent = send(&server, &started.run_token, "POST", "/events", &events).await;

    assert_eq!(sent.status(), StatusCode::UNAUTHORIZED);
}

const CLICKUP_TASK: &str = "86c1abcde";

async fn start_run_on_clickup_task(server: &TestServer) -> Started {
    let token = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = with_clickup_tracker(server, &token).await;
    server.clickup.add_task(
        CLICKUP_TASK,
        json!({
            "id": CLICKUP_TASK,
            "name": "Add the field",
            "url": "https://app.clickup.com/t/86c1abcde",
            "status": { "status": "to do" },
            "list": { "id": "901234567" }
        }),
        vec![],
    );
    let mut body = build(&project);
    body["task"] = json!(CLICKUP_TASK);
    body["command"] = json!(["tenbox", "build", CLICKUP_TASK]);
    let run: Value = post_run(server, &token, &body).await.json().await.unwrap();
    let run = run["name"].as_str().unwrap().to_owned();
    let run_token = run_token_of(server, &run);
    Started {
        project,
        run,
        run_token,
    }
}

#[tokio::test]
async fn a_run_token_reads_its_own_task_and_is_refused_for_another_task_or_project() {
    let server = TestServer::start().await;
    let started = start_run_on_clickup_task(&server).await;
    let own = format!("/tasks/{CLICKUP_TASK}?project={}", started.project);

    let read = send(&server, &started.run_token, "GET", &own, &json!(null)).await;

    assert_eq!(read.status(), StatusCode::OK);
    assert_eq!(
        read.json::<Value>().await.unwrap()["title"],
        "Add the field"
    );
    for path in [
        format!("/tasks/86c1other?project={}", started.project),
        format!("/tasks/{CLICKUP_TASK}?project=zzzzzz"),
    ] {
        let refused = send(&server, &started.run_token, "GET", &path, &json!(null)).await;
        assert_eq!(refused.status(), StatusCode::FORBIDDEN, "{path}");
    }
}

#[tokio::test]
async fn a_run_token_of_a_finished_run_does_not_read_its_task() {
    let server = TestServer::start().await;
    let started = start_run_on_clickup_task(&server).await;
    server
        .cluster
        .set_phase(&JobName::new(&started.run), JobPhase::Succeeded);
    let own = format!("/tasks/{CLICKUP_TASK}?project={}", started.project);

    let read = send(&server, &started.run_token, "GET", &own, &json!(null)).await;

    assert_eq!(read.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_run_token_opens_the_pull_request_of_its_own_task_and_is_refused_for_another() {
    let server = TestServer::start().await;
    let user = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = task_with_checks(&server, &user, Some("Add the field")).await;
    let run: Value = post_run(&server, &user, &build(&project))
        .await
        .json()
        .await
        .unwrap();
    let run_token = Token::parse(&run_token_of(&server, run["name"].as_str().unwrap())).unwrap();
    let mut other_task = wanted(&project, false);
    other_task["task"] = json!("TEN-302");

    let refused = post_pull_request(&server, &run_token, other_task).await;
    let own = wanted(&project, false);
    let opened = post_pull_request(&server, &run_token, own).await;

    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(opened.status(), StatusCode::CREATED);
    assert_eq!(opened.json::<Value>().await.unwrap()["task"], "TEN-301");
}

#[tokio::test]
async fn a_run_token_of_a_finished_run_does_not_open_a_pull_request() {
    let server = TestServer::start().await;
    let user = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    let project = task_with_checks(&server, &user, None).await;
    let run: Value = post_run(&server, &user, &build(&project))
        .await
        .json()
        .await
        .unwrap();
    let name = run["name"].as_str().unwrap();
    let run_token = Token::parse(&run_token_of(&server, name)).unwrap();
    server
        .cluster
        .set_phase(&JobName::new(name), JobPhase::Succeeded);

    let opened = post_pull_request(&server, &run_token, wanted(&project, false)).await;

    assert_eq!(opened.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn a_run_token_passes_the_gate_of_its_task_as_the_run_and_not_of_another_task() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let head = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let records = json!([
        { "id": FIRST_ID, "at": "2026-11-18T10:00:00Z", "type": "check.finished",
          "project": started.project, "task": "TEN-301",
          "sha": head, "tier": "fast", "ok": true, "summary": "s" },
        { "id": SECOND_ID, "at": "2026-11-18T10:00:01Z", "type": "review.finished",
          "project": started.project, "task": "TEN-301",
          "items": [], "new_words": [], "findings": [] },
        { "id": "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f42", "at": "2026-11-18T10:00:02Z",
          "type": "try.written", "project": started.project, "task": "TEN-301",
          "none": true, "reason": "a CLI" },
    ]);
    let sent = send(&server, &started.run_token, "POST", "/events", &records).await;
    assert_eq!(sent.status(), StatusCode::OK);
    let gate = json!({ "head": head, "clean": true, "full_checks": false });

    let other = format!("/tasks/TEN-302/gate?project={}", started.project);
    let refused = send(&server, &started.run_token, "POST", &other, &gate).await;
    let own = format!("/tasks/TEN-301/gate?project={}", started.project);
    let passed = send(&server, &started.run_token, "POST", &own, &gate).await;

    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(passed.status(), StatusCode::OK);
    assert_eq!(passed.json::<Value>().await.unwrap()["step"], "pr-worker");
    let actor: String = sqlx::query_scalar("select actor from events where type = 'gate.passed'")
        .fetch_one(&server.db)
        .await
        .unwrap();
    assert_eq!(actor, format!("run:{}", started.run));
}

#[tokio::test]
async fn a_run_token_over_the_request_rate_gets_too_many_requests() {
    let server = TestServer::start().await;
    let (_, started) = start_run(&server).await;
    let path = format!("/tasks/TEN-301/events?project={}", started.project);
    let no_body = json!({});
    let reads = (0..30).map(|_| send(&server, &started.run_token, "GET", &path, &no_body));

    let answers = futures::future::join_all(reads).await;

    let refused = answers
        .iter()
        .filter(|response| response.status() == StatusCode::TOO_MANY_REQUESTS);
    assert!(refused.count() > 0);
}
