use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use futures::TryStreamExt;

use serde::Serialize;
use serde_json::{Map, Number, Value};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteRow, SqliteValueRef};
use sqlx::{AssertSqlSafe, Column, ConnectOptions, Decode, Row, TypeInfo, ValueRef};

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("the database {0} has an engine that the sidecar does not know; it knows sqlite")]
    UnknownEngine(String),
    #[error("cannot copy the database: {0}")]
    Copy(#[from] std::io::Error),
    #[error("{0}")]
    Query(#[from] sqlx::Error),
    #[error("the query gives more than {0} rows; give it a limit")]
    TooManyRows(usize),
    #[error("the query ran longer than {0} seconds and was stopped")]
    TooSlow(u64),
    #[error("a query with the word {0} is refused: it reaches a file that is not the copy")]
    ReachesAnotherFile(&'static str),
}

const WORDS_THAT_REACH_ANOTHER_FILE: [&str; 2] = ["attach", "vacuum"];
const QUERY_TIME: Duration = Duration::from_secs(5);
const QUERY_ROW_LIMIT: usize = 1000;
const OPERATIONS_BETWEEN_TIME_CHECKS: i32 = 1000;
const SQLITE_INTERRUPT: &str = "9";

pub struct Database {
    path: PathBuf,
}

impl Database {
    pub fn parse(url: &str) -> Result<Self, DatabaseError> {
        url.strip_prefix("sqlite://")
            .or_else(|| url.strip_prefix("sqlite:"))
            .map(|path| Self {
                path: PathBuf::from(path),
            })
            .ok_or_else(|| DatabaseError::UnknownEngine(url.to_string()))
    }

    pub async fn query(&self, sql: &str) -> Result<Vec<Map<String, Value>>, DatabaseError> {
        require_only_the_copy(sql)?;
        let copy = tempfile::tempdir()?;
        let mut connection = connect_copy(&self.path, copy.path()).await?;
        stop_after(&mut connection, QUERY_TIME).await?;
        fetch_rows_within_the_limit(&mut connection, sql)
            .await
            .map_err(named_when_stopped)
    }

    pub async fn plan(&self, sql: &str) -> Result<Vec<Map<String, Value>>, DatabaseError> {
        self.query(&format!("EXPLAIN QUERY PLAN {sql}")).await
    }

    pub fn snapshot(&self) -> Result<Snapshot, DatabaseError> {
        let dir = tempfile::tempdir()?;
        let file = copy_with_wal(&self.path, dir.path())?;
        Ok(Snapshot { _dir: dir, file })
    }
}

pub struct Snapshot {
    _dir: tempfile::TempDir,
    file: PathBuf,
}

#[derive(Serialize)]
pub struct TableChanges {
    table: String,
    added: Vec<Map<String, Value>>,
    removed: Vec<Map<String, Value>>,
    changed: Vec<ChangedRow>,
}

#[derive(Serialize)]
pub struct ChangedRow {
    before: Map<String, Value>,
    after: Map<String, Value>,
}

impl Snapshot {
    pub async fn changes(&self, database: &Database) -> Result<Vec<TableChanges>, DatabaseError> {
        let copy = tempfile::tempdir()?;
        let mut connection = connect_copy(&database.path, copy.path()).await?;
        sqlx::query("attach database ? as before")
            .bind(self.file.to_string_lossy().into_owned())
            .execute(&mut connection)
            .await?;
        let earlier = table_names(&mut connection, "before").await?;
        let mut changes = Vec::new();
        for table in table_names(&mut connection, "main").await? {
            let in_before = earlier.contains(&table);
            let table_changes = changes_of_table(&mut connection, table, in_before).await?;
            if !table_changes.is_empty() {
                changes.push(table_changes);
            }
        }
        Ok(changes)
    }
}

impl TableChanges {
    fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

fn require_only_the_copy(sql: &str) -> Result<(), DatabaseError> {
    let refused = sql
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .find_map(word_that_reaches_another_file);
    refused.map_or(Ok(()), |word| Err(DatabaseError::ReachesAnotherFile(word)))
}

fn word_that_reaches_another_file(word: &str) -> Option<&'static str> {
    WORDS_THAT_REACH_ANOTHER_FILE
        .into_iter()
        .find(|refused| refused.eq_ignore_ascii_case(word))
}

async fn connect_copy(database: &Path, dir: &Path) -> Result<SqliteConnection, DatabaseError> {
    let file = copy_with_wal(database, dir)?;
    Ok(SqliteConnectOptions::new().filename(file).connect().await?)
}

async fn stop_after(connection: &mut SqliteConnection, time: Duration) -> Result<(), sqlx::Error> {
    let end = Instant::now() + time;
    connection
        .lock_handle()
        .await?
        .set_progress_handler(OPERATIONS_BETWEEN_TIME_CHECKS, move || Instant::now() < end);
    Ok(())
}

async fn fetch_rows_within_the_limit(
    connection: &mut SqliteConnection,
    sql: &str,
) -> Result<Vec<Map<String, Value>>, DatabaseError> {
    let mut rows = sqlx::query(AssertSqlSafe(sql)).fetch(connection);
    let mut found = Vec::new();
    while let Some(row) = rows.try_next().await? {
        if found.len() == QUERY_ROW_LIMIT {
            return Err(DatabaseError::TooManyRows(QUERY_ROW_LIMIT));
        }
        found.push(row_json(&row));
    }
    Ok(found)
}

fn named_when_stopped(error: DatabaseError) -> DatabaseError {
    match &error {
        DatabaseError::Query(sqlx::Error::Database(database))
            if database.code().as_deref() == Some(SQLITE_INTERRUPT) =>
        {
            DatabaseError::TooSlow(QUERY_TIME.as_secs())
        }
        _ => error,
    }
}

async fn fetch_rows(
    connection: &mut SqliteConnection,
    sql: &str,
) -> Result<Vec<Map<String, Value>>, DatabaseError> {
    let rows = sqlx::query(AssertSqlSafe(sql))
        .fetch_all(connection)
        .await?;
    Ok(rows.iter().map(row_json).collect())
}

async fn table_names(
    connection: &mut SqliteConnection,
    schema: &str,
) -> Result<Vec<String>, DatabaseError> {
    let sql = format!(
        "select name from {schema}.sqlite_master where type = 'table' and name not like 'sqlite_%' order by name"
    );
    Ok(sqlx::query_scalar(AssertSqlSafe(sql))
        .fetch_all(connection)
        .await?)
}

async fn changes_of_table(
    connection: &mut SqliteConnection,
    table: String,
    in_before: bool,
) -> Result<TableChanges, DatabaseError> {
    let name = quoted(&table);
    let except = |from: &str, other: &str| {
        format!("select * from {from}.{name} except select * from {other}.{name}")
    };
    let (added, removed) = if in_before {
        let added = fetch_rows(connection, &except("main", "before")).await?;
        (
            added,
            fetch_rows(connection, &except("before", "main")).await?,
        )
    } else {
        let added = fetch_rows(connection, &format!("select * from main.{name}")).await?;
        (added, Vec::new())
    };
    let key = key_columns(connection, &table).await?;
    Ok(paired_rows(table, &key, added, removed))
}

async fn key_columns(
    connection: &mut SqliteConnection,
    table: &str,
) -> Result<Vec<String>, DatabaseError> {
    Ok(sqlx::query_scalar(
        "select name from pragma_table_info(?1, 'main') where pk > 0 order by pk",
    )
    .bind(table)
    .fetch_all(connection)
    .await?)
}

fn paired_rows(
    table: String,
    key: &[String],
    added: Vec<Map<String, Value>>,
    removed: Vec<Map<String, Value>>,
) -> TableChanges {
    if key.is_empty() {
        return TableChanges {
            table,
            added,
            removed,
            changed: Vec::new(),
        };
    }
    let added_keys: HashSet<String> = added.iter().map(|row| key_of(row, key)).collect();
    let removed_keys: HashSet<String> = removed.iter().map(|row| key_of(row, key)).collect();
    let (after, added): (Vec<_>, Vec<_>) = added
        .into_iter()
        .partition(|row| removed_keys.contains(&key_of(row, key)));
    let (before, removed): (Vec<_>, Vec<_>) = removed
        .into_iter()
        .partition(|row| added_keys.contains(&key_of(row, key)));
    let mut before_by_key: HashMap<String, Map<String, Value>> = before
        .into_iter()
        .map(|row| (key_of(&row, key), row))
        .collect();
    let changed = after
        .into_iter()
        .filter_map(|row| {
            let before = before_by_key.remove(&key_of(&row, key))?;
            Some(ChangedRow { before, after: row })
        })
        .collect();
    TableChanges {
        table,
        added,
        removed,
        changed,
    }
}

fn key_of(row: &Map<String, Value>, key: &[String]) -> String {
    let values = key
        .iter()
        .map(|column| row.get(column).cloned().unwrap_or(Value::Null));
    Value::Array(values.collect()).to_string()
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn copy_with_wal(database: &Path, dir: &Path) -> Result<PathBuf, std::io::Error> {
    let name = database.file_name().unwrap_or_default().to_string_lossy();
    let copy = dir.join(name.as_ref());
    std::fs::copy(database, &copy)?;
    for suffix in ["-wal", "-shm"] {
        let from = database.with_file_name(format!("{name}{suffix}"));
        if from.exists() {
            std::fs::copy(&from, dir.join(format!("{name}{suffix}")))?;
        }
    }
    Ok(copy)
}

fn row_json(row: &SqliteRow) -> Map<String, Value> {
    row.columns()
        .iter()
        .map(|column| {
            let value = row
                .try_get_raw(column.ordinal())
                .map_or(Value::Null, value_json);
            (column.name().to_string(), value)
        })
        .collect()
}

fn value_json(value: SqliteValueRef<'_>) -> Value {
    if value.is_null() {
        return Value::Null;
    }
    match value.type_info().name() {
        "INTEGER" => {
            <i64 as Decode<'_, sqlx::Sqlite>>::decode(value).map_or(Value::Null, Value::from)
        }
        "REAL" => <f64 as Decode<'_, sqlx::Sqlite>>::decode(value)
            .ok()
            .and_then(Number::from_f64)
            .map_or(Value::Null, Value::Number),
        "BLOB" => <Vec<u8> as Decode<'_, sqlx::Sqlite>>::decode(value)
            .map_or(Value::Null, |bytes| Value::String(hex(&bytes))),
        _ => <String as Decode<'_, sqlx::Sqlite>>::decode(value).map_or(Value::Null, Value::String),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
