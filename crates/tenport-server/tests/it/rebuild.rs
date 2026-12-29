use std::collections::BTreeSet;
use std::time::Duration;

use reqwest::StatusCode;
use serde_json::{Value, json};
use sqlx::AssertSqlSafe;
use tenport_server::accounts::{Role, Token};
use tenport_server::db::{self, Db};
use tenport_server::events;
use uuid::Uuid;

use crate::client;
use crate::github_webhooks::{post_webhook, pull_request_changed};
use crate::pull_requests::{task_with_checks, wanted};
use crate::runs::{build, organization_of};
use crate::server::TestServer;
use crate::tracker::with_clickup_tracker;

const COMPARED: &[&str] = &[
    "agents",
    "commit_statuses",
    "events",
    "lane_phases",
    "lane_task_after",
    "lane_tasks",
    "lanes",
    "memberships",
    "organizations",
    "pull_requests",
    "project_secrets",
    "project_trackers",
    "projects",
    "reports",
    "run_tokens",
    "runs",
    "tasks",
    "tokens",
    "tracker_status_changes",
    "users",
];

const EMPTY_WHEN_THE_SENDS_ARE_DONE: &[(&str, &str)] = &[(
    "tracker_status_changes",
    "a queue: a row waits for its send and goes when the result is recorded, so it is empty when the calls are done",
)];

const NOT_FROM_THE_LOG: &[(&str, &str)] = &[(
    "_sqlx_migrations",
    "sqlx writes it when it runs a migration, with the time of the run; it is not a topic table",
)];

fn event(kind: &str, fields: Value) -> Value {
    let mut event = json!({
        "id": Uuid::now_v7().to_string(),
        "at": "2026-12-08T10:00:00Z",
        "type": kind
    });
    event
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    event
}

async fn post_ok(server: &TestServer, token: &Token, events: Vec<Value>) {
    let response = client::record_events(server, token, &json!(events)).await;
    let status = response.status();
    assert_eq!(status, StatusCode::OK, "{}", response.text().await.unwrap());
}

async fn lane_of(server: &TestServer, token: &Token, project: &str, task: &str) {
    let organization = organization_of(server, token).await;
    let lane = |kind: &str, fields: Value| {
        let mut fields = fields;
        let object = fields.as_object_mut().unwrap();
        object.insert("organization".to_owned(), json!(organization));
        object.insert("lane".to_owned(), json!("rebuild"));
        event(kind, fields)
    };
    let after = |task: &str, on_task: &str| json!({ "project": project, "task": task, "on_project": project, "on_task": on_task });
    let events = vec![
        lane("lane.opened", json!({ "goal": "Tables follow the log" })),
        lane(
            "lane.phase_planned",
            json!({ "phase": 1, "name": "One", "done_when": "It holds" }),
        ),
        lane(
            "lane.phase_planned",
            json!({ "phase": 2, "name": "Two", "done_when": "It holds" }),
        ),
        lane("lane.phase_started", json!({ "phase": 1 })),
        lane(
            "lane.task_added",
            json!({ "phase": 1, "project": project, "task": task }),
        ),
        lane(
            "lane.task_added",
            json!({ "phase": 1, "project": project, "task": "TEN-2" }),
        ),
        lane(
            "lane.task_added",
            json!({ "phase": 2, "project": project, "task": "TEN-3" }),
        ),
        lane("lane.task_after_added", after(task, "TEN-2")),
        lane("lane.task_after_added", after("TEN-3", task)),
        lane("lane.task_after_added", after("TEN-3", "TEN-2")),
        lane("lane.task_after_removed", after("TEN-3", "TEN-2")),
        lane(
            "lane.phase_skipped",
            json!({ "phase": 2, "reason": "Not needed" }),
        ),
    ];
    post_ok(server, token, events).await;
}

async fn mixed_calls(server: &TestServer) {
    server
        .github
        .add_workflow("ci.yml", crate::pull_requests::PULL_REQUEST_WORKFLOW);
    let admin = server
        .add_user_with_agent("Wegobi", "enojen", Role::Admin)
        .await;
    server.add_user("Wegobi", "ali", Role::Member).await;
    let body = json!({ "kind": "claude-code", "name": "work" });
    client::add_agent(server, &admin, &body).await;

    server.github.rate_limit_status_writes(1, 3600);
    let project = task_with_checks(server, &admin, Some("Rebuild")).await;
    while server.github.rate_limited_status_writes_left() > 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let secret = json!({ "value": "not-a-real-value" });
    for name in ["tracker_api_key", "other"] {
        client::write_secret(server, &admin, &project, name, &secret).await;
    }
    client::delete_secret(server, &admin, &project, "other").await;
    let opened = client::open_pull_request(server, &admin, &wanted(&project, false)).await;
    assert_eq!(opened.status(), StatusCode::CREATED);
    post_webhook(
        server,
        "pull_request",
        &pull_request_changed("synchronize", 12),
    )
    .await;
    client::tick(server, &admin).await;
    client::start_run(server, &admin, &build(&project)).await;
    lane_of(server, &admin, &project, "TEN-301").await;
    let query = [("project", project.as_str())];
    client::delete_task(server, &admin, "TEN-2", &query).await;

    let other = server.add_user("Other", "veli", Role::Admin).await;
    let tracked = with_clickup_tracker(server, &other).await;
    server
        .clickup
        .add_list("901234567", &["to do", "in progress", "complete"]);
    let made = json!({ "title": "Made through Tenport", "description": "Why" });
    let created = client::create_task(server, &other, &[("project", &tracked)], &made).await;
    let id = created.json::<Value>().await.unwrap()["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let listed = json!({
        "id": "86c1abcde", "name": "Listed", "markdown_description": null,
        "url": "https://app.clickup.com/t/86c1abcde",
        "status": { "status": "to do" }, "list": { "id": "901234567" }
    });
    server.clickup.add_task("86c1abcde", listed, vec![]);
    let started = event(
        "task.started",
        json!({ "project": tracked, "task": "86c1abcde" }),
    );
    post_ok(server, &other, vec![started]).await;
    let report = json!({
        "title": "A report", "why": "Why", "what": "What", "done": "Done",
        "evidence": "Seen", "labels": ["cli"], "repository": "tenbox",
        "project": tracked, "task": id, "from_agent": true
    });
    client::file_report(server, &other, &report).await;
}

async fn table_names(db: &Db) -> BTreeSet<String> {
    sqlx::query_scalar(
        "select name from sqlite_master where type = 'table' and name not like 'sqlite_%'",
    )
    .fetch_all(db)
    .await
    .unwrap()
    .into_iter()
    .collect()
}

async fn rows_of(db: &Db, table: &str) -> BTreeSet<String> {
    let columns: Vec<String> = sqlx::query_scalar(AssertSqlSafe(format!(
        "select name from pragma_table_info('{table}')"
    )))
    .fetch_all(db)
    .await
    .unwrap();
    let rendered: Vec<String> = columns
        .iter()
        .map(|column| format!("quote({column})"))
        .collect();
    let sql = format!("select {} from {table}", rendered.join(" || ' | ' || "));
    sqlx::query_scalar(AssertSqlSafe(sql))
        .fetch_all(db)
        .await
        .unwrap()
        .into_iter()
        .collect()
}

async fn copy_at_one_moment(live: &Db) -> (Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("live.db");
    sqlx::query("vacuum into ?")
        .bind(path.to_str().unwrap())
        .execute(live)
        .await
        .unwrap();
    (db::open(&path).await.unwrap(), dir)
}

async fn rebuilt_from_the_log(live: &Db) -> (Db, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let rebuilt = db::open(&dir.path().join("rebuilt.db")).await.unwrap();
    let log = events::list_all(live).await.unwrap();
    events::append_entries(&rebuilt, &log).await.unwrap();
    (rebuilt, dir)
}

#[tokio::test]
async fn every_table_is_compared_or_listed_with_its_reason() {
    let server = TestServer::start().await;
    let known: BTreeSet<String> = COMPARED
        .iter()
        .chain(NOT_FROM_THE_LOG.iter().map(|(table, _)| table))
        .map(|table| (*table).to_owned())
        .collect();
    let tables = table_names(&server.db).await;
    let unlisted: Vec<_> = tables.difference(&known).collect();
    let missing: Vec<_> = known.difference(&tables).collect();
    assert!(
        unlisted.is_empty() && missing.is_empty(),
        "tables neither compared nor listed: {unlisted:?}; listed but not in the database: {missing:?}"
    );
}

#[tokio::test]
async fn the_tables_built_again_from_the_log_equal_the_live_tables() {
    let server = TestServer::start().await;
    mixed_calls(&server).await;
    let (live_db, _live_dir) = copy_at_one_moment(&server.db).await;
    let (rebuilt, _dir) = rebuilt_from_the_log(&live_db).await;
    for table in COMPARED {
        let live = rows_of(&live_db, table).await;
        let again = rows_of(&rebuilt, table).await;
        let queue = EMPTY_WHEN_THE_SENDS_ARE_DONE
            .iter()
            .any(|(name, _)| name == table);
        assert!(
            queue || !live.is_empty(),
            "the table {table} has no row: the calls do not reach it"
        );
        let only_live: Vec<_> = live.difference(&again).collect();
        let only_again: Vec<_> = again.difference(&live).collect();
        assert!(
            only_live.is_empty() && only_again.is_empty(),
            "the table {table} differs.\nonly in the live table: {only_live:#?}\nonly in the table built again: {only_again:#?}"
        );
    }
}
