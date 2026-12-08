use std::sync::Arc;

use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use crate::database::Database;
use crate::records::Records;

pub struct Sidecar {
    pub records: Arc<Records>,
    pub database: Option<Database>,
}

#[derive(Deserialize)]
struct Query {
    sql: String,
}

pub fn router(sidecar: Arc<Sidecar>) -> Router {
    Router::new()
        .route("/records", get(list_records))
        .route("/db", post(query_database))
        .with_state(sidecar)
}

async fn list_records(State(sidecar): State<Arc<Sidecar>>) -> Response {
    Json(json!({ "records": sidecar.records.list() })).into_response()
}

async fn query_database(State(sidecar): State<Arc<Sidecar>>, Json(query): Json<Query>) -> Response {
    let Some(database) = &sidecar.database else {
        return refuse(
            StatusCode::NOT_FOUND,
            "this project has no database".to_string(),
        );
    };
    match database.query(&query.sql).await {
        Ok(rows) => Json(json!({ "rows": rows })).into_response(),
        Err(why) => refuse(StatusCode::BAD_REQUEST, why.to_string()),
    }
}

fn refuse(status: StatusCode, error: String) -> Response {
    (status, Json(json!({ "error": error }))).into_response()
}
