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
