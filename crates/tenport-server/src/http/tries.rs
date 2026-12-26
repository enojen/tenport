use axum::extract::State;
use axum::http::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::CurrentUser;
use super::error::{HttpError, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use crate::cluster::{JobName, JobPhase};
use crate::fakes::{FakeRequest, FakeService};

const TICK_PATH: &str = "/try/tick";
const REQUESTS_PATH: &str = "/try/requests";
const HEAD_IN_BASE: &str = "behind";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(end_job, show_job))
        .routes(routes!(tick))
        .routes(routes!(list_fake_requests))
        .routes(routes!(push_branch))
        .routes(routes!(merge_pull_request))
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

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FakeRequestFilter {
    service: Option<FakeService>,
}

#[derive(Deserialize, ToSchema)]
pub struct BranchPush {
    #[schema(example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    sha: String,
}

#[derive(Deserialize, ToSchema)]
pub struct PullRequestMerge {
    #[schema(example = "9f02f4b5d6c7e8f9a0b1c2d3e4f5a6b7c8d9e0f1")]
    merge_commit_sha: String,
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
    let cluster = in_try_mode(
        &state.fake_cluster,
        Method::POST,
        &format!("/try/jobs/{name}"),
    )?;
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
    get,
    path = "/try/jobs/{name}",
    security(("bearer" = [])),
    params(("name" = String, Path, description = "The name of the job, the same as the name of its run")),
    responses(
        (status = OK, description = "The Job manifest that the fake cluster got for the run, as JSON", body = serde_json::Value),
        (status = NOT_FOUND, description = "The server is not in try mode, or the fake cluster has no such job", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn show_job(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
    Path(name): Path<String>,
) -> Result<Json<serde_json::Value>, HttpError> {
    let cluster = in_try_mode(
        &state.fake_cluster,
        Method::GET,
        &format!("/try/jobs/{name}"),
    )?;
    let job = JobName::new(name);
    let manifest = cluster.job(&job).ok_or_else(|| {
        HttpError::NotFound(format!("the fake cluster has no job {}", job.as_str()))
    })?;
    Ok(Json(
        serde_json::to_value(manifest).map_err(|error| HttpError::Internal(Box::new(error)))?,
    ))
}

#[utoipa::path(
    post,
    path = "/try/tick",
    security(("bearer" = [])),
    responses(
        (status = OK, description = "The background work ran once, in this order: the finished runs are recorded, a worker agent that ended before its step is replaced, the queued commit statuses are written, the queued tracker status changes are sent, and buildkitd is scaled down when it is idle. `finished_runs` counts the runs whose finish was recorded", body = Tick),
        (status = NOT_FOUND, description = "The server is not in try mode", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "GitHub or ClickUp did not answer, or answered with an error", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn tick(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
) -> Result<Json<Tick>, HttpError> {
    in_try_mode(&state.fake_cluster, Method::POST, TICK_PATH)?;
    let finished_runs = state.runs.record_finished_runs(&state.db).await?;
    state.steps.replace_ended_worker_agents(&state.db).await?;
    state.pull_requests.write_commit_statuses(&state.db).await?;
    state.trackers.send_status_changes(&state.db).await?;
    let buildkit_scaled_down = state
        .runs
        .scale_buildkit_to_the_check_runs(&state.db, OffsetDateTime::now_utc())
        .await?;
    Ok(Json(Tick {
        finished_runs,
        buildkit_scaled_down,
    }))
}

#[utoipa::path(
    get,
    path = "/try/requests",
    security(("bearer" = [])),
    params(FakeRequestFilter),
    responses(
        (status = OK, description = "The requests that Tenport sent to the fake GitHub and the fake ClickUp, oldest first, with the status each fake answered. `service` gives only the requests to that fake. `body` is the JSON body, a string when the body is not JSON, or null when there is no body", body = Vec<FakeRequest>),
        (status = BAD_REQUEST, description = "A service other than github or clickup", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The server is not in try mode", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn list_fake_requests(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
    Query(filter): Query<FakeRequestFilter>,
) -> Result<Json<Vec<FakeRequest>>, HttpError> {
    let requests = in_try_mode(&state.fake_requests, Method::GET, REQUESTS_PATH)?;
    Ok(Json(requests.list(filter.service)))
}

#[utoipa::path(
    put,
    path = "/try/github/branches/{branch}",
    security(("bearer" = [])),
    params(("branch" = String, Path, description = "The name of the branch; a slash in it is written %2F, such as feat%2F99")),
    request_body(content = BranchPush, description = "The sha the branch points to after the push. The fake GitHub has one state for every repo"),
    responses(
        (status = NO_CONTENT, description = "The fake GitHub has the branch at the sha, and an open pull request of the branch has it as its head"),
        (status = NOT_FOUND, description = "The server is not in try mode", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn push_branch(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
    Path(branch): Path<String>,
    Json(push): Json<BranchPush>,
) -> Result<StatusCode, HttpError> {
    let path = format!("/try/github/branches/{branch}");
    let github = in_try_mode(&state.fake_github, Method::PUT, &path)?;
    github.push_branch(&branch, &push.sha);
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    post,
    path = "/try/github/pulls/{number}/merge",
    security(("bearer" = [])),
    params(("number" = u64, Path, description = "The number of a pull request that Tenport opened on the fake GitHub")),
    request_body(content = PullRequestMerge, description = "The sha of the merge commit. The fake GitHub has one state for every repo"),
    responses(
        (status = NO_CONTENT, description = "The fake GitHub shows the pull request as merged and closed, by a merge commit: its head is in its base. Tenport sees it when it reads the pull request again, such as on a pull_request webhook"),
        (status = NOT_FOUND, description = "The server is not in try mode, or the fake GitHub has no such pull request", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn merge_pull_request(
    State(state): State<AppState>,
    CurrentUser(_user): CurrentUser,
    Path(number): Path<u64>,
    Json(merge): Json<PullRequestMerge>,
) -> Result<StatusCode, HttpError> {
    let path = format!("/try/github/pulls/{number}/merge");
    let github = in_try_mode(&state.fake_github, Method::POST, &path)?;
    let pull = github
        .merge_pull(number, &merge.merge_commit_sha)
        .ok_or_else(|| {
            HttpError::NotFound(format!("the fake GitHub has no pull request {number}"))
        })?;
    let base = pull["base"]["ref"].as_str().unwrap_or_default();
    let head = pull["head"]["sha"].as_str().unwrap_or_default();
    github.set_comparison(base, head, HEAD_IN_BASE);
    Ok(StatusCode::NO_CONTENT)
}

fn in_try_mode<T: Clone>(fake: &Option<T>, method: Method, path: &str) -> Result<T, HttpError> {
    fake.clone().ok_or_else(|| HttpError::NoRoute {
        method,
        path: path.to_owned(),
    })
}
