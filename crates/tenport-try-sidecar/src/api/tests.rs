use std::sync::Arc;

use serde_json::json;
use sqlx::ConnectOptions;
use sqlx::sqlite::SqliteConnectOptions;

use super::Sidecar;
use crate::database::Database;
use crate::records::Records;

async fn sidecar_with_database(dir: &std::path::Path) -> (Sidecar, Database) {
    let path = dir.join("project.db");
    let mut connection = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::query("create table projects (name text); insert into projects values ('a')")
        .execute(&mut connection)
        .await
        .unwrap();
    let sidecar = Sidecar::new(Arc::new(Records::default()), None);
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    (sidecar, database)
}

#[tokio::test]
async fn records_a_query_with_its_rows() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, database) = sidecar_with_database(dir.path()).await;

    sidecar
        .query_and_record(&database, "select name from projects".to_string())
        .await
        .unwrap();

    let record = json!(sidecar.records.list()[0]);
    assert_eq!(record["kind"], "query");
    assert_eq!(record["sql"], "select name from projects");
    assert_eq!(record["rows"], json!([{"name": "a"}]));
    assert!(record.get("error").is_none());
    assert!(record["duration_ms"].is_u64());
    assert!(record["started_at"].is_string());
}

#[tokio::test]
async fn records_a_wrong_query_with_its_error() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, database) = sidecar_with_database(dir.path()).await;

    let error = sidecar
        .query_and_record(&database, "select * from nowhere".to_string())
        .await
        .err()
        .unwrap();

    let record = json!(sidecar.records.list()[0]);
    assert_eq!(record["error"], error);
    assert!(record.get("rows").is_none());
}

#[tokio::test]
async fn a_query_belongs_to_the_scenario_started_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, database) = sidecar_with_database(dir.path()).await;

    sidecar
        .query_and_record(&database, "select name from projects".to_string())
        .await
        .unwrap();
    sidecar.records.start_scenario(2);
    sidecar
        .query_and_record(&database, "select name from projects".to_string())
        .await
        .unwrap();

    let list = json!(sidecar.records.list());
    assert_eq!(list[0]["scenario"], json!(null));
    assert_eq!(list[1]["scenario"], 2);
}

#[tokio::test]
async fn post_scenario_starts_a_scenario() {
    let sidecar = Arc::new(Sidecar::new(Arc::new(Records::default()), None));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = super::router(Arc::clone(&sidecar));
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    let body = r#"{"scenario":4}"#;
    let request = format!(
        "POST /scenario HTTP/1.1\r\nhost: sidecar\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut answer)
        .await
        .unwrap();

    assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");
    assert_eq!(sidecar.records.scenario(), Some(4));
}

async fn get_scenario(sidecar: Arc<Sidecar>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = super::router(sidecar);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(
        &mut stream,
        b"GET /scenario HTTP/1.1\r\nhost: sidecar\r\nconnection: close\r\n\r\n",
    )
    .await
    .unwrap();
    let mut answer = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut answer)
        .await
        .unwrap();
    answer
}

#[tokio::test]
async fn get_scenario_gives_the_started_scenario() {
    let sidecar = Arc::new(Sidecar::new(Arc::new(Records::default()), None));

    assert!(
        get_scenario(Arc::clone(&sidecar))
            .await
            .ends_with(r#"{"scenario":null}"#)
    );
    sidecar.records.start_scenario(5);
    assert!(get_scenario(sidecar).await.ends_with(r#"{"scenario":5}"#));
}

async fn answer_of(sidecar: Arc<Sidecar>, request: &str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let app = super::router(sidecar);
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut stream = tokio::net::TcpStream::connect(address).await.unwrap();
    tokio::io::AsyncWriteExt::write_all(&mut stream, request.as_bytes())
        .await
        .unwrap();
    let mut answer = String::new();
    tokio::io::AsyncReadExt::read_to_string(&mut stream, &mut answer)
        .await
        .unwrap();
    answer
}

fn post(path: &str, body: &str) -> String {
    format!(
        "POST {path} HTTP/1.1\r\nhost: sidecar\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nhost: sidecar\r\nconnection: close\r\n\r\n")
}

async fn sidecar_on_database(dir: &std::path::Path) -> (Arc<Sidecar>, sqlx::SqliteConnection) {
    let path = dir.join("project.db");
    let mut connection = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true)
        .connect()
        .await
        .unwrap();
    sqlx::query("create table projects (id integer primary key, name text); insert into projects values (1, 'a')")
        .execute(&mut connection)
        .await
        .unwrap();
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let sidecar = Sidecar::new(Arc::new(Records::default()), Some(database));
    (Arc::new(sidecar), connection)
}

#[tokio::test]
async fn post_plan_gives_the_plan_and_records_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, _open) = sidecar_on_database(dir.path()).await;

    let answer = answer_of(
        Arc::clone(&sidecar),
        &post(
            "/plan",
            r#"{"sql":"select * from projects where name = ?"}"#,
        ),
    )
    .await;

    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    assert!(answer.contains(r#""detail":"SCAN projects""#), "{answer}");
    assert!(sidecar.records.list().is_empty());
}

#[tokio::test]
async fn get_changes_before_a_scenario_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, _open) = sidecar_on_database(dir.path()).await;

    let answer = answer_of(sidecar, &get("/changes")).await;

    assert!(answer.starts_with("HTTP/1.1 409"), "{answer}");
    assert!(
        answer.ends_with(r#"{"error":"no scenario is started"}"#),
        "{answer}"
    );
}

#[tokio::test]
async fn get_changes_gives_the_rows_changed_since_the_scenario_start() {
    let dir = tempfile::tempdir().unwrap();
    let (sidecar, mut open) = sidecar_on_database(dir.path()).await;
    sqlx::query("insert into projects values (2, 'before')")
        .execute(&mut open)
        .await
        .unwrap();

    let started = answer_of(
        Arc::clone(&sidecar),
        &post("/scenario", r#"{"scenario":1}"#),
    )
    .await;
    sqlx::query("insert into projects values (3, 'during')")
        .execute(&mut open)
        .await
        .unwrap();
    let answer = answer_of(sidecar, &get("/changes")).await;

    assert!(started.starts_with("HTTP/1.1 204"), "{started}");
    assert!(answer.starts_with("HTTP/1.1 200"), "{answer}");
    let body = answer.split("\r\n\r\n").nth(1).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(body).unwrap(),
        json!({"tables": [{
            "table": "projects",
            "added": [{"id": 3, "name": "during"}],
            "removed": [],
            "changed": []
        }]})
    );
}
