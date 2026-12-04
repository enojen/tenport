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
    server.github.rate_limit_status_writes(2);

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    post_events(&server, &token, json!([check])).await;

    let statuses = statuses_after_writing(&server, HEAD, 1).await;
    assert_eq!(statuses.len(), 1);
    assert_eq!(statuses[0]["context"], "tenbox/fast");
}
