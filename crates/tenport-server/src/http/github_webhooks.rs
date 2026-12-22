use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::error::{HttpError, PROBLEM_JSON, Problem};
use crate::github::GithubError;
use crate::github_webhooks::{self, GithubWebhooksError};
use crate::pull_requests::PullRequestsError;

pub(super) const WEBHOOK_PATH: &str = "/github/webhook";
const SIGNATURE_HEADER: &str = "x-hub-signature-256";
const EVENT_HEADER: &str = "x-github-event";
const DELIVERY_HEADER: &str = "x-github-delivery";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(receive_github_webhook))
}

#[utoipa::path(
    post,
    path = "/github/webhook",
    params(
        ("X-Hub-Signature-256" = String, Header, description = "`sha256=` and the hex HMAC-SHA256 of the body with the webhook secret of the GitHub App"),
        ("X-GitHub-Event" = String, Header, description = "The event: pull_request, check_run, check_suite, status and push change the pull requests Tenport opened; issues closes the task of the issue; ping and other events are answered and ignored"),
        ("X-GitHub-Delivery" = String, Header, description = "The id of the delivery, written to the log"),
    ),
    request_body(content = Object, description = "The webhook payload of GitHub, as GitHub sends it"),
    responses(
        (status = NO_CONTENT, description = "The webhook is taken. Tenport reads the pull request, its CI and its mergeable from GitHub and writes, as the server, the pr.* events of what changed: pull_request (closed, synchronize, converted_to_draft, ready_for_review), check_run and check_suite (completed), status (not pending), and push to the base branch of open pull requests. For issues (closed) in the repo of a project with a github tracker, it writes task.closed for the task of the issue, also when the task never started; a task that is closed already gets nothing. A pull request that Tenport did not open, an action or event that Tenport does not use, and ping are answered with nothing written"),
        (status = BAD_REQUEST, description = "The body is not the JSON of the event", body = Problem, content_type = PROBLEM_JSON),
        (status = UNAUTHORIZED, description = "No X-Hub-Signature-256, or one that does not match the body", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "Tenport has no webhook secret, so it takes no webhook", body = Problem, content_type = PROBLEM_JSON),
        (status = PAYLOAD_TOO_LARGE, description = "The body is over 2 MB", body = Problem, content_type = PROBLEM_JSON),
        (status = TOO_MANY_REQUESTS, description = "Tenport takes 8 webhooks at a time, and all 8 places are taken; redeliver the webhook later", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "Seconds to wait before asking again"))),
        (status = BAD_GATEWAY, description = "GitHub did not answer a read of Tenport, or answered with an error; redeliver the webhook later", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After); redeliver the webhook later", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn receive_github_webhook(
    State(state): State<AppState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<StatusCode, HttpError> {
    let secret = state
        .github_webhook_secret
        .as_ref()
        .ok_or_else(no_webhook_route)?;
    github_webhooks::verify_signature(secret, header_text(&headers, SIGNATURE_HEADER), &body)?;
    let event = header_text(&headers, EVENT_HEADER).unwrap_or_default();
    let delivery = header_text(&headers, DELIVERY_HEADER).unwrap_or_default();
    tracing::info!(%event, %delivery, "a GitHub webhook");
    github_webhooks::receive(&state.db, &state.pull_requests, event, &body)
        .await
        .inspect_err(
            |error| tracing::warn!(%event, %delivery, %error, "the GitHub webhook failed"),
        )?;
    Ok(StatusCode::NO_CONTENT)
}

fn no_webhook_route() -> HttpError {
    HttpError::NoRoute {
        method: Method::POST,
        path: WEBHOOK_PATH.to_owned(),
    }
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()
}

impl From<GithubWebhooksError> for HttpError {
    fn from(error: GithubWebhooksError) -> Self {
        match error {
            GithubWebhooksError::BadSignature => Self::BadWebhookSignature(error.to_string()),
            GithubWebhooksError::Unreadable { .. } => Self::BadRequest(error.to_string()),
            GithubWebhooksError::PullRequests(PullRequestsError::Github(
                GithubError::RateLimited { retry_after, .. },
            )) => Self::GithubRateLimited { retry_after },
            GithubWebhooksError::PullRequests(
                PullRequestsError::Request { .. }
                | PullRequestsError::Answer { .. }
                | PullRequestsError::NotOnGithub { .. }
                | PullRequestsError::Github(_),
            ) => Self::BadGateway(error.to_string()),
            other => Self::internal(other),
        }
    }
}
