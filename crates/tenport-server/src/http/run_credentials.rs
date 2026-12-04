use axum::extract::State;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::Injector;
use super::error::{HttpError, PROBLEM_JSON, Problem};
use super::extract::Json;
use crate::github::GithubError;
use crate::run_credentials::RunCredentialsError;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(run_credential))
}

#[derive(Deserialize, ToSchema)]
pub struct RunCredentialRequest {
    #[schema(example = "tbxph_ETORSF6tK5Aq-PPCa0hncaILEOC-43LTqxG9R15MW38")]
    placeholder: String,
    #[schema(example = "api.github.com")]
    host: String,
}

#[derive(Serialize, ToSchema)]
pub struct RunCredential {
    value: String,
}

#[utoipa::path(
    post,
    path = "/run-credentials",
    security(("injector" = [])),
    request_body(content = RunCredentialRequest, description = "A placeholder that a box sent, and the host it sent it to"),
    responses(
        (status = OK, description = "The one-hour GitHub App token for the repository of the open Job that has this placeholder", body = RunCredential),
        (status = BAD_REQUEST, description = "The body is not a placeholder and a host", body = Problem, content_type = PROBLEM_JSON),
        (status = UNAUTHORIZED, description = "No injector token, or another one", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "No open Job of Tenport has this placeholder, the host is not GitHub, or the GitHub App is not installed on the repository", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After: the seconds GitHub asks to wait)", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn run_credential(
    State(state): State<AppState>,
    _injector: Injector,
    Json(body): Json<RunCredentialRequest>,
) -> Result<Json<RunCredential>, HttpError> {
    let value = state
        .run_credentials
        .repo_token(&state.db, &body.placeholder, &body.host)
        .await?;
    Ok(Json(RunCredential { value }))
}

impl From<RunCredentialsError> for HttpError {
    fn from(error: RunCredentialsError) -> Self {
        match error {
            RunCredentialsError::NoRunCredential { .. }
            | RunCredentialsError::Github(GithubError::NotInstalled { .. }) => {
                Self::NotFound(error.to_string())
            }
            RunCredentialsError::Github(GithubError::RateLimited { retry_after, .. }) => {
                Self::GithubRateLimited { retry_after }
            }
            other => Self::internal(other),
        }
    }
}
