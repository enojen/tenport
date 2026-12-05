use axum::extract::{OriginalUri, State};
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

use super::AppState;
use super::auth::CurrentUser;
use super::error::{HttpError, NotMember, PROBLEM_JSON, Problem};
use super::extract::{Json, Path, Query};
use super::page::{Page, PageQuery, Paged};
use crate::name::Name;
use crate::projects::ProjectId;
use crate::reports::{self, ReportId, ReportRepository, ReportState, ReportText, ReportsError};
use crate::tasks::{CommitSha, TaskId};
use crate::tracker::Label;

pub fn routes() -> OpenApiRouter<AppState> {
    OpenApiRouter::new()
        .routes(routes!(file_report, list_reports))
        .routes(routes!(read_report))
        .routes(routes!(open_issue))
        .routes(routes!(dismiss_report))
}

#[derive(Deserialize, ToSchema)]
pub struct NewReport {
    #[schema(value_type = String, example = "tenbox check loses the output of a failed check")]
    title: Name,
    #[schema(value_type = String)]
    why: ReportText,
    #[schema(value_type = String)]
    what: ReportText,
    #[schema(value_type = String)]
    done: ReportText,
    #[schema(value_type = String, example = "$ tenbox check\nfailed: exit 1, no output")]
    evidence: ReportText,
    #[serde(default)]
    #[schema(value_type = Vec<String>, example = json!(["cli"]))]
    labels: Vec<Label>,
    #[schema(inline)]
    repository: ReportRepository,
    #[schema(value_type = Option<String>)]
    project: Option<ProjectId>,
    #[schema(value_type = Option<String>, example = "TEN-301")]
    task: Option<TaskId>,
    #[schema(value_type = Option<String>)]
    tenbox_commit: Option<CommitSha>,
    #[serde(default)]
    from_agent: bool,
}

#[derive(Serialize, ToSchema)]
pub struct Report {
    #[schema(example = "r-k3x9qa")]
    id: String,
    #[schema(inline)]
    state: ReportState,
    title: String,
    why: String,
    what: String,
    done: String,
    evidence: String,
    labels: Vec<String>,
    #[schema(inline)]
    repository: ReportRepository,
    project: Option<String>,
    task: Option<String>,
    tenbox_commit: Option<String>,
    from_agent: bool,
    issue_number: Option<i64>,
    issue_url: Option<String>,
    reason: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    #[schema(value_type = String, format = DateTime)]
    filed_at: OffsetDateTime,
}

#[derive(Deserialize, ToSchema)]
pub struct Dismissal {
    #[schema(value_type = String, example = "The evidence shows a network error, not a bug")]
    reason: ReportText,
}

#[derive(Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReportsQuery {
    #[param(inline)]
    state: Option<ReportState>,
}

#[utoipa::path(
    post,
    path = "/reports",
    security(("bearer" = [])),
    request_body(content = NewReport, description = "A bug or a missing piece of Tenbox or Tenyard, with the evidence that shows it. `title`, `why`, `what`, `done` and `evidence` cannot be empty. `project` is the project it was seen in: Tenport keeps it and never puts it in the issue. `from_agent` is true when an agent session files it: the issue then has the label `agent` too"),
    responses(
        (status = CREATED, description = "The report waits, in state `new`, for a person to open it as an issue or dismiss it. Nothing is sent to GitHub", body = Report),
        (status = BAD_REQUEST, description = "An empty title, why, what, done, evidence or label, a repository other than tenbox or tenyard, or a project id, task id or commit sha that is not valid", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, response = NotMember),
    ),
)]
pub async fn file_report(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Json(body): Json<NewReport>,
) -> Result<(StatusCode, Json<Report>), HttpError> {
    let new = reports::NewReport {
        title: body.title,
        why: body.why,
        what: body.what,
        done: body.done,
        evidence: body.evidence,
        labels: body.labels,
        repository: body.repository,
        project: body.project,
        task: body.task,
        tenbox_commit: body.tenbox_commit,
        from_agent: body.from_agent,
    };
    let report = reports::file(&state.db, &user.id, new).await?;
    Ok((StatusCode::CREATED, Json(report.into())))
}

#[utoipa::path(
    get,
    path = "/reports",
    security(("bearer" = [])),
    params(ReportsQuery, PageQuery),
    responses(
        (status = OK, description = "The reports the user may see, oldest first: a report without a project, or of a project of the user's organizations. `state` gives only the reports in that state. A Link header with rel=\"next\" gives the next page", body = Vec<Report>,
            headers(("Link" = String, description = "The next page, when there is one"))),
        (status = BAD_REQUEST, description = "A state other than new, issue_opened or dismissed, a limit out of 1 to 100, or an after that is not a report id", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn list_reports(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    OriginalUri(uri): OriginalUri,
    Query(query): Query<ReportsQuery>,
    Query(page): Query<PageQuery>,
) -> Result<Paged<Report>, HttpError> {
    let page = Page::try_from(page)?;
    let after = page.parse_after(ReportId::parse)?;
    let found = reports::list(
        &state.db,
        &user.id,
        query.state,
        after.as_ref(),
        page.rows_to_read(),
    )
    .await?;
    let listed = found.into_iter().map(Report::from).collect();
    Ok(Paged::new(listed, &page, &uri, |report| report.id.clone()))
}

#[utoipa::path(
    get,
    path = "/reports/{report}",
    security(("bearer" = [])),
    params(("report" = String, Path, description = "The report id, such as r-k3x9qa")),
    responses(
        (status = OK, description = "The report", body = Report),
        (status = BAD_REQUEST, description = "Not a report id", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "There is no such report that the user may see", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn read_report(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(report): Path<ReportId>,
) -> Result<Json<Report>, HttpError> {
    let found = reports::find(&state.db, &user.id, &report).await?;
    Ok(Json(found.into()))
}

#[utoipa::path(
    post,
    path = "/reports/{report}/issue",
    security(("bearer" = [])),
    params(("report" = String, Path, description = "The report id, such as r-k3x9qa")),
    responses(
        (status = OK, description = "A person opened the report as an issue in enojen/tenbox or enojen/tenyard: the sections Why, What, Done when and Evidence, then the task and the tenbox commit it was found on. Nothing of the project goes into the issue. The labels are the report's, with `bug` first when none of them is bug, feature, enhancement, docs or chore, and `agent` when an agent filed it; a label the repository lacks is made first. The report is in state `issue_opened`, with `issue_number` and `issue_url`", body = Report),
        (status = BAD_REQUEST, description = "Not a report id", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not an admin of an organization: only a person opens a report as an issue", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "There is no such report that the user may see", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The report is not new: it has an issue or is dismissed already. Or the GitHub App is not installed on the repository", body = Problem, content_type = PROBLEM_JSON),
        (status = BAD_GATEWAY, description = "GitHub did not answer, or answered with an error, also when the GitHub App may not make a missing label", body = Problem, content_type = PROBLEM_JSON),
        (status = SERVICE_UNAVAILABLE, description = "The request did not end in time (code timeout), the database does not answer (code database-down), or GitHub limits the requests of Tenport (code github-rate-limited, with Retry-After: the seconds GitHub asks to wait)", body = Problem, content_type = PROBLEM_JSON, headers(("Retry-After" = u64, description = "With code github-rate-limited: seconds to wait before asking again"))),
    ),
)]
pub async fn open_issue(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(report): Path<ReportId>,
) -> Result<Json<Report>, HttpError> {
    let opened = reports::open_issue(&state.db, &state.trackers, &user.id, &report).await?;
    Ok(Json(opened.into()))
}

#[utoipa::path(
    post,
    path = "/reports/{report}/dismiss",
    security(("bearer" = [])),
    params(("report" = String, Path, description = "The report id, such as r-k3x9qa")),
    request_body(content = Dismissal, description = "Why the report does not become an issue, for example because the evidence does not prove it. `reason` cannot be empty"),
    responses(
        (status = OK, description = "A person dismissed the report: it is in state `dismissed`, with the reason", body = Report),
        (status = BAD_REQUEST, description = "Not a report id, or an empty reason", body = Problem, content_type = PROBLEM_JSON),
        (status = FORBIDDEN, description = "The user is not an admin of an organization: only a person dismisses a report", body = Problem, content_type = PROBLEM_JSON),
        (status = NOT_FOUND, description = "There is no such report that the user may see", body = Problem, content_type = PROBLEM_JSON),
        (status = CONFLICT, description = "The report is not new: it has an issue or is dismissed already", body = Problem, content_type = PROBLEM_JSON),
    ),
)]
pub async fn dismiss_report(
    State(state): State<AppState>,
    CurrentUser(user): CurrentUser,
    Path(report): Path<ReportId>,
    Json(body): Json<Dismissal>,
) -> Result<Json<Report>, HttpError> {
    let dismissed = reports::dismiss(&state.db, &user.id, &report, body.reason).await?;
    Ok(Json(dismissed.into()))
}

impl From<reports::Report> for Report {
    fn from(report: reports::Report) -> Self {
        let filed = report.filed;
        Self {
            id: filed.id.into(),
            state: report.state,
            title: filed.title.into(),
            why: filed.why.into(),
            what: filed.what.into(),
            done: filed.done.into(),
            evidence: filed.evidence.into(),
            labels: filed.labels.into_iter().map(String::from).collect(),
            repository: filed.repository,
            project: filed.project.map(String::from),
            task: filed.task.map(String::from),
            tenbox_commit: filed.tenbox_commit.map(String::from),
            from_agent: filed.from_agent,
            issue_number: report.issue_number,
            issue_url: report.issue_url,
            reason: report.reason.map(String::from),
            filed_at: report.filed_at,
        }
    }
}

impl From<ReportsError> for HttpError {
    fn from(error: ReportsError) -> Self {
        match error {
            ReportsError::Projects(error) => error.into(),
            ReportsError::Tracker(error) => error.into(),
            ReportsError::NotAdmin => Self::Forbidden(error.to_string()),
            ReportsError::NotFound { .. } => Self::NotFound(error.to_string()),
            ReportsError::NotNew { .. } => Self::Conflict(error.to_string()),
            ReportsError::IssueNumber { .. } => Self::BadGateway(error.to_string()),
            other => Self::internal(other),
        }
    }
}
