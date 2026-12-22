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

#[tokio::test]
async fn plan_shows_how_a_query_reads_its_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = project_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();

    let rows = database
        .plan("select * from projects where name = ?")
        .await
        .unwrap();

    assert_eq!(rows[0]["detail"], "SCAN projects");
}

async fn teams_database(path: &std::path::Path) -> SqliteConnection {
    let mut connection = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .connect()
        .await
        .unwrap();
    sqlx::query(
        "create table teams (id integer primary key, name text);
         insert into teams values (1, 'a'), (2, 'b'), (3, 'c');
         create table notes (text text);
         insert into notes values ('kept'), ('gone');
         create table quiet (id integer primary key);
         insert into quiet values (1);",
    )
    .execute(&mut connection)
    .await
    .unwrap();
    connection
}

async fn run(connection: &mut SqliteConnection, sql: &'static str) {
    sqlx::query(sql).execute(connection).await.unwrap();
}

#[tokio::test]
async fn changes_pair_the_rows_of_a_table_by_its_primary_key() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let mut open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let snapshot = database.snapshot().unwrap();

    run(
        &mut open,
        "insert into teams values (4, 'd'); update teams set name = 'B' where id = 2;
         delete from teams where id = 3;",
    )
    .await;
    let changes = snapshot.changes(&database).await.unwrap();

    assert_eq!(
        json!(changes),
        json!([{
            "table": "teams",
            "added": [{"id": 4, "name": "d"}],
            "removed": [{"id": 3, "name": "c"}],
            "changed": [{"before": {"id": 2, "name": "b"}, "after": {"id": 2, "name": "B"}}]
        }])
    );
}

#[tokio::test]
async fn changes_of_a_table_without_primary_key_are_added_and_removed_rows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let mut open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let snapshot = database.snapshot().unwrap();

    run(
        &mut open,
        "update notes set text = 'new' where text = 'gone'",
    )
    .await;
    let changes = snapshot.changes(&database).await.unwrap();

    assert_eq!(
        json!(changes),
        json!([{
            "table": "notes",
            "added": [{"text": "new"}],
            "removed": [{"text": "gone"}],
            "changed": []
        }])
    );
}

#[tokio::test]
async fn changes_give_every_row_of_a_new_table_as_added() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let mut open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let snapshot = database.snapshot().unwrap();

    run(
        &mut open,
        "create table later (id integer primary key); insert into later values (7)",
    )
    .await;
    let changes = snapshot.changes(&database).await.unwrap();

    assert_eq!(
        json!(changes),
        json!([{"table": "later", "added": [{"id": 7}], "removed": [], "changed": []}])
    );
}

#[tokio::test]
async fn no_change_gives_no_table() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let snapshot = database.snapshot().unwrap();

    let changes = snapshot.changes(&database).await.unwrap();

    assert_eq!(json!(changes), json!([]));
}

#[tokio::test]
async fn a_query_cannot_write_the_database_through_attach() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let mut open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let sql = format!(
        "attach database '{}' as real; delete from real.teams",
        path.display()
    );

    let _ = database.query(&sql).await;
    let _ = database.plan(&format!("select 1; {sql}")).await;

    let left: i64 = sqlx::query_scalar("select count(*) from teams")
        .fetch_one(&mut open)
        .await
        .unwrap();
    assert_eq!(left, 3);
}

#[tokio::test]
async fn refuses_a_query_that_reaches_another_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();

    let attach = database.query("ATTACH 'other.db' as other").await;
    let vacuum = database.plan("select 1; vacuum into 'other.db'").await;
    let column = database.query("select 1 as attached").await;

    assert!(matches!(
        attach,
        Err(DatabaseError::ReachesAnotherFile("attach"))
    ));
    assert!(matches!(
        vacuum,
        Err(DatabaseError::ReachesAnotherFile("vacuum"))
    ));
    assert!(column.is_ok());
}

#[tokio::test]
async fn a_query_with_more_rows_than_the_limit_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();

    let rows = database
        .query("with recursive c(x) as (select 1 union all select x + 1 from c where x < 5000) select x from c")
        .await;

    let error = rows.err().unwrap().to_string();
    assert!(error.contains("more than 1000 rows"), "{error}");
}

#[tokio::test]
async fn a_query_that_runs_longer_than_the_limit_is_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("project.db");
    let _open = teams_database(&path).await;
    let database = Database::parse(&format!("sqlite://{}", path.display())).unwrap();
    let started = std::time::Instant::now();

    let rows = database
        .query("with recursive c(x) as (select 1 union all select x + 1 from c where x < 300000000) select count(*) from c")
        .await;

    assert!(rows.is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(8));
}
