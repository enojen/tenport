use super::*;

async fn statuses_after_writing(server: &TestServer, sha: &str, expected: usize) -> Vec<Value> {
    for _ in 0..100 {
        let statuses = server.github.statuses(sha);
        if statuses.len() >= expected {
            return statuses;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no commit status was written at {sha}");
}

async fn written_events(server: &TestServer) -> Vec<Value> {
    let bodies: Vec<String> = sqlx::query_scalar(
        "select body from events where type = 'task.commit_status_written' order by rowid",
    )
    .fetch_all(&server.db)
    .await
    .unwrap();
    bodies
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect()
}

async fn queued_statuses(server: &TestServer) -> i64 {
    sqlx::query_scalar("select count(*) from commit_statuses")
        .fetch_one(&server.db)
        .await
        .unwrap()
}

async fn written_events_after_writing(server: &TestServer, expected: usize) -> Vec<Value> {
    for _ in 0..100 {
        let written = written_events(server).await;
        if written.len() >= expected {
            return written;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    panic!("no task.commit_status_written was recorded");
}

async fn installed_project(server: &TestServer, token: &Token) -> String {
    let project = project_of(server, token).await;
    server.github.install(REPO);
    project
}

fn failed_full_check(project: &str) -> Value {
    let mut check = event(FULL_ID, "check.finished", project);
    check["tier"] = json!("full");
    check["ok"] = json!(false);
    check["sha"] = json!(HEAD);
    check
}

#[tokio::test]
async fn a_fast_check_that_passed_writes_tenbox_fast_success_with_its_summary() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    post_events(&server, &token, json!([check])).await;

    assert_eq!(
        statuses_after_writing(&server, HEAD, 1).await,
        vec![json!({
            "state": "success",
            "context": "tenbox/fast",
            "description": "all 3 check(s) pass"
        })]
    );
    let written = written_events_after_writing(&server, 1).await;
    assert_eq!(written[0]["event"], FAST_ID);
    assert_eq!(written[0]["context"], "tenbox/fast");
    assert_eq!(written[0]["result"], "success");
    assert_eq!(queued_statuses(&server).await, 0);
}

#[tokio::test]
async fn a_full_check_that_failed_writes_tenbox_full_failure() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;

    post_events(&server, &token, json!([failed_full_check(&project)])).await;

    assert_eq!(
        statuses_after_writing(&server, HEAD, 1).await,
        vec![json!({ "state": "failure", "context": "tenbox/full", "description": "red" })]
    );
}

#[tokio::test]
async fn a_check_without_a_sha_writes_no_commit_status() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    let mut without_sha = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 pass");
    without_sha["sha"] = Value::Null;

    post_events(
        &server,
        &token,
        json!([without_sha, failed_full_check(&project)]),
    )
    .await;

    statuses_after_writing(&server, HEAD, 1).await;
    let contexts: Vec<Value> = server
        .github
        .all_statuses()
        .iter()
        .map(|status| status["context"].clone())
        .collect();
    assert_eq!(contexts, vec![json!("tenbox/full")]);
}

#[tokio::test]
async fn a_rate_limited_commit_status_is_written_again() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    server.github.rate_limit_status_writes(2, 0);

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    post_events(&server, &token, json!([check])).await;

    let statuses = statuses_after_writing(&server, HEAD, 1).await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0]["context"], "tenbox/fast");
}

#[tokio::test]
async fn a_waiting_commit_status_is_written_after_a_restart() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    server.github.rate_limit_status_writes(1, 3600);

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    post_events(&server, &token, json!([check])).await;
    for _ in 0..100 {
        if server.github.rate_limited_status_writes_left() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(queued_statuses(&server).await, 1);

    let restarted = server.new_pull_requests();
    restarted.write_commit_statuses(&server.db).await.unwrap();

    assert_eq!(server.github.statuses(HEAD).len(), 1);
    assert_eq!(written_events(&server).await.len(), 1);
    assert_eq!(queued_statuses(&server).await, 0);
}

#[tokio::test]
async fn a_client_cannot_send_task_commit_status_written() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    let mut written = event(FAST_ID, "task.commit_status_written", &project);
    written["event"] = json!(FULL_ID);
    written["sha"] = json!(HEAD);
    written["context"] = json!("tenbox/fast");
    written["state"] = json!("success");
    written["result"] = json!("success");

    let response = reqwest::Client::new()
        .post(server.url("/events"))
        .bearer_auth(token.expose())
        .json(&json!([written]))
        .send()
        .await
        .unwrap();

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(written_events(&server).await.is_empty());
}
