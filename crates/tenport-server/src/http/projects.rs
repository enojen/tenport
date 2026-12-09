use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::CurrentUser;
use super::error::{HttpError, NotMember, NotProjectAdmin, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use super::page::{Page, PageQuery, Paged};
use crate::accounts::OrganizationId;
use crate::description::Description;
use crate::name::Name;
use crate::projects::{
    self, ProjectId, ProjectSecret, ProjectsError, Repo, SecretState, SecretValue,
};
use crate::tracker::TrackerSettings;
use time::OffsetDateTime;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(add_project, list_projects))
        .routes(routes!(write_secret, delete_secret))
        .routes(routes!(list_secrets))
        .routes(routes!(write_tracker, find_tracker, delete_tracker))
}

#[derive(Deserialize, ToSchema)]
pub struct NewProject {
    #[schema(value_type = String)]
    organization: OrganizationId,
    #[schema(value_type = String)]
    name: Name,
    #[schema(value_type = String, example = "enojen/tenport")]
    repo: Repo,
    #[schema(value_type = Option<String>, min_length = 1, max_length = 200)]
    description: Option<Description>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct DescriptionQuery {
    #[param(value_type = Option<String>)]
    description: Option<Description>,
}

#[derive(Serialize, ToSchema)]
pub struct Project {
    id: String,
    organization: String,
    name: String,
    repo: String,
    description: Option<String>,
}

#[utoipa::path(
    post,
    path = "/projects",
    security(("bearer" = [])),
    request_body = NewProject,
    responses(
        (status = CREATED, description = "The project is added", body = Project),
        (status = BAD_REQUEST, description = "The body is not a valid new project", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not an admin of the organization", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn add_project(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Json(body): Json<NewProject>,
) -> Result<(StatusCode, Json<Project>), HttpError> {
    let new = projects::NewProject {
        organization: body.organization,
        name: body.name,
        repo: body.repo,
        description: body.description.clone(),
    };
    let project = projects::add(&state.db, &user.id, new).await?;
    let description = body.description;
    Ok((
        StatusCode::CREATED,
        Json(project_with_description(project, description)),
    ))
}

#[utoipa::path(
    get,
    path = "/projects",
    security(("bearer" = [])),
    params(PageQuery, DescriptionQuery),
    responses(
        (status = OK, description = "The projects of the user's organizations, by name, only those with exactly the given description when the query has one; a Link header with rel=\"next\" gives the next page", body = Vec<Project>,
            headers(("Link" = String, description = "The next page, when there is one"))),
        (status = BAD_REQUEST, description = "A limit out of 1 to 100, or an after that is not a project id", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn list_projects(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<PageQuery>,
    Query(filter): Query<DescriptionQuery>,
) -> Result<Paged<Project>, HttpError> {
    let page = Page::try_from(query)?;
    let after = page.parse_after(ProjectId::parse)?;
    let found = projects::list_of_user(
        &state.db,
        &user.id,
        after.as_ref(),
        filter.description.as_ref(),
        page.rows_to_read(),
    )
    .await?;
    let mut projects = Vec::with_capacity(found.len());
    for project in found {
        let description = projects::find_description(&state.db, &project.id).await?;
        projects.push(project_with_description(project, description));
    }
    Ok(Paged::new(projects, &page, &uri, |project| {
        project.id.clone()
    }))
}

fn project_with_description(
    project: projects::Project,
    description: Option<Description>,
) -> Project {
    Project {
        id: project.id.to_string(),
        organization: project.organization.to_string(),
        name: project.name.into(),
        repo: project.repo.into(),
        description: description.map(Into::into),
    }
}

#[derive(Deserialize, ToSchema)]
pub struct NewSecretValue {
    #[schema(value_type = String, min_length = 1, max_length = 4096)]
    value: SecretValue,
}

#[derive(Serialize, ToSchema)]
pub struct Secret {
    name: ProjectSecret,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    changed: OffsetDateTime,
}

impl From<SecretState> for Secret {
    fn from(state: SecretState) -> Self {
        Self {
            name: state.secret,
            changed: state.changed,
        }
    }
}

#[utoipa::path(
    put,
    path = "/projects/{project}/secrets/{name}",
    security(("bearer" = [])),
    params(
        ("project" = String, Path, description = "The id of the project"),
        ("name" = ProjectSecret, Path, description = "The name of the secret"),
    ),
    request_body = NewSecretValue,
    responses(
        (status = OK, description = "The secret is written to the Secret project-<project id>; Tenport keeps no copy and gives back only its name", body = Secret),
        (status = BAD_REQUEST, description = "A name Tenport does not know, or a value that is empty or too long", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotProjectAdmin),
    ),
)]
pub async fn write_secret(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((project, name)): Path<(ProjectId, ProjectSecret)>,
    Json(body): Json<NewSecretValue>,
) -> Result<Json<Secret>, HttpError> {
    let cluster = state.cluster.as_ref();
    let written =
        projects::write_secret(&state.db, cluster, &user.id, &project, name, &body.value).await?;
    Ok(Json(written.into()))
}

#[utoipa::path(
    delete,
    path = "/projects/{project}/secrets/{name}",
    security(("bearer" = [])),
    params(
        ("project" = String, Path, description = "The id of the project"),
        ("name" = ProjectSecret, Path, description = "The name of the secret"),
    ),
    responses(
        (status = NO_CONTENT, description = "The secret is deleted from the Secret project-<project id>"),
        (status = BAD_REQUEST, description = "A name Tenport does not know", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotProjectAdmin),
        (status = NOT_FOUND, description = "The project has no such secret", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn delete_secret(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path((project, name)): Path<(ProjectId, ProjectSecret)>,
) -> Result<StatusCode, HttpError> {
    let cluster = state.cluster.as_ref();
    projects::delete_secret(&state.db, cluster, &user.id, &project, name).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[utoipa::path(
    get,
    path = "/projects/{project}/secrets",
    security(("bearer" = [])),
    params(("project" = String, Path, description = "The id of the project")),
    responses(
        (status = OK, description = "The secrets that Tenport wrote for the project, by name: never their values", body = Vec<Secret>),
        (status = FORBIDDEN, response = NotMember),
    ),
)]
pub async fn list_secrets(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(project): Path<ProjectId>,
) -> Result<Json<Vec<Secret>>, HttpError> {
    let found = projects::list_secrets(&state.db, &user.id, &project).await?;
    Ok(Json(found.into_iter().map(Secret::from).collect()))
}

#[utoipa::path(
    put,
    path = "/projects/{project}/tracker",
    security(("bearer" = [])),
    params(("project" = String, Path, description = "The id of the project")),
    request_body = TrackerSettings,
    responses(
        (status = OK, description = "The tracker of the project. `statuses` are the tracker's own names; a status left out is not changed. The key is the secret tracker_api_key, for ClickUp only: a github tracker uses the GitHub App on the repository of the project", body = TrackerSettings),
        (status = BAD_REQUEST, description = "A kind Tenport does not know, list or parent for a github tracker, or a github status that is not open or closed", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotProjectAdmin),
    ),
)]
pub async fn write_tracker(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(project): Path<ProjectId>,
    Json(body): Json<TrackerSettings>,
) -> Result<Json<TrackerSettings>, HttpError> {
    let written = projects::write_tracker(&state.db, &user.id, &project, body).await?;
    Ok(Json(written))
}

#[utoipa::path(
    get,
    path = "/projects/{project}/tracker",
    security(("bearer" = [])),
    params(("project" = String, Path, description = "The id of the project")),
    responses(
        (status = OK, description = "The tracker of the project, never its key", body = TrackerSettings),
        (status = FORBIDDEN, response = NotMember),
        (status = NOT_FOUND, description = "The project has no tracker", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn find_tracker(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(project): Path<ProjectId>,
) -> Result<Json<TrackerSettings>, HttpError> {
    let found = projects::find_tracker(&state.db, &user.id, &project).await?;
    Ok(Json(found))
}

#[utoipa::path(
    delete,
    path = "/projects/{project}/tracker",
    security(("bearer" = [])),
    params(("project" = String, Path, description = "The id of the project")),
    responses(
        (status = NO_CONTENT, description = "The project has no tracker now; the secret tracker_api_key stays until it is deleted"),
        (status = FORBIDDEN, response = NotProjectAdmin),
        (status = NOT_FOUND, description = "The project has no tracker", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn delete_tracker(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(project): Path<ProjectId>,
) -> Result<StatusCode, HttpError> {
    projects::delete_tracker(&state.db, &user.id, &project).await?;
    Ok(StatusCode::NO_CONTENT)
}

impl From<ProjectsError> for HttpError {
    fn from(error: ProjectsError) -> Self {
        match error {
            ProjectsError::NotAdmin { .. }
            | ProjectsError::NotMember { .. }
            | ProjectsError::NotProjectAdmin { .. } => Self::Forbidden(error.to_string()),
            ProjectsError::SecretNotSet { .. } | ProjectsError::TrackerNotSet { .. } => {
                Self::NotFound(error.to_string())
            }
            other => Self::internal(other),
        }
    }
}
