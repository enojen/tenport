use std::sync::{Arc, Mutex};

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use std::time::Instant;

use serde::Deserialize;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;

use crate::database::{Database, DatabaseError, Snapshot};
use crate::records::{QueryRecord, Record, Records, milliseconds_since};

pub struct Sidecar {
    pub records: Arc<Records>,
    pub database: Option<Database>,
    snapshot: Mutex<Option<Arc<Snapshot>>>,
}

#[derive(Deserialize)]
struct Query {
    sql: String,
}

#[derive(Deserialize)]
struct Scenario {
    scenario: u32,
}

pub fn router(sidecar: Arc<Sidecar>) -> Router {
    Router::new()
        .route("/records", get(list_records))
        .route("/db", post(query_database))
        .route("/scenario", post(start_scenario).get(show_scenario))
        .route("/plan", post(show_plan))
        .route("/changes", get(list_changes))
        .with_state(sidecar)
}

async fn list_records(State(sidecar): State<Arc<Sidecar>>) -> Response {
    Json(json!({ "records": sidecar.records.list() })).into_response()
}

async fn start_scenario(
    State(sidecar): State<Arc<Sidecar>>,
    Json(body): Json<Scenario>,
) -> Response {
    match sidecar.start_scenario(body.scenario) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => refuse(StatusCode::INTERNAL_SERVER_ERROR, why.to_string()),
    }
}

async fn show_scenario(State(sidecar): State<Arc<Sidecar>>) -> Response {
    Json(json!({ "scenario": sidecar.records.scenario() })).into_response()
}

async fn query_database(State(sidecar): State<Arc<Sidecar>>, Json(query): Json<Query>) -> Response {
    let Some(database) = &sidecar.database else {
        return no_database();
    };
    match sidecar.query_and_record(database, query.sql).await {
        Ok(rows) => Json(json!({ "rows": rows })).into_response(),
        Err(why) => refuse(StatusCode::BAD_REQUEST, why),
    }
}

async fn show_plan(State(sidecar): State<Arc<Sidecar>>, Json(query): Json<Query>) -> Response {
    let Some(database) = &sidecar.database else {
        return no_database();
    };
    match database.plan(&query.sql).await {
        Ok(rows) => Json(json!({ "rows": rows })).into_response(),
        Err(why) => refuse(StatusCode::BAD_REQUEST, why.to_string()),
    }
}

async fn list_changes(State(sidecar): State<Arc<Sidecar>>) -> Response {
    let Some(database) = &sidecar.database else {
        return no_database();
    };
    let Some(snapshot) = sidecar.started_snapshot() else {
        return refuse(StatusCode::CONFLICT, "no scenario is started".to_string());
    };
    match snapshot.changes(database).await {
        Ok(tables) => Json(json!({ "tables": tables })).into_response(),
        Err(why) => refuse(StatusCode::INTERNAL_SERVER_ERROR, why.to_string()),
    }
}

impl Sidecar {
    pub fn new(records: Arc<Records>, database: Option<Database>) -> Self {
        Self {
            records,
            database,
            snapshot: Mutex::default(),
        }
    }

    fn start_scenario(&self, scenario: u32) -> Result<(), DatabaseError> {
        let snapshot = self.database.as_ref().map(Database::snapshot).transpose()?;
        *self.snapshot.lock().unwrap_or_else(|e| e.into_inner()) = snapshot.map(Arc::new);
        self.records.start_scenario(scenario);
        Ok(())
    }

    fn started_snapshot(&self) -> Option<Arc<Snapshot>> {
        self.snapshot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    async fn query_and_record(
        &self,
        database: &Database,
        sql: String,
    ) -> Result<Vec<Map<String, Value>>, String> {
        let started_at = OffsetDateTime::now_utc();
        let started = Instant::now();
        let scenario = self.records.scenario();
        let result = database.query(&sql).await.map_err(|e| e.to_string());
        self.records.push(Record::Query(QueryRecord {
            sql,
            rows: result.as_ref().ok().cloned(),
            error: result.as_ref().err().cloned(),
            started_at,
            duration_ms: milliseconds_since(started),
            scenario,
        }));
        result
    }
}

fn no_database() -> Response {
    refuse(
        StatusCode::NOT_FOUND,
        "this project has no database".to_string(),
    )
}

fn refuse(status: StatusCode, error: String) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}

#[cfg(test)]
mod tests;
