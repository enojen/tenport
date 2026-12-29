use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::{Caller, CurrentUser};
use super::error::{HttpError, NotMember, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use super::page::{Page, PageQuery, Paged};
use crate::github::GithubError;
use crate::projects::ProjectId;
use crate::pull_requests::{
    self, CiResult, OpenedOrUpdated, PullRequestNumber, PullRequestState, PullRequestsError,
    WantedPullRequest,
};
use crate::tasks::TaskId;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(open_pull_request, list_pull_requests))
        .routes(routes!(find_pull_request))
}

#[derive(Deserialize, ToSchema)]
pub struct NewPullRequest {
    #[schema(value_type = String)]
    project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    task: TaskId,
    #[serde(default)]
    ready: bool,
}

#[derive(Serialize, ToSchema)]
pub struct PullRequest {
    project: String,
    #[schema(example = "TEN-301")]
    task: String,
    #[schema(value_type = i64, example = 12)]
    number: PullRequestNumber,
    #[schema(example = "https://github.com/enojen/tenport/pull/12")]
    url: String,
    draft: bool,
    state: PullRequestState,
    #[schema(example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    head_sha: Option<String>,
    ci: Option<CiResult>,
    merged: bool,
    #[schema(example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    merge_commit_sha: Option<String>,
    head_in_base: Option<bool>,
    mergeable: Option<bool>,
    #[schema(example = "clean")]
    mergeable_state: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskPullRequests {
    #[param(value_type = String)]
    project: ProjectId,
    #[param(value_type = String, example = "TEN-301")]
    task: TaskId,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct PullRequestProject {
    #[param(value_type = String)]
    project: ProjectId,
}

#[utoipa::path(
    post,
    path = "/pull-requests",
    description = "A run token opens or updates only the pull request of the task of its run, as the user who started the run",
    security(("bearer" = [])),
    request_body(content = NewPullRequest, description = "Opens the pull request of the task's branch, or updates the open one. The branch and base are those of the task's task.started. The title is the task's title, else the title in the tracker, else the task id. The body is the description that Tenport writes from the events of the task (the sections Intent, Decisions, Proofs, New words, Try and Review, where Try is only there when the task has a Try record or a Try run; a `description` that an older client sends is not read), then a Checks section with the summary of the last check.finished of the fast tier and, when there is one, of the full tier. A new pull request is a draft unless `ready`; `ready` also marks an open draft ready. Then Tenport reads the CI that the repository expects at the branch head: when the rules of the base branch require no status checks and no workflow in .github/workflows runs on pull_request or pull_request_target, and the head has no checks, Tenport writes pr.changed with `ci` `none` at once; else the CI stays `pending` until it finishes. Tenport never merges"),
    responses(
        (status = CREATED, description = "A new pull request is open; Tenport wrote pr.opened", body = PullRequest),
        (status = OK, description = "The open pull request of the branch has the new title and body", body = PullRequest),
        (status = BAD_REQUEST, description = "Not a project id or a task id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project's organization, or a run token opens the pull request of another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The task has no branch and base, the branch is not on GitHub, the task has no check.finished of the fast tier, that check is not at the branch head (stale checks), or the GitHub App is not installed on the repository", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "GitHub did not answer, or answered with an error", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After: the seconds GitHub asks to wait)", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn open_pull_request(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<NewPullRequest>,
) -> Result<(StatusCode, Json<PullRequest>), HttpError> {
    if let Caller::Run(run) = &caller {
        run.require_task(&body.project, &body.task)?;
    }
    let wanted = WantedPullRequest {
        project: body.project,
        task: body.task,
        ready: body.ready,
    };
    let written = state
        .pull_requests
        .open_or_update(&state.db, caller.user_id(), &wanted)
        .await?;
    Ok(match written {
        OpenedOrUpdated::Opened(opened) => (StatusCode::CREATED, Json(opened.into())),
        OpenedOrUpdated::Updated(updated) => (StatusCode::OK, Json(updated.into())),
    })
}

#[utoipa::path(
    get,
    path = "/pull-requests",
    security(("bearer" = [])),
    params(TaskPullRequests, PageQuery),
    responses(
        (status = OK, description = "The pull requests Tenport opened for the task, the newest first; a Link header with rel=\"next\" gives the next page", body = Vec<PullRequest>,
            headers(("Link" = String, description = "The next page, when there is one"))),
        (status = BAD_REQUEST, description = "No project or task, an id that is not valid, a limit out of 1 to 100, or an after that is not a number", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
    ),
)]
pub async fn list_pull_requests(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<TaskPullRequests>,
    Query(page): Query<PageQuery>,
) -> Result<Paged<PullRequest>, HttpError> {
    let page = Page::try_from(page)?;
    let after = page.parse_after(str::parse::<i64>)?;
    let found = pull_requests::list_of_task(
        &state.db,
        &user.id,
        &query.project,
        &query.task,
        after.map(PullRequestNumber::from),
        page.rows_to_read(),
    )
    .await?;
    let listed = found.into_iter().map(PullRequest::from).collect();
    Ok(Paged::new(listed, &page, &uri, |pull_request| {
        pull_request.number.to_string()
    }))
}

#[utoipa::path(
    get,
    path = "/pull-requests/{number}",
    security(("bearer" = [])),
    params(("number" = i64, Path, description = "The number of the pull request on GitHub"), PullRequestProject),
    responses(
        (status = OK, description = "The pull request as Tenport stored it. For an open one Tenport first reads `mergeable` and `mergeable_state` from GitHub and writes pr.changed when they changed (GitHub sends no webhook for them); when GitHub does not answer, the stored values come back. Tenport takes GitHub's webhooks, and when it starts it reads each open one from GitHub once: each change that Tenport reads is one pr.changed with only the fields that changed: `head_sha` (a new head makes `ci` `pending` again), `ci`, `draft`, `mergeable` and `mergeable_state` as GitHub has them, and `state`, `merge_commit_sha` and `head_in_base` when the pull request is merged or closed", body = PullRequest),
        (status = BAD_REQUEST, description = "Not a number or a project id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
        (status = NOT_FOUND, description = "Tenport opened no such pull request in the project", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn find_pull_request(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(number): Path<PullRequestNumber>,
    Query(query): Query<PullRequestProject>,
) -> Result<Json<PullRequest>, HttpError> {
    let found = state
        .pull_requests
        .find_with_live_mergeable(&state.db, &user.id, &query.project, number)
        .await?;
    Ok(Json(found.into()))
}

impl From<pull_requests::PullRequest> for PullRequest {
    fn from(pull_request: pull_requests::PullRequest) -> Self {
        Self {
            merged: pull_request.merged(),
            project: pull_request.project.to_string(),
            task: pull_request.task.to_string(),
            number: pull_request.number,
            url: pull_request.url,
            draft: pull_request.draft,
            state: pull_request.state,
            head_sha: pull_request.head_sha.map(String::from),
            ci: pull_request.ci,
            merge_commit_sha: pull_request.merge_commit_sha.map(String::from),
            head_in_base: pull_request.head_in_base,
            mergeable: pull_request.mergeable,
            mergeable_state: pull_request.mergeable_state,
        }
    }
}

impl From<PullRequestsError> for HttpError {
    fn from(error: PullRequestsError) -> Self {
        match error {
            PullRequestsError::Projects(error) => error.into(),
            PullRequestsError::Tasks(error) => error.into(),
            PullRequestsError::NotFound { .. } => Self::NotFound(error.to_string()),
            PullRequestsError::NoBranch { .. }
            | PullRequestsError::BranchNotPushed { .. }
            | PullRequestsError::NoFastCheck { .. }
            | PullRequestsError::StaleChecks { .. }
            | PullRequestsError::Github(GithubError::NotInstalled { .. }) => {
                Self::Conflict(error.to_string())
            }
            PullRequestsError::Github(GithubError::RateLimited { retry_after, .. }) => {
                Self::GithubRateLimited { retry_after }
            }
            PullRequestsError::Request { .. }
            | PullRequestsError::Answer { .. }
            | PullRequestsError::Graphql { .. }
            | PullRequestsError::Github(_) => Self::BadGateway(error.to_string()),
            other => Self::internal(other),
        }
    }
}
