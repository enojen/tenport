use std::sync::Arc;

use axum::extract::State;
use axum::http::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::CurrentUser;
use super::error::{HttpError, PROBLEM_JSON, Problem};
use super::extract::{Json, Path};
use crate::cluster::{FakeCluster, JobName, JobPhase};

const TICK_PATH: &str = "/try/tick";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(end_job))
        .routes(routes!(tick))
}

#[derive(Deserialize, ToSchema)]
pub struct JobPhaseChange {
    phase: EndedJobPhase,
    #[schema(example = "DeadlineExceeded")]
    reason: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub enum EndedJobPhase {
    Succeeded,
    Failed,
}

#[derive(Serialize, ToSchema)]
pub struct Tick {
    finished_runs: usize,
    buildkit_scaled_down: bool,
}

#[utoipa::path(
    post,
    path = "/try/jobs/{name}",
    security(("bearer" = [])),
    params(("name" = String, Path, description = "The name of the job, the same as the name of its run")),
    request_body(content = JobPhaseChange, description = "The phase the job of the fake cluster ends in. `reason` is the reason of a Failed job, as Kubernetes gives it, such as DeadlineExceeded; the run shows it as its reason, except BackoffLimitExceeded, where the run shows the reason of its pod"),
    responses(
        (status = NO_CONTENT, description = "The job has the new phase. Tenport records the finish of its run at the next tick"),
        (status = BAD_REQUEST, description = "A phase other than Succeeded or Failed, or a reason with Succeeded", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The server is not in try mode, or the fake cluster has no such job", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn end_job(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
    Path(name): Path<String>,
    Json(change): Json<JobPhaseChange>,
) -> Result<StatusCode, HttpError> {
    let cluster = fake_cluster(&state, &format!("/try/jobs/{name}"))?;
    let job = JobName::new(name);
    if !cluster.has_job(&job) {
        return Err(HttpError::NotFound(format!(
            "the fake cluster has no job {}",
            job.as_str()
        )));
    }
    match (change.phase, change.reason) {
        (EndedJobPhase::Succeeded, None) => cluster.set_phase(&job, JobPhase::Succeeded),
        (EndedJobPhase::Failed, None) => cluster.set_phase(&job, JobPhase::Failed),
        (EndedJobPhase::Failed, Some(reason)) => cluster.fail(&job, &reason),
        (EndedJobPhase::Succeeded, Some(_)) => {
            return Err(HttpError::BadRequest(
                "reason: only a Failed job has a reason".to_owned(),
            ));
        }
    }
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/try/tick",
    security(("bearer" = [])),
    responses(
        (status = OK, description = "The background work ran once, in this order: the finished runs are recorded, the queued commit statuses are written, the queued tracker status changes are sent, and buildkitd is scaled down when it is idle. `finished_runs` counts the runs whose finish was recorded", body = Tick),
        (status = NOT_FOUND, description = "The server is not in try mode", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "GitHub or ClickUp did not answer, or answered with an error", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn tick(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
) -> Result<Json<Tick>, HttpError> {
    fake_cluster(&state, TICK_PATH)?;
    let finished_runs = state.runs.record_finished_runs(&state.db).await?;
    state.pull_requests.write_commit_statuses(&state.db).await?;
    state.trackers.send_status_changes(&state.db).await?;
    let buildkit_scaled_down = state
        .runs
        .scale_down_buildkit_when_idle(&state.db, OffsetDateTime::now_utc())
        .await?;
    Ok(Json(Tick {
        finished_runs,
        buildkit_scaled_down,
    }))
}

fn fake_cluster(state: &AppState, path: &str) -> Result<Arc<FakeCluster>, HttpError> {
    state
        .fake_cluster
        .clone()
        .ok_or_else(|| HttpError::NoRoute {
            method: Method::POST,
            path: path.to_owned(),
        })
}
