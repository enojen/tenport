use super::*;

async fn opened_pull_request(server: &TestServer, token: &Token) -> String {
    let project = task_with_checks(server, token, None).await;
    let response = post_pull_request(server, token, wanted(&project, "Adds it.", false)).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    project
}

async fn refresh_open_pull_requests(server: &TestServer) {
    server
        .pull_requests
        .refresh_open_pull_requests(&server.db)
        .await
        .unwrap();
}

async fn events_of_type(server: &TestServer, kind: &str) -> Vec<Value> {
    let bodies: Vec<String> =
        sqlx::query_scalar("select body from events where type = ? order by rowid")
            .bind(kind)
            .fetch_all(&server.db)
            .await
            .unwrap();
    bodies
        .iter()
        .map(|body| serde_json::from_str(body).unwrap())
        .collect()
}

fn check_run(status: &str, conclusion: Option<&str>) -> Value {
    json!({ "name": "build", "status": status, "conclusion": conclusion })
}

#[tokio::test]
async fn a_merge_that_tenport_missed_writes_pr_merged_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    refresh_open_pull_requests(&server).await;
    refresh_open_pull_requests(&server).await;

    assert_eq!(
        events_of_type(&server, "pr.merged").await,
        vec![json!({
            "type": "pr.merged",
            "project": project,
            "task": "TEN-301",
            "number": 12,
            "merge_commit_sha": MERGE_COMMIT,
            "head_in_base": true
        })]
    );
    let read: Value = get(
        &server,
        &token,
        &format!("/pull-requests/12?project={project}"),
    )
    .await
    .json()
    .await
    .unwrap();
    assert_eq!(read["state"], "merged");
}

#[tokio::test]
async fn a_push_and_a_ci_that_tenport_missed_are_written() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    server.github.push_branch("TEN-301", NEW_HEAD);
    server
        .github
        .set_check_runs(NEW_HEAD, vec![check_run("completed", Some("success"))]);

    refresh_open_pull_requests(&server).await;

    assert_eq!(
        events_of_type(&server, "pr.synchronized").await[0]["head_sha"],
        NEW_HEAD
    );
    let finished = events_of_type(&server, "pr.ci_finished").await;
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0]["project"], project.as_str());
    assert_eq!(finished[0]["sha"], NEW_HEAD);
    assert_eq!(finished[0]["ci"], "pass");
}

#[tokio::test]
async fn a_pull_request_that_fails_does_not_stop_the_others() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    insert_pull_request(&server, &project, 9).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    refresh_open_pull_requests(&server).await;

    assert_eq!(events_of_type(&server, "pr.merged").await.len(), 1);
}

#[tokio::test]
async fn a_merge_of_a_task_that_is_closed_already_writes_no_second_task_closed() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = opened_pull_request(&server, &token).await;
    let closed = json!([{
        "id": "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f50",
        "at": "2026-12-04T12:00:00Z",
        "type": "task.closed",
        "project": project,
        "task": "TEN-301"
    }]);
    post_events(&server, &token, closed).await;
    server.github.merge_pull(12, MERGE_COMMIT);
    server.github.set_comparison("main", HEAD, "behind");

    refresh_open_pull_requests(&server).await;

    assert_eq!(events_of_type(&server, "pr.merged").await.len(), 1);
    assert_eq!(events_of_type(&server, "task.closed").await.len(), 1);
}
