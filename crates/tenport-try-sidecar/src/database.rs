use std::path::{Path, PathBuf};

use serde_json::{Map, Number, Value};
use sqlx::sqlite::{SqliteConnectOptions, SqliteRow, SqliteValueRef};
use sqlx::{AssertSqlSafe, Column, ConnectOptions, Decode, Row, TypeInfo, ValueRef};

#[derive(Debug, thiserror::Error)]
pub enum DatabaseError {
    #[error("the database {0} has an engine that the sidecar does not know; it knows sqlite")]
    UnknownEngine(String),
    #[error("cannot copy the database: {0}")]
    Copy(#[from] std::io::Error),
    #[error("{0}")]
    Query(#[from] sqlx::Error),
}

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
        let copy = tempfile::tempdir()?;
        let file = copy_with_wal(&self.path, copy.path())?;
        let mut connection = SqliteConnectOptions::new().filename(file).connect().await?;
        let rows = sqlx::query(AssertSqlSafe(sql))
            .fetch_all(&mut connection)
            .await?;
        Ok(rows.iter().map(row_json).collect())
    }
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
