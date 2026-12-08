use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{Method, Request, Uri};
use axum::middleware;
use axum::routing::get;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

use super::AppState;
use super::error::HttpError;
use super::extract::Json;
use super::limits::limit_requests;
use super::openapi::{ApiDoc, document};
use super::{
    accounts, agents, github_webhooks, health, lanes, projects, pull_requests, reports,
    run_credentials, runs, tasks, tries,
};

pub fn router(state: AppState) -> Router {
    let (router, api) = OpenApiRouter::with_openapi(ApiDoc::openapi())
        .merge(health::routes())
        .merge(accounts::routes())
        .merge(agents::routes())
        .merge(projects::routes())
        .merge(runs::routes())
        .merge(tasks::routes())
        .merge(lanes::routes())
        .merge(pull_requests::routes())
        .merge(reports::routes())
        .merge(run_credentials::routes())
        .merge(github_webhooks::routes())
        .merge(tries::routes())
        .split_for_parts();
    let document = document(api);
    router
        .route("/openapi.json", get(move || async move { Json(document) }))
        .fallback(no_route)
        .method_not_allowed_fallback(no_method)
        .layer(DefaultBodyLimit::max(state.limiter.limits().body_bytes))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            limit_requests,
        ))
        .layer(TraceLayer::new_for_http().make_span_with(request_span))
        .with_state(state)
}

fn request_span<B>(request: &Request<B>) -> tracing::Span {
    let span = tracing::info_span!(
        "request",
        method = %request.method(),
        uri = %request.uri(),
        request_id = tracing::field::Empty,
    );
    if let Some(id) = request
        .headers()
        .get("x-request-id")
        .and_then(|id| id.to_str().ok())
    {
        span.record("request_id", id);
    }
    span
}

async fn no_method(method: Method, uri: Uri) -> HttpError {
    HttpError::MethodNotAllowed {
        method,
        path: uri.path().to_owned(),
    }
}

async fn no_route(method: Method, uri: Uri) -> HttpError {
    HttpError::NoRoute {
        method,
        path: uri.path().to_owned(),
    }
}

#[cfg(test)]
mod tests;
