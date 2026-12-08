use serde_json::json;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use sqlx::{ConnectOptions, SqliteConnection};

use super::{Database, DatabaseError};

async fn project_database(path: &std::path::Path) -> SqliteConnection {
    let mut connection = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .connect()
        .await
        .unwrap();
    sqlx::query("create table projects (id integer, name text, score real, key blob)")
        .execute(&mut connection)
        .await
        .unwrap();
    sqlx::query(
        "insert into projects values (1, 'The backend', 0.5, x'0aff'), (2, null, null, null)",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection
}

#[tokio::test]
async fn reads_the_rows_that_are_still_in_the_wal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = project_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();

    let rows = database
        .query("select * from projects order by id")
        .await
        .unwrap();

    assert_eq!(
        json!(rows),
        json!([
            {"id": 1, "name": "The backend", "score": 0.5, "key": "0aff"},
            {"id": 2, "name": null, "score": null, "key": null}
        ])
    );
}

#[tokio::test]
async fn a_write_changes_only_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = project_database(&path).await;
    let database = Database::parse(&format!("sqlite:{}", path.display())).unwrap();

    database.query("delete from projects").await.unwrap();
    let rows = database.query("select id from projects").await.unwrap();

    assert_eq!(rows.len(), 2);
}

#[tokio::test]
async fn a_wrong_query_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = project_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();

    let error = database.query("select * from nowhere").await.err().unwrap();

    assert!(error.to_string().contains("no such table"), "{error}");
}

#[test]
fn refuses_an_engine_it_does_not_know() {
    let error = Database::parse("postgres://localhost/a").err().unwrap();
    assert!(matches!(error, DatabaseError::UnknownEngine(_)));
}
