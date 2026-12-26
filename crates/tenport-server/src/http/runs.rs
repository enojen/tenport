use std::collections::BTreeMap;

use axum::body::{Body, Bytes};
use axum::extract::{OriginalUri, State};
use axum::http::{StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures::{AsyncBufReadExt, Stream, stream};
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::{Caller, CurrentUser};
use super::error::{HttpError, NotMember, PROBLEM_JSON, Problem, RunNotFound};
use super::extract::{Json, Path, Query};
use super::limits::StreamPermit;
use super::page::{Page, PageQuery, Paged};
use crate::accounts::Email;
use crate::agents::AgentId;
use crate::cluster::{ClusterError, LogReader};
use crate::name::Name;
use crate::projects::{self, ProjectId};
use crate::runs::{self, Branch, ClassName, Command, RunKind, RunName, RunPhase, RunsError};
use crate::steps::{StepTask, StepsError};
use crate::tasks::{CommitSha, TaskId};

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(start_run, list_runs))
        .routes(routes!(find_run, stop_run))
        .routes(routes!(read_log))
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewRun {
    #[serde(default)]
    kind: RunKind,
    #[schema(value_type = String)]
    project: ProjectId,
    #[schema(value_type = String, example = "TEN-301")]
    task: TaskId,
    #[schema(example = json!(["tenbox", "build", "TEN-301"]))]
    command: Option<Vec<String>>,
    #[schema(value_type = Option<String>, example = "main")]
    base: Option<Branch>,
    #[schema(value_type = Option<String>, example = "build")]
    class: Option<ClassName>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default)]
    setup: String,
    /// The git identity of a worker agent run (needed). A check run takes it too (optional), for the git identity of its `tenbox next`.
    author: Option<Author>,
    #[schema(value_type = Option<String>, example = "a-k3x9qa")]
    agent: Option<AgentId>,
    #[schema(value_type = Option<String>, example = "4b825dc642cb6eb9a060e54bf8d69288fbee4904")]
    sha: Option<CommitSha>,
    #[serde(default)]
    build_image: bool,
    /// Only a try agent: the name of the project runtime run of the same task that it calls.
    #[schema(value_type = Option<String>, example = "project-runtime-ten-301-1213-101500")]
    runtime: Option<RunName>,
    /// Only a try agent: the text of its first prompt.
    #[schema(
        example = "Try the running project of task TEN-301. Run `tenbox try show TEN-301` first."
    )]
    prompt: Option<String>,
}

#[derive(Deserialize, ToSchema)]
pub struct Author {
    #[schema(value_type = String)]
    name: Name,
    #[schema(value_type = String, example = "1+enojen@users.noreply.github.com")]
    email: Email,
}

impl From<Author> for runs::Author {
    fn from(author: Author) -> Self {
        Self {
            name: author.name,
            email: author.email,
        }
    }
}

#[derive(Serialize, ToSchema)]
pub struct Run {
    #[schema(example = "task-ten-301-1117-101500")]
    name: String,
    project: String,
    #[schema(example = "TEN-301")]
    task: String,
}

#[utoipa::path(
    post,
    path = "/runs",
    security(("bearer" = [])),
    request_body(content = NewRun, description = "One tenbox command to run in a box (kind worker-agent, the default), the full tier of the checks of one commit (kind check-run), or the running project of one commit with its Pod and Service (kind project-runtime; the run token of a run of the same task may start it)"),
    responses(
        (status = CREATED, description = "The Job of the run is created", body = Run),
        (status = BAD_REQUEST, description = "The body is not a valid run: an unknown command, class or service, a field the kind does not take or needs, or a tenbox.yaml at the sha of a check run that is missing, not valid or has no full tier; or the user has no agent (code no-agent); for a project runtime also a compose.yaml outside the supported subset or with no project, or a Tenport without TENPORT_REGISTRY or TENPORT_TRY_SIDECAR_IMAGE", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not a member of the project, or a run token names another task or project", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "The run names an agent the user does not have", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "A Job of the task still runs (code machine-busy), or Tenport started the run of this step of a cluster task itself (code step-already-started)", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn start_run(
    State(state): State<AppState>,
    caller: Caller,
    Json(body): Json<NewRun>,
) -> Result<(StatusCode, Json<Run>), HttpError> {
    let kind = body.kind;
    let new = new_run(body)?;
    let at = StepTask {
        project: new.project().clone(),
        task: new.task().clone(),
        own_run: None,
    };
    projects::require_member(&state.db, caller.user_id(), &at.project).await?;
    state
        .steps
        .require_step_not_started(&state.db, kind, &at)
        .await?;
    let start = async move {
        match caller {
            Caller::User(user) => state.runs.start(&state.db, &user.id, new).await,
            Caller::Run(caller) => state.runs.start_next(&state.db, &caller, new).await,
        }
    };
    let run = tokio::spawn(start).await.map_err(HttpError::internal)??;
    Ok((StatusCode::CREATED, Json(run.into())))
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct TaskRuns {
    #[param(value_type = String)]
    project: ProjectId,
    #[param(value_type = String, example = "TEN-301")]
    task: TaskId,
}

#[derive(Serialize, ToSchema)]
pub struct RunState {
    #[schema(example = "task-ten-301-1117-101500")]
    name: String,
    project: String,
    #[schema(example = "TEN-301")]
    task: String,
    kind: RunKind,
    #[schema(example = "build")]
    command: Option<String>,
    #[schema(example = "build")]
    class: String,
    #[schema(example = "a-k3x9qa")]
    agent: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    created: OffsetDateTime,
    phase: RunPhase,
    #[schema(example = "OOMKilled")]
    reason: Option<String>,
    #[schema(example = 0)]
    exit_code: Option<i32>,
    #[schema(example = 0)]
    oom_kill: Option<u64>,
    #[schema(value_type = Option<Object>, example = json!({ "ok": true, "task": "TEN-301" }))]
    output: Option<serde_json::Value>,
    /// Only a project runtime whose pod is ready: the URL of its proxy port, with the full cluster name.
    #[schema(example = "http://project-runtime-ten-301-1213-101500.tenbox.svc.cluster.local:7700")]
    address: Option<String>,
    /// Only a project runtime whose pod is ready: the URL of the own paths of its try sidecar.
    #[schema(example = "http://project-runtime-ten-301-1213-101500.tenbox.svc.cluster.local:7701")]
    sidecar: Option<String>,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct LogQuery {
    #[serde(default)]
    follow: bool,
}

#[utoipa::path(
    get,
    path = "/runs",
    security(("bearer" = [])),
    params(TaskRuns, PageQuery),
    responses(
        (status = OK, description = "The runs of the task, the oldest first; a Link header with rel=\"next\" gives the next page", body = Vec<RunState>,
            headers(("Link" = String, description = "The next page, when there is one"))),
        (status = BAD_REQUEST, description = "No project or task, an id that is not valid, or a limit out of 1 to 100", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
    ),
)]
pub async fn list_runs(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<TaskRuns>,
    Query(page): Query<PageQuery>,
) -> Result<Paged<RunState>, HttpError> {
    let page = Page::try_from(page)?;
    let after = page.parse_after(RunName::parse)?;
    let limit = page.rows_to_read();
    let found = state
        .runs
        .list_of_task(
            &state.db,
            &user.id,
            &query.project,
            &query.task,
            after.as_ref(),
            limit,
        )
        .await?;
    let runs = found.into_iter().map(RunState::from).collect();
    Ok(Paged::new(runs, &page, &uri, |run| run.name.clone()))
}

#[utoipa::path(
    get,
    path = "/runs/{name}",
    security(("bearer" = [])),
    params(("name" = String, Path, description = "The name of the run, the name of its Job")),
    responses(
        (status = OK, description = "The run, with the phase of its Job", body = RunState),
        (status = FORBIDDEN, response = NotMember),
        (status = NOT_FOUND, response = RunNotFound),
    ),
)]
pub async fn find_run(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<RunName>,
) -> Result<Json<RunState>, HttpError> {
    let run = match caller {
        Caller::User(user) => state.runs.find(&state.db, &user.id, &name).await?,
        Caller::Run(caller) => state.runs.find_as_run(&state.db, &caller, &name).await?,
    };
    Ok(Json(run.into()))
}

#[utoipa::path(
    get,
    path = "/runs/{name}/log",
    security(("bearer" = [])),
    params(
        ("name" = String, Path, description = "The name of the run, the name of its Job"),
        LogQuery,
    ),
    responses(
        (status = OK, description = "The log of the box container; with follow=true it stays open until the container ends", body = String, content_type = "text/plain"),
        (status = FORBIDDEN, response = NotMember),
        (status = NOT_FOUND, response = RunNotFound),
        (status = CONFLICT, description = "The box container has not started (code box-not-started; ask again after Retry-After seconds), or the Job is gone (code job-gone)", body = Problem, content_type = PROBLEM_JSON,
            headers(("Retry-After" = u32, description = "Seconds to wait before asking again; only with box-not-started"))),
    ),
)]
pub async fn read_log(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(name): Path<RunName>,
    Query(query): Query<LogQuery>,
) -> Result<Response, HttpError> {
    let permit = state.limiter.open_log_stream(&user.id)?;
    let reader = state
        .runs
        .open_log(&state.db, &user.id, &name, query.follow)
        .await?;
    let headers = [(header::CONTENT_TYPE, TEXT_PLAIN)];
    Ok((headers, Body::from_stream(log_chunks(reader, permit))).into_response())
}

#[utoipa::path(
    delete,
    path = "/runs/{name}",
    security(("bearer" = [])),
    params(("name" = String, Path, description = "The name of the run, the name of its Job")),
    responses(
        (status = NO_CONTENT, description = "The run is stopped: its Job and pod are deleted, or were gone"),
        (status = FORBIDDEN, response = NotMember),
        (status = NOT_FOUND, response = RunNotFound),
    ),
)]
pub async fn stop_run(
    State(state): State<AppState>,
    caller: Caller,
    Path(name): Path<RunName>,
) -> Result<StatusCode, HttpError> {
    match caller {
        Caller::User(user) => state.runs.stop(&state.db, &user.id, &name).await?,
        Caller::Run(caller) => state.runs.stop_as_run(&state.db, &caller, &name).await?,
    }
    Ok(StatusCode::NO_CONTENT)
}

const TEXT_PLAIN: &str = "text/plain; charset=utf-8";

fn log_chunks(
    reader: LogReader,
    permit: StreamPermit,
) -> impl Stream<Item = std::io::Result<Bytes>> {
    stream::try_unfold((reader, permit), |(mut reader, permit)| async move {
        let chunk = Bytes::copy_from_slice(reader.fill_buf().await?);
        reader.as_mut().consume(chunk.len());
        Ok((!chunk.is_empty()).then_some((chunk, (reader, permit))))
    })
}

impl From<StepsError> for HttpError {
    fn from(error: StepsError) -> Self {
        match error {
            StepsError::AlreadyStarted { .. } => Self::StepAlreadyStarted(error.to_string()),
            StepsError::Runs(error) => error.into(),
            StepsError::Projects(error) => error.into(),
            StepsError::Tasks(error) => error.into(),
            StepsError::WorkerAgentsEnded { .. }
            | StepsError::NoStarter { .. }
            | StepsError::NoBase
            | StepsError::NoGate { .. } => Self::Conflict(error.to_string()),
            other => Self::internal(other),
        }
    }
}

impl From<RunsError> for HttpError {
    fn from(error: RunsError) -> Self {
        match error {
            RunsError::Projects(error) => error.into(),
            RunsError::Agents(error) => error.into(),
            RunsError::NotFound { .. } => Self::NotFound(error.to_string()),
            RunsError::NotStarted { .. } => Self::BoxNotStarted(error.to_string()),
            RunsError::JobGone { .. } => Self::JobGone(error.to_string()),
            RunsError::Busy { .. } => Self::MachineBusy(error.to_string()),
            RunsError::Cluster(ClusterError::PodExists(_)) => Self::Conflict(error.to_string()),
            RunsError::NotOwnTask { .. }
            | RunsError::NotProjectRuntime { .. }
            | RunsError::RuntimeOfOtherTask { .. } => Self::Forbidden(error.to_string()),
            RunsError::NotConfigured { .. }
            | RunsError::RuntimeNotReady { .. }
            | RunsError::Manifest(_)
            | RunsError::Compose(_)
            | RunsError::Template(
                runs::TemplateError::NoClass { .. }
                | runs::TemplateError::BackingServiceNameTaken { .. }
                | runs::TemplateError::TryDatabaseServiceUnknown { .. }
                | runs::TemplateError::TryDatabasePathUnusable { .. },
            ) => Self::BadRequest(error.to_string()),
            other => Self::internal(other),
        }
    }
}

impl From<runs::RunState> for RunState {
    fn from(state: runs::RunState) -> Self {
        let run = state.run;
        Self {
            name: run.name.to_string(),
            project: run.project.to_string(),
            task: run.task.to_string(),
            kind: run.kind,
            command: run.command.map(|command| command.as_str().to_owned()),
            class: run.class.as_str().to_owned(),
            agent: run.agent.map(|agent| agent.to_string()),
            created: run.created,
            phase: state.phase,
            reason: state.reason,
            exit_code: state.exit_code,
            oom_kill: state.oom_kill,
            output: state.output,
            address: state.address,
            sidecar: state.sidecar,
        }
    }
}

fn new_run(body: NewRun) -> Result<runs::NewRun, HttpError> {
    match body.kind {
        RunKind::WorkerAgent => worker_agent_run(body).map(runs::NewRun::WorkerAgent),
        RunKind::CheckRun => check_run(body).map(runs::NewRun::CheckRun),
        RunKind::ProjectRuntime => project_runtime(body).map(runs::NewRun::ProjectRuntime),
        RunKind::TryAgent => try_agent(body).map(runs::NewRun::TryAgent),
    }
}

fn worker_agent_run(body: NewRun) -> Result<runs::NewWorkerAgent, HttpError> {
    let command = required(body.command, "command")?;
    let command = Command::parse(command, &body.task)
        .map_err(|error| HttpError::BadRequest(format!("command: {error}")))?;
    let author = required(body.author, "author")?;
    Ok(runs::NewWorkerAgent {
        project: body.project,
        task: body.task,
        command,
        base: required(body.base, "base")?,
        class: required(body.class, "class")?,
        env: body.env,
        setup: body.setup,
        author: author.into(),
        agent: body.agent,
    })
}

fn check_run(body: NewRun) -> Result<runs::NewCheckRun, HttpError> {
    let not_taken = given_fields(&body, &["author", "build_image"]);
    if !not_taken.is_empty() {
        return Err(HttpError::BadRequest(format!(
            "a check run does not take {}: Tenport reads them from tenbox.yaml or does not use them",
            not_taken.join(", ")
        )));
    }
    Ok(runs::NewCheckRun {
        project: body.project,
        task: body.task,
        class: body.class.unwrap_or_else(ClassName::of_check_run),
        sha: required(body.sha, "sha")?,
        build_image: body.build_image,
        author: body.author.map(runs::Author::from),
    })
}

fn project_runtime(body: NewRun) -> Result<runs::NewProjectRuntime, HttpError> {
    let not_taken = given_fields(&body, &[]);
    if !not_taken.is_empty() {
        return Err(HttpError::BadRequest(format!(
            "a project runtime does not take {}: Tenport reads them from tenbox.yaml and compose.yaml or does not use them",
            not_taken.join(", ")
        )));
    }
    Ok(runs::NewProjectRuntime {
        project: body.project,
        task: body.task,
        class: body.class.unwrap_or_else(ClassName::of_project_runtime),
        sha: required(body.sha, "sha")?,
    })
}

fn try_agent(body: NewRun) -> Result<runs::NewTryAgent, HttpError> {
    let not_taken = given_fields(&body, &["agent", "runtime", "prompt"]);
    if !not_taken.is_empty() {
        return Err(HttpError::BadRequest(format!(
            "a try agent does not take {}: it reads the project through its project runtime",
            not_taken.join(", ")
        )));
    }
    Ok(runs::NewTryAgent {
        project: body.project,
        task: body.task,
        class: body.class.unwrap_or_else(ClassName::of_try_agent),
        sha: required(body.sha, "sha")?,
        runtime: required(body.runtime, "runtime")?,
        prompt: required(body.prompt, "prompt")?,
        agent: body.agent,
    })
}

fn given_fields(body: &NewRun, except: &[&str]) -> Vec<&'static str> {
    let given = [
        ("command", body.command.is_some()),
        ("base", body.base.is_some()),
        ("env", !body.env.is_empty()),
        ("setup", !body.setup.is_empty()),
        ("agent", body.agent.is_some()),
        ("author", body.author.is_some()),
        ("build_image", body.build_image),
        ("runtime", body.runtime.is_some()),
        ("prompt", body.prompt.is_some()),
    ];
    given
        .into_iter()
        .filter_map(|(field, is_given)| is_given.then_some(field))
        .filter(|field| !except.contains(field))
        .collect()
}

fn required<T>(value: Option<T>, field: &str) -> Result<T, HttpError> {
    value.ok_or_else(|| HttpError::BadRequest(format!("missing field `{field}`")))
}

impl From<runs::Run> for Run {
    fn from(run: runs::Run) -> Self {
        Self {
            name: run.name.to_string(),
            project: run.project.to_string(),
            task: run.task.to_string(),
        }
    }
}
