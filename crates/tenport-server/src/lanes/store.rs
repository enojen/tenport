use sqlx::{SqliteConnection, SqliteExecutor};
use time::OffsetDateTime;

use super::model::{
    DecisionSource, LaneClosed, LaneId, LaneOpened, LanePhaseFinished, LanePhasePlanned,
    LanePhaseSkipped, LanePhaseStarted, LaneTaskAdded, LaneTaskAfterAdded, LaneTaskAfterRemoved,
    LaneText, PhaseNumber, PhaseState,
};
use crate::accounts::OrganizationId;
use crate::events::Stamp;
use crate::name::Name;
use crate::projects::{ProjectId, Repo};
use crate::tasks::TaskId;
use crate::tracker::TrackerUrl;

pub struct LaneRow {
    pub goal: LaneText,
    pub opened_at: OffsetDateTime,
    pub closed_at: Option<OffsetDateTime>,
    pub close_reason: Option<LaneText>,
}

pub struct LaneSummaryRow {
    pub lane: LaneId,
    pub goal: LaneText,
    pub opened_at: OffsetDateTime,
    pub last_event_at: OffsetDateTime,
    pub closed_at: Option<OffsetDateTime>,
    pub close_reason: Option<LaneText>,
}

pub struct PhaseSummaryRow {
    pub lane: LaneId,
    pub phase: PhaseNumber,
    pub name: Name,
    pub state: PhaseState,
}

pub struct PhaseRow {
    pub phase: PhaseNumber,
    pub name: Name,
    pub done_when: LaneText,
    pub state: PhaseState,
    pub evidence: Option<LaneText>,
    pub skip_reason: Option<LaneText>,
}

pub struct LaneTaskRow {
    pub phase: PhaseNumber,
    pub project: ProjectId,
    pub task: TaskId,
    pub project_name: Name,
    pub title: Option<Name>,
    pub url: Option<TrackerUrl>,
    pub started: bool,
    pub closed: bool,
    pub asking: bool,
    pub pr_open: bool,
    pub pr_merged: bool,
    pub waiting: bool,
}

pub struct TaskAfterRow {
    pub project: ProjectId,
    pub task: TaskId,
    pub on_project: ProjectId,
    pub on_task: TaskId,
}

pub struct WaitedForRow {
    pub project: ProjectId,
    pub task: TaskId,
}

pub async fn insert_lane(
    conn: &mut SqliteConnection,
    opened: &LaneOpened,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into lanes (organization_id, id, goal, opened_at, opened_by) values (?, ?, ?, ?, ?)
         on conflict (organization_id, id) do nothing",
        opened.organization,
        opened.lane,
        opened.goal,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Option<LaneRow>, sqlx::Error> {
    sqlx::query_as!(
        LaneRow,
        r#"select goal as "goal: _", opened_at as "opened_at: OffsetDateTime",
                  closed_at as "closed_at: OffsetDateTime", close_reason as "close_reason: _"
           from lanes where organization_id = ? and id = ?"#,
        organization,
        lane,
    )
    .fetch_optional(executor)
    .await
}

pub async fn update_lane_closed(
    conn: &mut SqliteConnection,
    closed: &LaneClosed,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "update lanes set closed_at = ?, close_reason = ?
         where organization_id = ? and id = ? and closed_at is null",
        stamp.at,
        closed.reason,
        closed.organization,
        closed.lane,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_first_phase_not_finished_or_skipped(
    executor: impl SqliteExecutor<'_>,
    closed: &LaneClosed,
) -> Result<Option<PhaseNumber>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select min(phase) as "phase: PhaseNumber" from lane_phases
           where organization_id = ? and lane_id = ? and state in ('planned', 'started')"#,
        closed.organization,
        closed.lane,
    )
    .fetch_one(executor)
    .await
}

pub async fn insert_phase(
    conn: &mut SqliteConnection,
    planned: &LanePhasePlanned,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into lane_phases (organization_id, lane_id, phase, name, done_when, state, planned_at)
         select ?, ?, ?, ?, ?, 'planned', ?
         where ? = (select coalesce(max(phase), 0) + 1 from lane_phases
                    where organization_id = ? and lane_id = ?)",
        planned.organization,
        planned.lane,
        planned.phase,
        planned.name,
        planned.done_when,
        stamp.at,
        planned.phase,
        planned.organization,
        planned.lane,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_phase_state(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
    phase: PhaseNumber,
) -> Result<Option<PhaseState>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select state as "state: PhaseState" from lane_phases
           where organization_id = ? and lane_id = ? and phase = ?"#,
        organization,
        lane,
        phase,
    )
    .fetch_optional(executor)
    .await
}

pub async fn update_phase_started(
    conn: &mut SqliteConnection,
    started: &LanePhaseStarted,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "update lane_phases set state = 'started', started_at = ?
         where organization_id = ? and lane_id = ? and phase = ? and state = 'planned'",
        stamp.at,
        started.organization,
        started.lane,
        started.phase,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn count_unclosed_tasks_of_phase(
    executor: impl SqliteExecutor<'_>,
    finished: &LanePhaseFinished,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        "select count(*) from lane_tasks
         left join tasks on tasks.project_id = lane_tasks.project_id
                        and tasks.id = lane_tasks.task_id
         where lane_tasks.organization_id = ? and lane_tasks.lane_id = ? and lane_tasks.phase = ?
           and tasks.closed_at is null",
        finished.organization,
        finished.lane,
        finished.phase,
    )
    .fetch_one(executor)
    .await
}

pub async fn update_phase_finished(
    conn: &mut SqliteConnection,
    finished: &LanePhaseFinished,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "update lane_phases set state = 'finished', finished_at = ?, evidence = ?
         where organization_id = ? and lane_id = ? and phase = ? and state = 'started'",
        stamp.at,
        finished.evidence,
        finished.organization,
        finished.lane,
        finished.phase,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn update_phase_skipped(
    conn: &mut SqliteConnection,
    skipped: &LanePhaseSkipped,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "update lane_phases set state = 'skipped', skipped_at = ?, skip_reason = ?
         where organization_id = ? and lane_id = ? and phase = ? and state in ('planned', 'started')",
        stamp.at,
        skipped.reason,
        skipped.organization,
        skipped.lane,
        skipped.phase,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_organization_of_project(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
) -> Result<Option<OrganizationId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select organization_id as "organization_id: OrganizationId" from projects where id = ?"#,
        project,
    )
    .fetch_optional(executor)
    .await
}

pub async fn insert_lane_task(
    conn: &mut SqliteConnection,
    added: &LaneTaskAdded,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into lane_tasks (project_id, task_id, organization_id, lane_id, phase, added_at, added_by)
         values (?, ?, ?, ?, ?, ?, ?)
         on conflict (project_id, task_id) do nothing",
        added.project,
        added.task,
        added.organization,
        added.lane,
        added.phase,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn list_phases_of_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Vec<PhaseRow>, sqlx::Error> {
    sqlx::query_as!(
        PhaseRow,
        r#"select phase as "phase: PhaseNumber", name as "name: _", done_when as "done_when: _",
                  state as "state: PhaseState", evidence as "evidence: _",
                  skip_reason as "skip_reason: _"
           from lane_phases where organization_id = ? and lane_id = ?
           order by phase"#,
        organization,
        lane,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_tasks_of_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Vec<LaneTaskRow>, sqlx::Error> {
    sqlx::query_as!(
        LaneTaskRow,
        r#"select lane_tasks.phase as "phase: PhaseNumber",
                  lane_tasks.project_id as "project: ProjectId",
                  projects.name as "project_name: Name",
                  lane_tasks.task_id as "task: TaskId",
                  tasks.title as "title: Name",
                  tasks.url as "url: TrackerUrl",
                  tasks.started_at is not null as "started!: bool",
                  tasks.closed_at is not null as "closed!: bool",
                  exists (select 1 from events as opened
                          where opened.subject = 'task:' || lane_tasks.project_id || '/' || lane_tasks.task_id
                            and opened.type = 'card.opened'
                            and not exists (select 1 from events as answered
                                            where answered.subject = opened.subject
                                              and answered.type = 'card.answered'
                                              and json_extract(answered.body, '$.card') = opened.id)
                         ) as "asking!: bool",
                  exists (select 1 from pull_requests
                          where pull_requests.project_id = lane_tasks.project_id
                            and pull_requests.task_id = lane_tasks.task_id
                            and pull_requests.state = 'open') as "pr_open!: bool",
                  exists (select 1 from pull_requests
                          where pull_requests.project_id = lane_tasks.project_id
                            and pull_requests.task_id = lane_tasks.task_id
                            and pull_requests.state = 'merged') as "pr_merged!: bool",
                  exists (select 1 from lane_task_after
                          left join tasks as waited_for
                                 on waited_for.project_id = lane_task_after.on_project_id
                                and waited_for.id = lane_task_after.on_task_id
                          where lane_task_after.project_id = lane_tasks.project_id
                            and lane_task_after.task_id = lane_tasks.task_id
                            and waited_for.closed_at is null) as "waiting!: bool"
           from lane_tasks
           join projects on projects.id = lane_tasks.project_id
           left join tasks on tasks.project_id = lane_tasks.project_id
                          and tasks.id = lane_tasks.task_id
           where lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
           order by lane_tasks.phase, lane_tasks.added_at, lane_tasks.task_id"#,
        organization,
        lane,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_lanes_of_organization(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
) -> Result<Vec<LaneSummaryRow>, sqlx::Error> {
    sqlx::query_as!(
        LaneSummaryRow,
        r#"select lanes.id as "lane: LaneId", lanes.goal as "goal: LaneText",
                  lanes.opened_at as "opened_at: OffsetDateTime",
                  lanes.closed_at as "closed_at: OffsetDateTime",
                  lanes.close_reason as "close_reason: LaneText",
                  coalesce((select max(events.at) from events
                            where events.subject = 'lane:' || lanes.organization_id || '/' || lanes.id),
                           lanes.opened_at) as "last_event_at!: OffsetDateTime"
           from lanes where lanes.organization_id = ?
           order by lanes.opened_at desc, lanes.id"#,
        organization,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_phases_of_organization(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
) -> Result<Vec<PhaseSummaryRow>, sqlx::Error> {
    sqlx::query_as!(
        PhaseSummaryRow,
        r#"select lane_id as "lane: LaneId", phase as "phase: PhaseNumber",
                  name as "name: Name", state as "state: PhaseState"
           from lane_phases where organization_id = ?
           order by lane_id, phase"#,
        organization,
    )
    .fetch_all(executor)
    .await
}

pub async fn exists_lane_task(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
    project: &ProjectId,
    task: &TaskId,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select exists (select 1 from lane_tasks
                          where organization_id = ? and lane_id = ?
                            and project_id = ? and task_id = ?) as "found!: bool""#,
        organization,
        lane,
        project,
        task,
    )
    .fetch_one(executor)
    .await
}

pub async fn exists_waiting_path(
    executor: impl SqliteExecutor<'_>,
    from: &WaitedForRow,
    to: &WaitedForRow,
) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"with recursive reached (project_id, task_id) as (
               select ?, ?
               union
               select lane_task_after.on_project_id, lane_task_after.on_task_id
               from lane_task_after
               join reached on reached.project_id = lane_task_after.project_id
                           and reached.task_id = lane_task_after.task_id
           )
           select exists (select 1 from reached where project_id = ? and task_id = ?) as "found!: bool""#,
        from.project,
        from.task,
        to.project,
        to.task,
    )
    .fetch_one(executor)
    .await
}

pub async fn insert_task_after(
    conn: &mut SqliteConnection,
    added: &LaneTaskAfterAdded,
    stamp: &Stamp<'_>,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "insert into lane_task_after (project_id, task_id, on_project_id, on_task_id, added_at, added_by)
         values (?, ?, ?, ?, ?, ?)
         on conflict do nothing",
        added.project,
        added.task,
        added.on_project,
        added.on_task,
        stamp.at,
        stamp.actor,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn delete_task_after(
    conn: &mut SqliteConnection,
    removed: &LaneTaskAfterRemoved,
) -> Result<bool, sqlx::Error> {
    let done = sqlx::query!(
        "delete from lane_task_after
         where project_id = ? and task_id = ? and on_project_id = ? and on_task_id = ?",
        removed.project,
        removed.task,
        removed.on_project,
        removed.on_task,
    )
    .execute(conn)
    .await?;
    Ok(done.rows_affected() == 1)
}

pub async fn find_open_task_waited_for(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<WaitedForRow>, sqlx::Error> {
    sqlx::query_as!(
        WaitedForRow,
        r#"select lane_task_after.on_project_id as "project: ProjectId",
                  lane_task_after.on_task_id as "task: TaskId"
           from lane_task_after
           left join tasks as waited_for
                  on waited_for.project_id = lane_task_after.on_project_id
                 and waited_for.id = lane_task_after.on_task_id
           where lane_task_after.project_id = ? and lane_task_after.task_id = ?
             and waited_for.closed_at is null
           order by lane_task_after.added_at, lane_task_after.on_task_id
           limit 1"#,
        project,
        task,
    )
    .fetch_optional(executor)
    .await
}

pub async fn list_task_after_of_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Vec<TaskAfterRow>, sqlx::Error> {
    sqlx::query_as!(
        TaskAfterRow,
        r#"select lane_task_after.project_id as "project: ProjectId",
                  lane_task_after.task_id as "task: TaskId",
                  lane_task_after.on_project_id as "on_project: ProjectId",
                  lane_task_after.on_task_id as "on_task: TaskId"
           from lane_task_after
           join lane_tasks on lane_tasks.project_id = lane_task_after.project_id
                          and lane_tasks.task_id = lane_task_after.task_id
           where lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
           order by lane_task_after.added_at, lane_task_after.on_task_id"#,
        organization,
        lane,
    )
    .fetch_all(executor)
    .await
}

pub struct DecisionRow {
    pub at: OffsetDateTime,
    pub text: String,
    pub phase: Option<PhaseNumber>,
    pub project: Option<ProjectId>,
    pub task: Option<TaskId>,
    pub source: DecisionSource,
}

pub async fn list_decisions_of_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Vec<DecisionRow>, sqlx::Error> {
    let subject = super::model::lane_subject(organization, lane);
    sqlx::query_as!(
        DecisionRow,
        r#"select at as "at!: OffsetDateTime", text as "text!: String",
                  phase as "phase?: PhaseNumber", project as "project?: ProjectId",
                  task as "task?: TaskId", source as "source!: DecisionSource"
           from (
               select events.at, events.id, events.type as source,
                      json_extract(events.body, '$.text') as text,
                      json_extract(events.body, '$.phase') as phase,
                      cast(null as text) as project, cast(null as text) as task
               from events
               where events.subject = ? and events.type = 'lane.decision_made'
               union all
               select events.at, events.id, events.type,
                      json_extract(events.body, '$.text'),
                      null, lane_tasks.project_id, lane_tasks.task_id
               from events
               join lane_tasks on lane_tasks.project_id = json_extract(events.body, '$.project')
                              and lane_tasks.task_id = json_extract(events.body, '$.task')
               where events.type = 'decision.made'
                 and lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
               union all
               select answered.at, answered.id, answered.type,
                      'Question: ' || json_extract(opened.body, '$.question')
                          || char(10) || 'Answer: ' || json_extract(answered.body, '$.answer'),
                      null, lane_tasks.project_id, lane_tasks.task_id
               from events as answered
               join events as opened on opened.id = json_extract(answered.body, '$.card')
                                    and opened.type = 'card.opened'
               join lane_tasks on lane_tasks.project_id = json_extract(answered.body, '$.project')
                              and lane_tasks.task_id = json_extract(answered.body, '$.task')
               where answered.type = 'card.answered'
                 and lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
           )
           where text is not null
           order by julianday(at), id"#,
        subject,
        organization,
        lane,
        organization,
        lane,
    )
    .fetch_all(executor)
    .await
}

pub async fn list_projects_named(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    name: &Name,
) -> Result<Vec<ProjectId>, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select id as "id: ProjectId" from projects
           where organization_id = ? and name = ?
           order by id"#,
        organization,
        name,
    )
    .fetch_all(executor)
    .await
}

pub async fn find_task_url(
    executor: impl SqliteExecutor<'_>,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<TrackerUrl>, sqlx::Error> {
    let url = sqlx::query_scalar!(
        r#"select url as "url: TrackerUrl" from tasks where project_id = ? and id = ?"#,
        project,
        task,
    )
    .fetch_optional(executor)
    .await?;
    Ok(url.flatten())
}

pub async fn find_last_handoff(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Option<String>, sqlx::Error> {
    let subject = super::model::lane_subject(organization, lane);
    sqlx::query_scalar!(
        r#"select body as "body!: String" from events
           where subject = ? and type = 'lane.handoff_written'
           order by position desc limit 1"#,
        subject,
    )
    .fetch_optional(executor)
    .await
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneProjectRow {
    pub id: ProjectId,
    pub name: Name,
    pub repo: Repo,
}

pub async fn list_projects_of_lane(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Vec<LaneProjectRow>, sqlx::Error> {
    sqlx::query_as!(
        LaneProjectRow,
        r#"select distinct projects.id as "id: ProjectId", projects.name as "name: Name",
                  projects.repo as "repo: Repo"
           from lane_tasks
           join projects on projects.id = lane_tasks.project_id
           where lane_tasks.organization_id = ? and lane_tasks.lane_id = ?
           order by projects.name, projects.id"#,
        organization,
        lane,
    )
    .fetch_all(executor)
    .await
}

pub async fn next_phase_number(
    executor: impl SqliteExecutor<'_>,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<PhaseNumber, sqlx::Error> {
    sqlx::query_scalar!(
        r#"select coalesce(max(phase), 0) + 1 as "phase!: PhaseNumber" from lane_phases
           where organization_id = ? and lane_id = ?"#,
        organization,
        lane,
    )
    .fetch_one(executor)
    .await
}
