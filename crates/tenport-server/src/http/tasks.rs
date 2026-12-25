use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::{Caller, CurrentUser};
use super::error::{HttpError, NotMember, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use super::page::{Page, PageQuery, Paged};
use super::sse::{self, FollowedTask};
use crate::accounts::{self, OrganizationId};
use crate::events::{Actor, EventId, EventsError, Positioned};
use crate::github::GithubError;
use crate::lanes::{self, LanesEvent, ReportedLaneEvent, WaitedFor};
use crate::name::Name;
use crate::projects::{self, ProjectId};
use crate::runs::RunName;
use crate::steps::{self, StepTask};
use crate::tasks::{
    self, CommitSha, GateGap, GateSender, LastCheck, NextStep, OpenCard, Reported, RunsOn,
    StartedTask, TaskCreated, TaskId, TaskState, TasksError, TasksEvent, TryFailure, WorktreeHead,
};
use crate::tracker::{
    CreatedTrackerTask, Label, NewTrackerTask, TrackerComment, TrackerError, TrackerTask,
    TrackerUrl,
};

const MIXED_EVENTS: &str = "send task events and lane events in separate requests";
const LANE_EVENTS_OF_RUN: &str = "a run token sends only the events of its task";

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(read_task, delete_task))
        .routes(routes!(create_task))
        .routes(routes!(record_events))
        .routes(routes!(list_task_events))
        .routes(routes!(fold_task))
        .routes(routes!(pass_gate))
        .routes(routes!(start_next_step))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskProject {
    #[param(value_type = String)]
    project: ProjectId,
}

#[derive(Serialize, ToSchema)]
pub struct Task {
    #[schema(example = "86c1abcde")]
    id: String,
    title: String,
    description: Option<String>,
    url: String,
    runs_on: RunsOn,
    #[doc = "The base of the task in Tenport, from its last task.started that gave one; null when the task never started"]
    #[schema(example = "main")]
    base: Option<String>,
    #[doc = "True when the task has a task.started and no task.closed after it"]
    in_progress: bool,
    comments: Vec<Comment>,
}

#[derive(Serialize, ToSchema)]
pub struct Comment {
    author: String,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    date: OffsetDateTime,
    body: String,
}

impl Task {
    fn of(task: TrackerTask, started: Option<StartedTask>) -> Self {
        Self {
            id: task.id,
            title: task.title,
            description: task.description,
            url: task.url,
            runs_on: started
                .as_ref()
                .map_or_else(RunsOn::default, |started| started.runs_on),
            base: started
                .as_ref()
                .and_then(|started| started.base.as_ref())
                .map(ToString::to_string),
            in_progress: started.is_some_and(|started| started.in_progress),
            comments: task.comments.into_iter().map(Comment::from).collect(),
        }
    }
}

impl From<TrackerComment> for Comment {
    fn from(comment: TrackerComment) -> Self {
        Self {
            author: comment.author,
            date: comment.date,
            body: comment.body,
        }
    }
}

#[utoipa::path(
    get,
    path = "/tasks/{task}",
    description = "A run token reads only the task of its run, as the user who started the run",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id in the tracker of the project: the native id of a ClickUp task, or the number of a GitHub issue"), TaskProject),
    responses(
        (status = OK, description = "The task as the tracker has it, comments oldest first. ClickUp gives its 25 newest top-level comments, GitHub all of them", body = Task),
        (status = BAD_REQUEST, description = "Not a task id or a project id, or not a number for a github tracker", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project's organization, or a run token reads another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The tracker has no such task", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The project has no tracker, its ClickUp tracker has no tracker_api_key, or the GitHub App is not installed on its repository", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "The tracker did not answer, or answered with an error", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After: the seconds GitHub asks to wait)", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn read_task(
    State(state): State<AppState>,
    caller: Caller,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskProject>,
) -> Result<Json<Task>, HttpError> {
    if let Caller::Run(run) = &caller {
        run.require_task(&query.project, &task)?;
    }
    let found = state
        .trackers
        .read_task(&state.db, caller.user_id(), &query.project, &task)
        .await?;
    let started = tasks::find_task(&state.db, &query.project, &task).await?;
    Ok(Json(Task::of(found, started)))
}

#[derive(Deserialize, ToSchema)]
pub struct NewTask {
    #[schema(value_type = String, example = "Read a task through Tenport")]
    title: Name,
    #[schema(
        example = "**Why**\n\nTenbox needs it.\n\n**What**\n\nGET /tasks/{task}.\n\n**Done when**\n\nTenbox reads a task."
    )]
    description: String,
    #[serde(default)]
    #[schema(value_type = Vec<String>, example = json!(["tenport"]))]
    labels: Vec<Label>,
    #[serde(default)]
    from_agent: bool,
}

#[derive(Serialize, ToSchema)]
pub struct CreatedTask {
    #[schema(example = "86c1abcde")]
    id: String,
    url: String,
}

impl From<CreatedTrackerTask> for CreatedTask {
    fn from(task: CreatedTrackerTask) -> Self {
        Self {
            id: task.id,
            url: task.url,
        }
    }
}

#[utoipa::path(
    post,
    path = "/tasks",
    security(("bearer" = [])),
    params(TaskProject),
    request_body(content = NewTask, description = "A new task. `description` is written as it is. `from_agent` is true when the task is written from inside an agent session: the task then has the label `agent` too, so that a person triages it. A second call with the same title writes a second task"),
    responses(
        (status = CREATED, description = "The task is written in the tracker of the project: a ClickUp task in the list, or under the parent, of the tracker (labels are its tags), or a GitHub issue. A label the repository lacks is made first", body = CreatedTask),
        (status = BAD_REQUEST, description = "Not a project id, an empty or too long title, or a label that is empty or longer than 50 characters", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
        (status = CONFLICT, description = "The project has no tracker, its ClickUp tracker has no tracker_api_key, neither list nor parent, or a list or parent that ClickUp lacks, or the GitHub App is not installed on its repository", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "The tracker did not answer, or answered with an error, also when the GitHub App may not make a missing label", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After: the seconds GitHub asks to wait)", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn create_task(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Query(query): Query<TaskProject>,
    Json(body): Json<NewTask>,
) -> Result<(StatusCode, Json<CreatedTask>), HttpError> {
    let title = body.title.clone();
    let task = NewTrackerTask::new(body.title, body.description, body.labels, body.from_agent);
    let created = state
        .trackers
        .create_task(&state.db, &user.id, &query.project, &task)
        .await?;
    if let Some(written) = task_created(&query.project, title, &created) {
        tasks::record_created(&state.db, &user.id, written).await?;
    }
    Ok((StatusCode::CREATED, Json(created.into())))
}

fn task_created(
    project: &ProjectId,
    title: Name,
    created: &CreatedTrackerTask,
) -> Option<TaskCreated> {
    Some(TaskCreated {
        project: project.clone(),
        task: TaskId::parse(&created.id).ok()?,
        title,
        url: TrackerUrl::parse(&created.url).ok()?,
    })
}

#[derive(Serialize, ToSchema)]
pub struct DeletedTask {
    project: String,
    #[schema(example = "TEN-301")]
    task: String,
}

#[utoipa::path(
    delete,
    path = "/tasks/{task}",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id, such as TEN-301"), TaskProject),
    responses(
        (status = OK, description = "The task is deleted. A second delete is safe", body = DeletedTask),
        (status = BAD_REQUEST, description = "Not a task id or a project id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
        (status = CONFLICT, description = "A Job of the task still runs (code machine-busy); nothing is deleted", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn delete_task(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskProject>,
) -> Result<Json<DeletedTask>, HttpError> {
    tasks::delete_task(&state.db, &state.runs, &user.id, &query.project, &task).await?;
    Ok(Json(DeletedTask {
        project: query.project.to_string(),
        task: task.to_string(),
    }))
}

#[derive(Deserialize, ToSchema)]
pub struct ReportedEvent {
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    id: EventId,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    at: OffsetDateTime,
    #[serde(flatten)]
    event: ReportedBody,
}

#[derive(Deserialize, ToSchema)]
#[serde(untagged)]
pub enum ReportedBody {
    Task(TasksEvent),
    Lane(LanesEvent),
    #[serde(skip_serializing)]
    LaneWithoutOrganization(LaneEventWithoutOrganization),
}

const LANE_EVENT_PREFIX: &str = "lane.";
const ORGANIZATION_FIELD: &str = "organization";

#[derive(Deserialize)]
#[serde(try_from = "Map<String, Value>")]
pub struct LaneEventWithoutOrganization(Map<String, Value>);

impl TryFrom<Map<String, Value>> for LaneEventWithoutOrganization {
    type Error = String;

    fn try_from(fields: Map<String, Value>) -> Result<Self, String> {
        let is_lane_event = fields
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.starts_with(LANE_EVENT_PREFIX));
        if !is_lane_event || fields.contains_key(ORGANIZATION_FIELD) {
            return Err("not a lane event without organization".to_owned());
        }
        Ok(Self(fields))
    }
}

impl LaneEventWithoutOrganization {
    fn place(mut self, organization: &OrganizationId) -> Result<LanesEvent, HttpError> {
        self.0.insert(
            ORGANIZATION_FIELD.to_owned(),
            Value::String(organization.to_string()),
        );
        serde_json::from_value(Value::Object(self.0))
            .map_err(|error| HttpError::BadRequest(error.to_string()))
    }
}

struct ReportedLaneDraft {
    id: EventId,
    at: OffsetDateTime,
    event: LaneDraft,
}

enum LaneDraft {
    Placed(LanesEvent),
    Unplaced(LaneEventWithoutOrganization),
}

impl ReportedLaneDraft {
    fn is_unplaced(&self) -> bool {
        matches!(self.event, LaneDraft::Unplaced(_))
    }

    fn place(self, only: Option<&OrganizationId>) -> Result<ReportedLaneEvent, HttpError> {
        let event = match (self.event, only) {
            (LaneDraft::Unplaced(event), Some(organization)) => event.place(organization)?,
            (LaneDraft::Unplaced(_), None) => return Err(HttpError::internal(MissingOrganization)),
            (LaneDraft::Placed(event), _) => event,
        };
        Ok(ReportedLaneEvent {
            id: self.id,
            at: self.at,
            event,
        })
    }
}

#[derive(Debug, thiserror::Error)]
#[error("a lane event without organization was placed before the organization was resolved")]
struct MissingOrganization;

#[derive(Serialize, ToSchema)]
pub struct StoredEvent {
    #[schema(example = 3)]
    pub(super) position: i64,
    #[schema(value_type = String, example = "019a8f2e-7c4b-7d21-9a3e-5b8c1d2e3f40")]
    id: EventId,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    at: OffsetDateTime,
    #[serde(flatten)]
    event: TasksEvent,
}

#[derive(Serialize, ToSchema)]
pub struct Recorded {
    stored: usize,
    skipped: usize,
}

#[utoipa::path(
    post,
    path = "/events",
    description = "A lane event may leave out `organization`: Tenport gives it the only organization of the user, and the stored event keeps the field. A user in none or in more than one organization gets 400 with their organizations",
    security(("bearer" = [])),
    request_body = Vec<ReportedEvent>,
    responses(
        (status = OK, description = "The new events are stored; an id Tenport has is skipped. One request has task events or lane events, never both", body = Recorded),
        (status = BAD_REQUEST, description = "The body is not a list of valid events, or it has task events and lane events together, or a task event has fields that the fold of the task state cannot read (it names the event and the missing or wrong field; see the fields each event type needs in its schema). Nothing is stored", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project or of the organization of the lane, or a run token sends an event of another task or project, or a lane event", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "An id came before with other content (code event-conflict), or an event does not fit the state (code event-refused), or a task.started of a task in progress (code task-in-progress, with the branch of the task), or a Try event breaks a Try rule: a try.scenario_finished whose scenario has no try.call_made, try.command_run, try.db_queried or try.logs_read since the last gate.passed (code scenario-without-records), a try.finished with a scenario that has no try.scenario_finished at its sha (code unreported-scenarios), or a second try.finished for one sha with no try.written between them (code try-finished; a try.written after the last try.finished of a sha opens a new Try run at that sha). The rules read the events before it in the same request too; nothing is stored", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn record_events(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<Vec<ReportedEvent>>,
) -> Result<Json<Recorded>, HttpError> {
    let (task_events, lane_events) = split_events(body);
    if !lane_events.is_empty() {
        return record_lane_events(&state, &caller, task_events, lane_events).await;
    }
    let own_run = own_run_of(&caller);
    let ended = steps::tasks_that_ended_a_step(&task_events, own_run.as_ref());
    let recorded = match caller {
        Caller::User(user) => tasks::record_events(&state.db, &user.id, task_events).await?,
        Caller::Run(caller) => tasks::record_events_of_run(&state.db, &caller, task_events).await?,
    };
    if recorded.stored > 0 {
        state.trackers.wake_status_sender();
        state.pull_requests.wake_commit_status_writer();
        state.steps.start_after(&state.db, &ended).await;
    }
    Ok(Json(Recorded {
        stored: recorded.stored,
        skipped: recorded.skipped,
    }))
}

fn own_run_of(caller: &Caller) -> Option<RunName> {
    match caller {
        Caller::User(_) => None,
        Caller::Run(caller) => Some(caller.run.clone()),
    }
}

async fn record_lane_events(
    state: &AppState,
    caller: &Caller,
    task_events: Vec<Reported>,
    lane_drafts: Vec<ReportedLaneDraft>,
) -> Result<Json<Recorded>, HttpError> {
    if !task_events.is_empty() {
        return Err(HttpError::BadRequest(MIXED_EVENTS.to_owned()));
    }
    let Caller::User(user) = caller else {
        return Err(HttpError::Forbidden(LANE_EVENTS_OF_RUN.to_owned()));
    };
    let only = match lane_drafts.iter().any(ReportedLaneDraft::is_unplaced) {
        true => Some(accounts::resolve_organization(&state.db, &user.id, None).await?),
        false => None,
    };
    let lane_events = lane_drafts
        .into_iter()
        .map(|draft| draft.place(only.as_ref()))
        .collect::<Result<Vec<_>, _>>()?;
    let recorded = lanes::record_events(&state.db, &user.id, lane_events).await?;
    Ok(Json(Recorded {
        stored: recorded.stored,
        skipped: recorded.skipped,
    }))
}

fn split_events(body: Vec<ReportedEvent>) -> (Vec<Reported>, Vec<ReportedLaneDraft>) {
    let mut task_events = Vec::new();
    let mut lane_events = Vec::new();
    for reported in body {
        match reported.event {
            ReportedBody::Task(event) => task_events.push(Reported {
                id: reported.id,
                at: reported.at,
                event,
            }),
            ReportedBody::Lane(event) => lane_events.push(ReportedLaneDraft {
                id: reported.id,
                at: reported.at,
                event: LaneDraft::Placed(event),
            }),
            ReportedBody::LaneWithoutOrganization(event) => lane_events.push(ReportedLaneDraft {
                id: reported.id,
                at: reported.at,
                event: LaneDraft::Unplaced(event),
            }),
        }
    }
    (task_events, lane_events)
}

#[utoipa::path(
    get,
    path = "/tasks/{task}/events",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id, such as TEN-301"), TaskProject, PageQuery, Follow),
    responses(
        (status = OK, description = "The events of the task in the order Tenport stored them: by position, 1, 2, 3 within the task. `after` takes a position and gives only the events stored after it. A Link header with rel=\"next\" gives the next page. With follow=true the answer is text/event-stream and stays open: each event of the task, the stored ones after `after` and then each new one, is an SSE event with the position as its id and the event as its data; a comment comes every 15 seconds while no event does", body = Vec<StoredEvent>,
            headers(("Link" = String, description = "The next page, when there is one; not with follow=true"))),
        (status = BAD_REQUEST, description = "Not a task id or a project id, a limit out of 1 to 100, or an after that is not a position", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project, or a run token reads the events of another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = TOO_MANY_REQUESTS, description = "The user sent too many requests (code too-many-requests), or with follow=true follows as many event lists as there may be (code too-many-event-streams)", body = Problem, content_type = PROBLEM_JSON,
            headers(("Retry-After" = u32, description = "Seconds to wait before asking again"))),
    ),
)]
pub async fn list_task_events(
    State(state): State<AppState>,
    caller: Caller,
    OriginalUri(uri): OriginalUri,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskProject>,
    Query(page): Query<PageQuery>,
    Query(follow): Query<Follow>,
) -> Result<Response, HttpError> {
    if let Caller::Run(run) = &caller {
        run.require_task(&query.project, &task)?;
    }
    let page = Page::try_from(page)?;
    let after = page.parse_after(str::parse::<i64>)?;
    let user = caller.user_id();
    let found = tasks::list_events(
        &state.db,
        user,
        &query.project,
        &task,
        after,
        page.rows_to_read(),
    )
    .await?;
    let events: Vec<StoredEvent> = found.into_iter().map(StoredEvent::from).collect();
    if !follow.follow {
        let paged = Paged::new(events, &page, &uri, |event| event.position.to_string());
        return Ok(paged.into_response());
    }
    let permit = state.limiter.open_event_stream(user)?;
    let followed = FollowedTask {
        db: state.db.clone(),
        user: user.clone(),
        project: query.project,
        task,
    };
    Ok(sse::task_events(followed, permit, after, events).into_response())
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Follow {
    #[serde(default)]
    follow: bool,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskWorktree {
    #[param(value_type = String)]
    project: ProjectId,
    #[param(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    head: Option<CommitSha>,
    clean: Option<bool>,
    full_checks: bool,
}

impl TaskWorktree {
    fn given(&self) -> Result<Option<WorktreeHead>, HttpError> {
        match (&self.head, self.clean) {
            (Some(head), Some(clean)) => Ok(Some(WorktreeHead {
                head: head.clone(),
                clean,
            })),
            (None, None) => Ok(None),
            _ => Err(HttpError::BadRequest(
                "head and clean come together, or neither".to_owned(),
            )),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct FoldedTask {
    step: NextStep,
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    sha: Option<CommitSha>,
    gaps: Vec<GateGap>,
    unproved: Vec<String>,
    card: Option<OpenCard>,
    failed_full_check: Option<LastCheck>,
    try_failure: Option<TryFailure>,
    waits_for: Option<WaitedFor>,
    state: TaskState,
}

impl FoldedTask {
    fn of(state: TaskState, worktree: Option<&WorktreeHead>, full_checks: bool) -> Self {
        let step = state.next_step(full_checks);
        Self {
            step,
            sha: state.step_sha(step).cloned(),
            gaps: state.gaps_at(worktree),
            unproved: state.unproved_behaviours(),
            card: state.open_card(),
            failed_full_check: state.failed_full_check(worktree).cloned(),
            try_failure: state.try_failure(worktree),
            waits_for: None,
            state,
        }
    }

    fn waiting_for(self, waits_for: Option<WaitedFor>) -> Self {
        Self { waits_for, ..self }
    }
}

#[utoipa::path(
    get,
    path = "/tasks/{task}/state",
    description = "Tenport folds the events of the task, in the order it stored them, and answers what they say now. The caller gives the HEAD of the task worktree, whether the worktree is clean, and whether the manifest has full checks. Without `head` and `clean`, as from a computer that has no worktree of the task, Tenport takes the `head` and `clean` of the last event that has both, and the fold shows them as `worktree`. With no head at all, the gaps miss `fast-check` and `review`, never `clean-worktree`, and `failed_full_check` and `try_failure` are null. An event without the fields of its type is left out of the fold",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id, such as TEN-301"), TaskWorktree),
    responses(
        (status = OK, description = "`step` is the next step of the task: `worker`, `check`, `try`, `pr-worker` or `none`. With no full checks in the manifest, the step after the gate is `try` or `pr-worker` by the same Try rules as after a green full check, never `check`. `sha` is the sha of the last gate.passed for `check`, `try` and `pr-worker`, else null. `gaps` are what the gate still misses at `head`, in the order of the work. `unproved` are the behaviours of the intent without a proof.recorded. `card` is the open card: the last card.opened without a card.answered. `failed_full_check` is the red full check at the last gate, and `try_failure` the errors of a red Try run or the reason of a runtime.failed at the last gate; both only when the worktree is clean at the gate sha, else null. `waits_for` is the first open task that the task waits for in the order of its lane, with the name of its project, or null when it waits for none. `state` is the fold of the events", body = FoldedTask),
        (status = BAD_REQUEST, description = "Not a task id, a project id or a commit sha, clean or full_checks is not true or false, or only one of head and clean is given", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project, or a run token reads the state of another task or project", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn fold_task(
    State(state): State<AppState>,
    caller: Caller,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskWorktree>,
) -> Result<Json<FoldedTask>, HttpError> {
    if let Caller::Run(run) = &caller {
        run.require_task(&query.project, &task)?;
    }
    let given = query.given()?;
    let folded = tasks::fold_task(&state.db, caller.user_id(), &query.project, &task).await?;
    let worktree = tasks::worktree_of(&folded, given);
    let waits_for = lanes::find_open_task_waited_for(&state.db, &query.project, &task).await?;
    Ok(Json(
        FoldedTask::of(folded, worktree.as_ref(), query.full_checks).waiting_for(waits_for),
    ))
}

#[derive(Deserialize, ToSchema)]
pub struct NewGate {
    #[schema(value_type = String, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    head: CommitSha,
    clean: bool,
    full_checks: bool,
}

#[derive(Serialize, ToSchema)]
pub struct PassedGate {
    warnings: Vec<GateGap>,
    #[serde(flatten)]
    task: FoldedTask,
}

#[utoipa::path(
    post,
    path = "/tasks/{task}/gate",
    description = "The gate of the task at `head`, the HEAD of the task worktree, which the caller has pushed. Tenport folds the events of the task, as GET /tasks/{task}/state does, and checks the gaps of the gate. `intent` and `note` are warnings only",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id, such as TEN-301"), TaskProject),
    request_body(content = NewGate, description = "`head` is the HEAD of the task worktree, `clean` whether it has no uncommitted change, `full_checks` whether the manifest has full checks"),
    responses(
        (status = OK, description = "No gap but warnings: Tenport writes gate.passed with the sha `head` and answers the warnings and the fields of GET /tasks/{task}/state, with the new gate.passed in the fold", body = PassedGate),
        (status = BAD_REQUEST, description = "Not a task id, a project id or a commit sha", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project, or a run token passes the gate of another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "A gap that is not a warning is open (code gate-refused): `missing` lists the gaps, `unproved` the behaviours of the intent without a proof.recorded; nothing is written", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn pass_gate(
    State(state): State<AppState>,
    caller: Caller,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskProject>,
    Json(body): Json<NewGate>,
) -> Result<Json<PassedGate>, HttpError> {
    let actor = match &caller {
        Caller::User(user) => Actor::User(user.id.clone()),
        Caller::Run(run) => {
            run.require_task(&query.project, &task)?;
            Actor::Run(run.run.clone())
        }
    };
    let sender = GateSender {
        user: caller.user_id(),
        actor,
    };
    let worktree = WorktreeHead {
        head: body.head,
        clean: body.clean,
    };
    let passed = tasks::pass_gate(&state.db, sender, &query.project, &task, &worktree).await?;
    let ended = StepTask {
        project: query.project.clone(),
        task: task.clone(),
        own_run: own_run_of(&caller),
    };
    state.steps.start_after(&state.db, &[ended]).await;
    let waits_for = lanes::find_open_task_waited_for(&state.db, &query.project, &task).await?;
    Ok(Json(PassedGate {
        warnings: passed.warnings,
        task: FoldedTask::of(passed.state, Some(&worktree), body.full_checks)
            .waiting_for(waits_for),
    }))
}

impl From<Positioned<Reported>> for StoredEvent {
    fn from(positioned: Positioned<Reported>) -> Self {
        Self {
            position: positioned.position,
            id: positioned.value.id,
            at: positioned.value.at,
            event: positioned.value.event,
        }
    }
}

impl From<TasksError> for HttpError {
    fn from(error: TasksError) -> Self {
        match error {
            TasksError::Projects(error) => error.into(),
            TasksError::Runs(error) => error.into(),
            TasksError::EventNotAllowed { .. }
            | TasksError::TrackerEventNotAllowed { .. }
            | TasksError::PullRequestEventNotAllowed { .. }
            | TasksError::GateEventNotAllowed { .. }
            | TasksError::ServerEventNotAllowed { .. }
            | TasksError::CommitStatusEventNotAllowed { .. }
            | TasksError::StepEventNotAllowed { .. }
            | TasksError::UnreadableEvent { .. }
            | TasksError::OutputTooLong { .. } => Self::BadRequest(error.to_string()),
            TasksError::GateRefused {
                ref missing,
                ref unproved,
                ..
            } => Self::GateRefused {
                detail: error.to_string(),
                missing: missing.clone(),
                unproved: unproved.clone(),
            },
            TasksError::ScenarioWithoutRecords { scenario, .. } => Self::ScenarioWithoutRecords {
                detail: error.to_string(),
                scenario,
            },
            TasksError::UnreportedScenarios { ref scenarios, .. } => Self::UnreportedScenarios {
                detail: error.to_string(),
                scenarios: scenarios.clone(),
            },
            TasksError::TryFinished { .. } => Self::TryFinished(error.to_string()),
            TasksError::TaskInProgress { ref branch, .. } => Self::TaskInProgress {
                detail: error.to_string(),
                branch: branch.as_ref().map(ToString::to_string),
            },
            TasksError::Events(EventsError::Conflict { .. }) => {
                Self::EventConflict(error.to_string())
            }
            TasksError::Events(EventsError::Refused { .. }) => {
                Self::EventRefused(error.to_string())
            }
            other => Self::internal(other),
        }
    }
}

impl From<TrackerError> for HttpError {
    fn from(error: TrackerError) -> Self {
        match error {
            TrackerError::Projects(error) => error.into(),
            TrackerError::NotIssueNumber { .. } => Self::BadRequest(error.to_string()),
            TrackerError::NoTask { .. } => Self::NotFound(error.to_string()),
            TrackerError::NoTracker { .. }
            | TrackerError::NoKey { .. }
            | TrackerError::NoListOrParent { .. }
            | TrackerError::NoList { .. }
            | TrackerError::NoParent { .. }
            | TrackerError::Github(GithubError::NotInstalled { .. }) => {
                Self::Conflict(error.to_string())
            }
            TrackerError::Github(GithubError::RateLimited { retry_after, .. }) => {
                Self::GithubRateLimited { retry_after }
            }
            TrackerError::Request { .. }
            | TrackerError::Answer { .. }
            | TrackerError::Date { .. }
            | TrackerError::Github(_) => Self::BadGateway(error.to_string()),
            other => Self::internal(other),
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct StartedStep {
    step: Option<NextStep>,
    #[schema(example = "check-run-ten-301-1213-101500")]
    run: Option<String>,
}

#[utoipa::path(
    post,
    path = "/tasks/{task}/next",
    description = "Tenport folds the events of the task, as GET /tasks/{task}/state does, and starts the run of its next step again: a check run (step `check`), a project runtime and then a try agent (step `try`), or a worker agent (steps `worker` and `pr-worker`). It uses it for a chain of runs that stopped. The run is started with the user of the last task.started of the task",
    security(("bearer" = [])),
    params(("task" = String, Path, description = "The task id, such as TEN-301"), TaskProject),
    responses(
        (status = OK, description = "`step` and `run` are the step Tenport started and the name of its run, the project runtime for `try`. Both are null when Tenport starts nothing: the task does not run on the cluster, or its next step is `none`", body = StartedStep),
        (status = BAD_REQUEST, description = "Not a task id or a project id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project, or a run token names another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "A Job of the task still runs (code machine-busy), nothing is started; or Tenport cannot start the run: no user wrote the task.started, the task has no base or no gate.passed (code conflict)", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn start_next_step(
    State(state): State<AppState>,
    caller: Caller,
    Path(task): Path<TaskId>,
    Query(query): Query<TaskProject>,
) -> Result<Json<StartedStep>, HttpError> {
    if let Caller::Run(run) = &caller {
        run.require_task(&query.project, &task)?;
    }
    projects::require_member(&state.db, caller.user_id(), &query.project).await?;
    let at = StepTask {
        project: query.project,
        task,
        own_run: own_run_of(&caller),
    };
    let started = tokio::spawn({
        let (steps, db) = (state.steps.clone(), state.db.clone());
        async move { steps.restart(&db, &at).await }
    })
    .await
    .map_err(HttpError::internal)??;
    Ok(Json(StartedStep {
        step: started.as_ref().map(|started| started.step),
        run: started.map(|started| started.run.name.to_string()),
    }))
}
