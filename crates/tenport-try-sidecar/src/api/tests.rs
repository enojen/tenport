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
    let sidecar = Sidecar {
        records: Arc::new(Records::default()),
        database: None,
    };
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
    let sidecar = Arc::new(Sidecar {
        records: Arc::new(Records::default()),
        database: None,
    });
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
    let sidecar = Arc::new(Sidecar {
        records: Arc::new(Records::default()),
        database: None,
    });

    assert!(
        get_scenario(Arc::clone(&sidecar))
            .await
            .ends_with(r#"{"scenario":null}"#)
    );
    sidecar.records.start_scenario(5);
    assert!(get_scenario(sidecar).await.ends_with(r#"{"scenario":5}"#));
}
