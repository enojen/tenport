use std::time::Duration;

use tenport_server::projects::Repo;
use tenport_server::retries::StatusRetry;

use super::*;
use crate::github_webhooks::{post_webhook, ten_301};
use crate::stored_events::{TaskScope, stored_events_of_type};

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

async fn written_events(server: &TestServer, scope: &TaskScope<'_>) -> Vec<Value> {
    stored_events_of_type(server, scope, "task.commit_status_written").await
}

async fn queued_statuses(server: &TestServer) -> i64 {
    sqlx::query_scalar("select count(*) from commit_statuses")
        .fetch_one(&server.db)
        .await
        .unwrap()
}

async fn written_events_after_writing(
    server: &TestServer,
    scope: &TaskScope<'_>,
    expected: usize,
) -> Vec<Value> {
    for _ in 0..100 {
        let written = written_events(server, scope).await;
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
    check["summary"] = json!("red");
    check["sha"] = json!(HEAD);
    check
}

#[tokio::test]
async fn a_fast_check_that_passed_writes_tenbox_fast_success_with_its_summary() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    assert_eq!(
        client::record_events(&server, &token, &json!([check]))
            .await
            .status(),
        StatusCode::OK
    );

    assert_eq!(
        statuses_after_writing(&server, HEAD, 1).await,
        vec![json!({
            "state": "success",
            "context": "tenbox/fast",
            "description": "all 3 check(s) pass"
        })]
    );
    let written = written_events_after_writing(&server, &ten_301(&token, &project), 1).await;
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

    assert_eq!(
        client::record_events(&server, &token, &json!([failed_full_check(&project)]))
            .await
            .status(),
        StatusCode::OK
    );

    assert_eq!(
        statuses_after_writing(&server, HEAD, 1).await,
        vec![json!({ "state": "failure", "context": "tenbox/full", "description": "red" })]
    );
}

#[tokio::test]
async fn a_rate_limited_commit_status_is_written_again() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    server.github.rate_limit_status_writes(2, 0);

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    assert_eq!(
        client::record_events(&server, &token, &json!([check]))
            .await
            .status(),
        StatusCode::OK
    );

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
    assert_eq!(
        client::record_events(&server, &token, &json!([check]))
            .await
            .status(),
        StatusCode::OK
    );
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
    assert_eq!(
        written_events(&server, &ten_301(&token, &project))
            .await
            .len(),
        1
    );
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

    let response = client::record_events(&server, &token, &json!([written])).await;

    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert!(
        written_events(&server, &ten_301(&token, &project))
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn a_commit_status_that_github_answers_with_422_stays_queued_and_is_written_later() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    server.github.unprocessable_commit_status_writes(2);

    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    client::record_events(&server, &token, &json!([check])).await;

    let statuses = statuses_after_writing(&server, HEAD, 1).await;
    assert_eq!(statuses[0]["context"], "tenbox/fast");
    let written = written_events_after_writing(&server, &ten_301(&token, &project), 1).await;
    assert_eq!(written[0]["result"], "success");
}

async fn queue_fast_status_while_github_answers_422(server: &TestServer, token: &Token) -> String {
    let project = installed_project(server, token).await;
    server.github.unprocessable_commit_status_writes(1_000);
    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    client::record_events(server, token, &json!([check])).await;
    assert_eq!(queued_statuses(server).await, 1);
    project
}

#[tokio::test]
async fn a_push_webhook_of_the_repo_writes_its_queued_commit_statuses_at_once() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = queue_fast_status_while_github_answers_422(&server, &token).await;
    let slow = StatusRetry {
        first_wait: Duration::from_secs(3600),
        longest_wait: Duration::from_secs(3600),
        give_up_after: time::Duration::hours(24),
    };
    let writer = server.new_pull_requests_retrying(slow);
    assert!(
        writer
            .write_commit_statuses(&server.db)
            .await
            .unwrap()
            .is_some()
    );

    server.github.unprocessable_commit_status_writes(0);
    writer
        .retry_commit_statuses_of_repo(&server.db, &Repo::parse(REPO).unwrap())
        .await
        .unwrap();
    assert!(
        writer
            .write_commit_statuses(&server.db)
            .await
            .unwrap()
            .is_none()
    );

    assert_eq!(server.github.statuses(HEAD).len(), 1);
    assert_eq!(queued_statuses(&server).await, 0);
    assert_eq!(
        written_events(&server, &ten_301(&token, &project))
            .await
            .len(),
        1
    );
}

#[tokio::test]
async fn a_push_webhook_request_of_the_repo_writes_its_queued_commit_statuses_before_the_retry_wait_ends()
 {
    let slow = StatusRetry {
        first_wait: Duration::from_secs(3600),
        longest_wait: Duration::from_secs(3600),
        give_up_after: time::Duration::hours(24),
    };
    let server = TestServer::start_with_status_retry(slow).await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = installed_project(&server, &token).await;
    server.github.unprocessable_commit_status_writes(1);
    let check = check_finished(FAST_ID, &project, "fast", HEAD, "all 3 check(s) pass");
    client::record_events(&server, &token, &json!([check])).await;
    for _ in 0..100 {
        if server.github.unprocessable_commit_status_writes_left() == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(server.github.unprocessable_commit_status_writes_left(), 0);
    assert!(server.github.statuses(HEAD).is_empty());

    post_webhook(
        &server,
        "push",
        &json!({ "ref": "refs/heads/TEN-301", "repository": { "full_name": REPO } }),
    )
    .await;

    assert_eq!(statuses_after_writing(&server, HEAD, 1).await.len(), 1);
}

#[tokio::test]
async fn a_push_webhook_of_another_repo_leaves_the_queued_commit_statuses_waiting() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    queue_fast_status_while_github_answers_422(&server, &token).await;
    let slow = StatusRetry {
        first_wait: Duration::from_secs(3600),
        longest_wait: Duration::from_secs(3600),
        give_up_after: time::Duration::hours(24),
    };
    let writer = server.new_pull_requests_retrying(slow);
    writer.write_commit_statuses(&server.db).await.unwrap();

    writer
        .retry_commit_statuses_of_repo(&server.db, &Repo::parse("enojen/other").unwrap())
        .await
        .unwrap();

    assert!(
        writer
            .write_commit_statuses(&server.db)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn a_commit_status_that_github_keeps_answering_with_422_fails_after_the_give_up_time() {
    let server = TestServer::start().await;
    let token = server.add_user("Wegobi", "enojen", Role::Admin).await;
    let project = queue_fast_status_while_github_answers_422(&server, &token).await;
    let giving_up = StatusRetry {
        first_wait: Duration::from_secs(3600),
        longest_wait: Duration::from_secs(3600),
        give_up_after: time::Duration::ZERO,
    };

    server
        .new_pull_requests_retrying(giving_up)
        .write_commit_statuses(&server.db)
        .await
        .unwrap();

    let written = written_events(&server, &ten_301(&token, &project)).await;
    assert_eq!(written.len(), 1);
    assert!(
        written[0]["result"]
            .as_str()
            .unwrap()
            .starts_with("failed: ")
    );
    assert!(server.github.statuses(HEAD).is_empty());
    assert_eq!(queued_statuses(&server).await, 0);
}
