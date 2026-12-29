use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::CurrentUser;
use super::error::{HttpError, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use super::page::{Page, PageQuery, Paged};
use crate::accounts::{self, OrganizationId, UserId};
use crate::events::{EventId, EventsError, Positioned};
use crate::lanes::{
    self, Lane, LaneId, LanePhasePlanned, LaneSummary, LaneText, LanesError, LanesEvent,
    PhaseNumber, ReportedLaneEvent,
};
use crate::name::Name;
use crate::projects::ProjectId;
use crate::tasks::{self, TaskCreated, TaskId};
use crate::tracker::{NewTrackerTask, TrackerUrl};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(list_lanes))
        .routes(routes!(read_lane))
        .routes(routes!(add_lane_task))
        .routes(routes!(order_lane_tasks))
        .routes(routes!(plan_phase))
        .routes(routes!(list_lane_events))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LaneOrganization {
    #[doc = "The organization of the lane; left out, the only organization of the user"]
    #[param(value_type = Option<String>, example = "o-k3x9qa")]
    organization: Option<OrganizationId>,
}

#[derive(Serialize, ToSchema)]
pub struct StoredLaneEvent {
    #[schema(example = 3)]
    position: i64,
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    id: EventId,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    at: OffsetDateTime,
    #[serde(flatten)]
    event: LanesEvent,
}

#[utoipa::path(
    get,
    path = "/lanes",
    security(("bearer" = [])),
    params(LaneOrganization),
    responses(
        (status = OK, description = "The lanes of the organization, the newest opened first. Each has its goal, the time it was opened, the time of its last event and its phases in order; no tasks and no handoff: GET /lanes/{lane} gives those", body = Vec<LaneSummary>),
        (status = BAD_REQUEST, description = "Not an organization id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn list_lanes(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Query(query): Query<LaneOrganization>,
) -> Result<Json<Vec<LaneSummary>>, HttpError> {
    let organization = resolve_organization(&state, &user.id, query.organization).await?;
    let found = lanes::list(&state.db, &user.id, &organization).await?;
    Ok(Json(found))
}

#[utoipa::path(
    get,
    path = "/lanes/{lane}",
    security(("bearer" = [])),
    params(("lane" = String, Path, description = "The lane id, such as thin-tenbox"), LaneOrganization),
    responses(
        (status = OK, description = "The lane: its goal, its phases in order, each with its tasks, the fields of its last handoff and the projects of its tasks with their repos. A task is `not_started` before its task.started, `started` after it, and `closed` after its task.closed. `progress` says more: `not_started`; `waiting` (not started, and a task it waits for in `after` is not closed); `working` (started, no open card, no open PR); `asking` (a card.opened with no card.answered); `pr_open` (a PR that is not merged or closed); `merged` (a pr.changed with `state` merged, task not closed); `closed`", body = Lane),
        (status = BAD_REQUEST, description = "Not a lane id or an organization id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The organization has no such lane", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn read_lane(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(lane): Path<LaneId>,
    Query(query): Query<LaneOrganization>,
) -> Result<Json<Lane>, HttpError> {
    let organization = resolve_organization(&state, &user.id, query.organization).await?;
    let found = lanes::find(&state.db, &user.id, &organization, &lane).await?;
    Ok(Json(found))
}

#[derive(Deserialize, ToSchema)]
pub struct NewLaneTask {
    #[doc = "The organization of the lane; left out, the only organization of the user"]
    #[schema(value_type = Option<String>, example = "o-k3x9qa")]
    organization: Option<OrganizationId>,
    #[schema(value_type = i64, example = 1)]
    phase: PhaseNumber,
    #[doc = "The name of the project in the organization of the lane"]
    #[schema(value_type = String, example = "tenbox")]
    project_name: Name,
    #[doc = "A task that exists; give it, or title and description for a new task"]
    #[schema(value_type = Option<String>, example = "TEN-301")]
    task: Option<TaskId>,
    #[doc = "The title of a new task"]
    #[schema(value_type = Option<String>, example = "Read a task through Tenport")]
    title: Option<Name>,
    #[doc = "The description of a new task, written as it is"]
    description: Option<String>,
}

#[derive(Serialize, ToSchema)]
pub struct AddedLaneTask {
    project: String,
    #[schema(example = "TEN-301")]
    task: String,
    #[doc = "The tracker URL of the task; none for a task that exists and whose URL Tenport does not know"]
    url: Option<String>,
    phase: i64,
}

#[utoipa::path(
    post,
    path = "/lanes/{lane}/tasks",
    description = "Adds a task to a phase of the lane and writes lane.task_added. With title and description it first writes a new task in the tracker of the project, as POST /tasks does; with task it adds a task that exists and writes nothing in the tracker. The phase and the project are checked before the tracker is written",
    security(("bearer" = [])),
    params(("lane" = String, Path, description = "The lane id, such as thin-tenbox")),
    request_body = NewLaneTask,
    responses(
        (status = CREATED, description = "The task is in the phase", body = AddedLaneTask),
        (status = BAD_REQUEST, description = "Not a lane id, an organization id or a phase number; both task and title, or neither; no project of that name in the organization, or more than one", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The organization has no such lane", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The lane is closed, the lane has no such phase or the phase is finished, the task is in a lane already, or the project has no tracker", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "The tracker did not answer, or answered with an error", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn add_lane_task(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(lane): Path<LaneId>,
    Json(body): Json<NewLaneTask>,
) -> Result<(StatusCode, Json<AddedLaneTask>), HttpError> {
    let organization = resolve_organization(&state, &user.id, body.organization).await?;
    let place = lanes::LaneTaskPlace {
        organization,
        lane,
        phase: body.phase,
        project_name: body.project_name,
    };
    let wanted = wanted_task(body.task, body.title, body.description)?;
    let project = lanes::find_task_project(&state.db, &user.id, &place).await?;
    let (task, url) = match wanted {
        WantedTask::Existing(task) => {
            let url = lanes::find_task_url(&state.db, &project, &task).await?;
            (task, url.map(String::from))
        }
        WantedTask::New(new) => open_tracker_task(&state, &user.id, &project, new).await?,
    };
    let added = lanes::LaneTaskAdded {
        organization: place.organization,
        lane: place.lane,
        phase: place.phase,
        project,
        task,
    };
    let added = lanes::add_task(&state.db, &user.id, added).await?;
    let answer = AddedLaneTask {
        project: added.project.into(),
        task: added.task.into(),
        url,
        phase: added.phase.get(),
    };
    Ok((StatusCode::CREATED, Json(answer)))
}

enum WantedTask {
    Existing(TaskId),
    New(NewTrackerTask),
}

fn wanted_task(
    task: Option<TaskId>,
    title: Option<Name>,
    description: Option<String>,
) -> Result<WantedTask, HttpError> {
    match (task, title) {
        (Some(task), None) => Ok(WantedTask::Existing(task)),
        (None, Some(title)) => Ok(WantedTask::New(NewTrackerTask::new(
            title,
            description.unwrap_or_default(),
            Vec::new(),
            false,
        ))),
        _ => Err(HttpError::BadRequest(
            "give task for a task that exists, or title and description for a new one".to_owned(),
        )),
    }
}

async fn open_tracker_task(
    state: &AppState,
    user: &UserId,
    project: &ProjectId,
    new: NewTrackerTask,
) -> Result<(TaskId, Option<String>), HttpError> {
    let created = state
        .trackers
        .create_task(&state.db, user, project, &new)
        .await?;
    let task = TaskId::parse(&created.id).map_err(HttpError::internal)?;
    if let Ok(url) = TrackerUrl::parse(&created.url) {
        let written = TaskCreated {
            project: project.clone(),
            task: task.clone(),
            title: new.title.clone(),
            url,
        };
        tasks::record_created(&state.db, user, written).await?;
    }
    Ok((task, Some(created.url)))
}

#[derive(Deserialize, ToSchema)]
pub struct NewTaskOrder {
    #[doc = "The organization of the lane; left out, the only organization of the user"]
    #[schema(value_type = Option<String>, example = "o-k3x9qa")]
    organization: Option<OrganizationId>,
    #[doc = "The project of the task that waits, by its name"]
    #[schema(value_type = String, example = "tenbox")]
    project_name: Name,
    #[doc = "The task that waits"]
    #[schema(value_type = String, example = "TEN-302")]
    task: TaskId,
    #[doc = "The project of the task that is waited for, by its name"]
    #[schema(value_type = String, example = "tenport")]
    on_project_name: Name,
    #[doc = "The task that is waited for"]
    #[schema(value_type = String, example = "TEN-301")]
    on_task: TaskId,
    #[doc = "true writes lane.task_after_removed, else lane.task_after_added"]
    #[serde(default)]
    removed: bool,
}

#[derive(Serialize, ToSchema)]
pub struct TaskOrder {
    project: String,
    #[schema(example = "TEN-302")]
    task: String,
    on_project: String,
    #[schema(example = "TEN-301")]
    on_task: String,
    removed: bool,
}

#[utoipa::path(
    post,
    path = "/lanes/{lane}/task-orders",
    description = "Sets the order of two tasks of the lane by the names of their projects: lane.task_after_added (the task waits for the task on), or lane.task_after_removed with removed",
    security(("bearer" = [])),
    params(("lane" = String, Path, description = "The lane id, such as thin-tenbox")),
    request_body = NewTaskOrder,
    responses(
        (status = OK, description = "The order is written, with the project ids", body = TaskOrder),
        (status = BAD_REQUEST, description = "Not a lane id, an organization id or a task id; no project of that name in the organization, or more than one", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The organization has no such lane", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The lane is closed, a task is not in the lane, the order exists already (or none to remove), or it makes a cycle", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn order_lane_tasks(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(lane): Path<LaneId>,
    Json(body): Json<NewTaskOrder>,
) -> Result<Json<TaskOrder>, HttpError> {
    let organization = resolve_organization(&state, &user.id, body.organization).await?;
    let order = lanes::NamedTaskOrder {
        organization,
        lane,
        project_name: body.project_name,
        task: body.task,
        on_project_name: body.on_project_name,
        on_task: body.on_task,
        removed: body.removed,
    };
    let after = lanes::order_tasks(&state.db, &user.id, order).await?;
    Ok(Json(TaskOrder {
        project: after.project.into(),
        task: after.task.into(),
        on_project: after.on_project.into(),
        on_task: after.on_task.into(),
        removed: body.removed,
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct NewPhase {
    #[doc = "The organization of the lane; left out, the only organization of the user"]
    #[schema(value_type = Option<String>, example = "o-k3x9qa")]
    organization: Option<OrganizationId>,
    #[schema(value_type = String, example = "Delete the old flow")]
    name: Name,
    #[schema(value_type = String, example = "No command of the old flow is left")]
    done_when: LaneText,
}

#[utoipa::path(
    post,
    path = "/lanes/{lane}/phases",
    description = "Plans the next phase of the lane: Tenport gives it the next number and writes lane.phase_planned, so two clients that plan at once get two numbers",
    security(("bearer" = [])),
    params(("lane" = String, Path, description = "The lane id, such as thin-tenbox")),
    request_body = NewPhase,
    responses(
        (status = CREATED, description = "The phase is planned: the lane.phase_planned that Tenport wrote, with its number", body = LanePhasePlanned),
        (status = BAD_REQUEST, description = "Not a lane id or an organization id, an empty name or done_when, or one that is too long", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The organization has no such lane", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The lane is closed", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn plan_phase(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(lane): Path<LaneId>,
    Json(body): Json<NewPhase>,
) -> Result<(StatusCode, Json<LanePhasePlanned>), HttpError> {
    let organization = resolve_organization(&state, &user.id, body.organization).await?;
    let new = lanes::NewPhase {
        organization,
        lane,
        name: body.name,
        done_when: body.done_when,
    };
    let planned = lanes::plan_phase(&state.db, &user.id, new).await?;
    Ok((StatusCode::CREATED, Json(planned)))
}

#[utoipa::path(
    get,
    path = "/lanes/{lane}/events",
    security(("bearer" = [])),
    params(("lane" = String, Path, description = "The lane id, such as thin-tenbox"), LaneOrganization, PageQuery),
    responses(
        (status = OK, description = "The events of the lane in the order Tenport stored them: by position, 1, 2, 3 within the lane. `after` takes a position and gives only the events stored after it. A Link header with rel=\"next\" gives the next page", body = Vec<StoredLaneEvent>,
            headers(("Link" = String, description = "The next page, when there is one"))),
        (status = BAD_REQUEST, description = "Not a lane id or an organization id, a limit out of 1 to 100, or an after that is not a position", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the organization", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn list_lane_events(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    OriginalUri(uri): OriginalUri,
    Path(lane): Path<LaneId>,
    Query(query): Query<LaneOrganization>,
    Query(page): Query<PageQuery>,
) -> Result<Paged<StoredLaneEvent>, HttpError> {
    let page = Page::try_from(page)?;
    let after = page.parse_after(str::parse::<i64>)?;
    let organization = resolve_organization(&state, &user.id, query.organization).await?;
    let found = lanes::list_events(
        &state.db,
        &user.id,
        &organization,
        &lane,
        after,
        page.rows_to_read(),
    )
    .await?;
    let events = found.into_iter().map(StoredLaneEvent::from).collect();
    Ok(Paged::new(events, &page, &uri, |event| {
        event.position.to_string()
    }))
}

async fn resolve_organization(
    state: &AppState,
    user: &UserId,
    named: Option<OrganizationId>,
) -> Result<OrganizationId, HttpError> {
    Ok(accounts::resolve_organization(&state.db, user, named).await?)
}

impl From<Positioned<ReportedLaneEvent>> for StoredLaneEvent {
    fn from(positioned: Positioned<ReportedLaneEvent>) -> Self {
        Self {
            position: positioned.position,
            id: positioned.value.id,
            at: positioned.value.at,
            event: positioned.value.event,
        }
    }
}

impl From<LanesError> for HttpError {
    fn from(error: LanesError) -> Self {
        match error {
            LanesError::NotMember { .. } => Self::Forbidden(error.to_string()),
            LanesError::NotFound { .. } => Self::NotFound(error.to_string()),
            LanesError::Refused { .. } => Self::Conflict(error.to_string()),
            LanesError::NoProject { .. }
            | LanesError::ProjectNameTaken { .. }
            | LanesError::UnreadableEvent { .. } => Self::BadRequest(error.to_string()),
            LanesError::Events(EventsError::Conflict { .. }) => {
                Self::EventConflict(error.to_string())
            }
            LanesError::Events(EventsError::Refused { .. }) => {
                Self::EventRefused(error.to_string())
            }
            other => Self::internal(other),
        }
    }
}
