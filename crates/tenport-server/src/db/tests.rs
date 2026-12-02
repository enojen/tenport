use super::*;

async fn text(db: &Db, sql: &'static str) -> String {
    let row: (String,) = sqlx::query_as(sql).fetch_one(db).await.unwrap();
    row.0
}

#[tokio::test]
async fn creates_the_file_when_it_is_missing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tenport.db");
    open(&path).await.unwrap();
    assert!(path.exists());
}

#[tokio::test]
async fn writes_ahead_and_checks_foreign_keys() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir.path().join("tenport.db")).await.unwrap();
    assert_eq!(
        text(&db, "select journal_mode from pragma_journal_mode").await,
        "wal"
    );
    assert_eq!(
        text(
            &db,
            "select cast(foreign_keys as text) from pragma_foreign_keys"
        )
        .await,
        "1"
    );
}

#[tokio::test]
async fn opens_the_same_file_twice() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tenport.db");
    open(&path).await.unwrap().close().await;
    open(&path).await.unwrap();
}

#[tokio::test]
async fn names_the_path_it_cannot_open() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("missing").join("tenport.db");
    let error = open(&path).await.unwrap_err();
    assert!(error.to_string().contains("missing/tenport.db"), "{error}");
}

#[tokio::test]
async fn answers_a_ping_until_it_is_closed() {
    let dir = tempfile::tempdir().unwrap();
    let db = open(&dir.path().join("tenport.db")).await.unwrap();
    assert!(ping(&db).await.is_ok());
    db.close().await;
    assert!(ping(&db).await.is_err());
}

const BEFORE_EVENTS_POSITION: i64 = 20261119000711;

async fn open_at_version(path: &Path, version: i64) -> Db {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true);
    let db = SqlitePoolOptions::new()
        .connect_with(options)
        .await
        .unwrap();
    MIGRATOR.run_to(version, &db).await.unwrap();
    db
}

async fn insert_old_event(db: &Db, id: &str, subject: &str) {
    sqlx::query(
        "insert into events (id, type, subject, actor, at, body) values (?, 'x', ?, 'server', '', '{}')",
    )
    .bind(id)
    .bind(subject)
    .execute(db)
    .await
    .unwrap();
}

async fn positions_by_id(db: &Db) -> Vec<(String, i64)> {
    sqlx::query_as("select id, position from events order by subject, position")
        .fetch_all(db)
        .await
        .unwrap()
}

#[tokio::test]
async fn the_position_migration_numbers_the_stored_events_of_each_subject_in_stored_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tenport.db");
    let old = open_at_version(&path, BEFORE_EVENTS_POSITION).await;
    insert_old_event(&old, "c", "task:p/TEN-1").await;
    insert_old_event(&old, "a", "task:p/TEN-2").await;
    insert_old_event(&old, "b", "task:p/TEN-1").await;
    insert_old_event(&old, "d", "task:p/TEN-1").await;
    old.close().await;

    let db = open(&path).await.unwrap();

    assert_eq!(
        positions_by_id(&db).await,
        [
            ("c".to_owned(), 1),
            ("b".to_owned(), 2),
            ("d".to_owned(), 3),
            ("a".to_owned(), 1),
        ]
    );
}
