mod model;
mod store;

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use serde_json::{Map, Value};
use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::accounts::{self, AccountsError, OrganizationId, UserId};
use crate::db::Db;
use crate::events::{
    self, Actor, Appended, ApplyError, Entry, Event, EventId, EventsError, Positioned, Stamp,
};
use crate::name::Name;
use crate::projects::{self, ProjectId};
use crate::tasks::TaskId;
use crate::tracker::TrackerUrl;

pub use model::{
    DecisionLevel, DecisionSource, Lane, LaneClosed, LaneDecision, LaneDecisionMade,
    LaneHandoffWritten, LaneId, LaneIdError, LaneNoteAdded, LaneOpened, LanePhaseFinished,
    LanePhasePlanned, LanePhaseSkipped, LanePhaseStarted, LaneProject, LaneState, LaneStates,
    LaneSummary, LaneTask, LaneTaskAdded, LaneTaskAfter, LaneTaskAfterAdded, LaneTaskAfterRemoved,
    LaneTaskProgress, LaneTaskState, LaneText, LanesEvent, Phase, PhaseNumber, PhaseState,
    PhaseSummary, WaitedFor,
};

#[derive(Debug, thiserror::Error)]
pub enum LanesError {
    #[error("only a member of the organization {organization} uses its lanes")]
    NotMember { organization: OrganizationId },
    #[error("the organization {organization} has no lane {lane}")]
    NotFound {
        organization: OrganizationId,
        lane: LaneId,
    },
    #[error("{reason}")]
    Refused { reason: String },
    #[error("{kind} cannot be read: {reason}")]
    UnreadableEvent { kind: &'static str, reason: String },
    #[error("the organization {organization} has no project named {name}")]
    NoProject {
        organization: OrganizationId,
        name: Name,
    },
    #[error("the organization {organization} has more than one project named {name}")]
    ProjectNameTaken {
        organization: OrganizationId,
        name: Name,
    },
    #[error(transparent)]
    Accounts(#[from] AccountsError),
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read the lanes: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, Clone)]
pub struct ReportedLaneEvent {
    pub id: EventId,
    pub at: OffsetDateTime,
    pub event: LanesEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    pub stored: usize,
    pub skipped: usize,
}

pub async fn record_events(
    db: &Db,
    user: &UserId,
    reported: Vec<ReportedLaneEvent>,
) -> Result<Recorded, LanesError> {
    require_member_of_all(db, user, &reported).await?;
    require_readable_events(&reported)?;
    let entries: Vec<Entry> = reported
        .into_iter()
        .map(|reported| Entry {
            id: reported.id,
            at: reported.at,
            actor: Actor::User(user.clone()),
            event: Event::Lanes(reported.event),
        })
        .collect();
    let appended = events::append_entries(db, &entries).await?;
    let stored = appended.iter().filter(|a| **a == Appended::New).count();
    Ok(Recorded {
        stored,
        skipped: appended.len() - stored,
    })
}

fn require_readable_events(reported: &[ReportedLaneEvent]) -> Result<(), LanesError> {
    reported
        .iter()
        .try_for_each(|reported| match &reported.event {
            LanesEvent::DecisionMade(made)
                if !made.fields.get("text").is_some_and(Value::is_string) =>
            {
                Err(LanesError::UnreadableEvent {
                    kind: reported.event.kind(),
                    reason: "needs `text`".to_owned(),
                })
            }
            _ => Ok(()),
        })
}

#[derive(Debug, Clone)]
pub struct LaneTaskPlace {
    pub organization: OrganizationId,
    pub lane: LaneId,
    pub phase: PhaseNumber,
    pub project_name: Name,
}

pub async fn find_task_project(
    db: &Db,
    user: &UserId,
    place: &LaneTaskPlace,
) -> Result<ProjectId, LanesError> {
    let LaneTaskPlace {
        organization,
        lane,
        phase,
        project_name,
    } = place;
    require_open_lane(db, user, organization, lane).await?;
    match store::find_phase_state(db, organization, lane, *phase).await? {
        None => Err(refused_by_lane("the lane has no such phase")),
        Some(PhaseState::Finished) => Err(refused_by_lane("the phase is finished")),
        Some(_) => project_named(db, organization, project_name).await,
    }
}

pub async fn find_open_task_waited_for(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<WaitedFor>, LanesError> {
    Ok(store::find_open_task_waited_for(db, project, task).await?)
}

pub async fn find_task_url(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<TrackerUrl>, LanesError> {
    Ok(store::find_task_url(db, project, task).await?)
}

pub async fn add_task(
    db: &Db,
    user: &UserId,
    added: LaneTaskAdded,
) -> Result<LaneTaskAdded, LanesError> {
    let event = Event::Lanes(LanesEvent::TaskAdded(added.clone()));
    events::append(db, Actor::User(user.clone()), event).await?;
    Ok(added)
}

#[derive(Debug, Clone)]
pub struct NamedTaskOrder {
    pub organization: OrganizationId,
    pub lane: LaneId,
    pub project_name: Name,
    pub task: TaskId,
    pub on_project_name: Name,
    pub on_task: TaskId,
    pub removed: bool,
}

pub async fn order_tasks(
    db: &Db,
    user: &UserId,
    order: NamedTaskOrder,
) -> Result<LaneTaskAfterAdded, LanesError> {
    require_open_lane(db, user, &order.organization, &order.lane).await?;
    let after = LaneTaskAfterAdded {
        project: project_named(db, &order.organization, &order.project_name).await?,
        on_project: project_named(db, &order.organization, &order.on_project_name).await?,
        organization: order.organization,
        lane: order.lane,
        task: order.task,
        on_task: order.on_task,
    };
    let event = if order.removed {
        LanesEvent::TaskAfterRemoved(removed_order(after.clone()))
    } else {
        LanesEvent::TaskAfterAdded(after.clone())
    };
    events::append(db, Actor::User(user.clone()), Event::Lanes(event)).await?;
    Ok(after)
}

fn removed_order(after: LaneTaskAfterAdded) -> LaneTaskAfterRemoved {
    LaneTaskAfterRemoved {
        organization: after.organization,
        lane: after.lane,
        project: after.project,
        task: after.task,
        on_project: after.on_project,
        on_task: after.on_task,
    }
}

async fn require_open_lane(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<(), LanesError> {
    require_member(db, user, organization).await?;
    let found = store::find_lane(db, organization, lane)
        .await?
        .ok_or_else(|| not_found(organization, lane))?;
    match found.closed_at {
        Some(_) => Err(refused_by_lane("the lane is closed")),
        None => Ok(()),
    }
}

async fn project_named(
    db: &Db,
    organization: &OrganizationId,
    name: &Name,
) -> Result<ProjectId, LanesError> {
    let mut found = projects::list_named(db, organization, name).await?;
    match found.len() {
        1 => Ok(found.remove(0)),
        0 => Err(LanesError::NoProject {
            organization: organization.clone(),
            name: name.clone(),
        }),
        _ => Err(LanesError::ProjectNameTaken {
            organization: organization.clone(),
            name: name.clone(),
        }),
    }
}

fn refused_by_lane(reason: &str) -> LanesError {
    LanesError::Refused {
        reason: reason.to_owned(),
    }
}

const NOT_THE_NEXT_PHASE: &str = "the phase is not the next number of the lane";
const NO_SUCH_LANE: &str = "the organization has no such lane";
const PLAN_ATTEMPTS: u32 = 5;

#[derive(Debug, Clone)]
pub struct NewPhase {
    pub organization: OrganizationId,
    pub lane: LaneId,
    pub name: Name,
    pub done_when: LaneText,
}

pub async fn plan_phase(
    db: &Db,
    user: &UserId,
    new: NewPhase,
) -> Result<LanePhasePlanned, LanesError> {
    require_member(db, user, &new.organization).await?;
    let mut attempt = 1;
    loop {
        let planned = LanePhasePlanned {
            organization: new.organization.clone(),
            lane: new.lane.clone(),
            phase: store::next_phase_number(db, &new.organization, &new.lane).await?,
            name: new.name.clone(),
            done_when: new.done_when.clone(),
        };
        let event = Event::Lanes(LanesEvent::PhasePlanned(planned.clone()));
        match events::append(db, Actor::User(user.clone()), event).await {
            Ok(_) => return Ok(planned),
            Err(error) if is_refused_for(&error, NO_SUCH_LANE) => {
                return Err(not_found(&new.organization, &new.lane));
            }
            Err(error) if is_refused_for(&error, NOT_THE_NEXT_PHASE) && attempt < PLAN_ATTEMPTS => {
                attempt += 1
            }
            Err(error) => return Err(error.into()),
        }
    }
}

fn is_refused_for(error: &EventsError, expected: &str) -> bool {
    matches!(error, EventsError::Refused { reason, .. } if reason == expected)
}

pub async fn find(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<Lane, LanesError> {
    require_member(db, user, organization).await?;
    let found = store::find_lane(db, organization, lane)
        .await?
        .ok_or_else(|| not_found(organization, lane))?;
    let phases = store::list_phases_of_lane(db, organization, lane).await?;
    let tasks = store::list_tasks_of_lane(db, organization, lane).await?;
    let orders = store::list_task_after_of_lane(db, organization, lane).await?;
    let decisions = store::list_decisions_of_lane(db, organization, lane).await?;
    let handoff = store::find_last_handoff(db, organization, lane).await?;
    let projects = store::list_projects_of_lane(db, organization, lane).await?;
    Ok(Lane {
        organization: organization.clone(),
        id: lane.clone(),
        goal: found.goal,
        opened_at: found.opened_at,
        closed_at: found.closed_at,
        close_reason: found.close_reason,
        phases: phases
            .into_iter()
            .map(|phase| phase_with_tasks(phase, &tasks, &orders))
            .collect(),
        decisions: decisions.into_iter().map(lane_decision).collect(),
        handoff: handoff.as_deref().and_then(handoff_fields),
        projects,
    })
}

fn handoff_fields(body: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str(body).ok()? {
        LanesEvent::HandoffWritten(written) => Some(written.fields),
        _ => None,
    }
}

fn lane_decision(row: store::DecisionRow) -> LaneDecision {
    let (project, task) = match (row.project, row.task) {
        (Some(project), Some(task)) => (Some(project), Some(task)),
        _ => (None, None),
    };
    LaneDecision {
        at: row.at,
        text: row.text,
        level: decision_level(task.is_some(), row.phase.is_some()),
        phase: row.phase,
        project,
        task,
        source: row.source,
    }
}

fn decision_level(of_task: bool, of_phase: bool) -> DecisionLevel {
    match (of_task, of_phase) {
        (true, _) => DecisionLevel::Task,
        (false, true) => DecisionLevel::Phase,
        (false, false) => DecisionLevel::Lane,
    }
}

pub async fn list(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
) -> Result<Vec<LaneSummary>, LanesError> {
    require_member(db, user, organization).await?;
    let lanes = store::list_lanes_of_organization(db, organization).await?;
    let phases = store::list_phases_of_organization(db, organization).await?;
    Ok(lanes
        .into_iter()
        .map(|row| lane_summary(row, &phases))
        .collect())
}

fn lane_summary(row: store::LaneSummaryRow, phases: &[store::PhaseSummaryRow]) -> LaneSummary {
    let own_phases = phases
        .iter()
        .filter(|phase| phase.lane == row.lane)
        .map(|phase| PhaseSummary {
            phase: phase.phase,
            name: phase.name.clone(),
            state: phase.state,
        })
        .collect();
    LaneSummary {
        lane: row.lane,
        goal: row.goal,
        opened_at: row.opened_at,
        last_event_at: row.last_event_at,
        closed_at: row.closed_at,
        close_reason: row.close_reason,
        phases: own_phases,
    }
}

fn phase_with_tasks(
    row: store::PhaseRow,
    tasks: &[store::LaneTaskRow],
    orders: &[store::TaskAfterRow],
) -> Phase {
    Phase {
        phase: row.phase,
        name: row.name,
        done_when: row.done_when,
        state: row.state,
        evidence: row.evidence,
        skip_reason: row.skip_reason,
        tasks: tasks
            .iter()
            .filter(|task| task.phase == row.phase)
            .map(|task| lane_task(task, orders))
            .collect(),
    }
}

fn lane_task(row: &store::LaneTaskRow, orders: &[store::TaskAfterRow]) -> LaneTask {
    LaneTask {
        project: row.project.clone(),
        project_name: row.project_name.clone(),
        task: row.task.clone(),
        title: row.title.clone(),
        url: row.url.clone(),
        state: lane_task_state(row),
        progress: lane_task_progress(row),
        after: orders
            .iter()
            .filter(|order| order.project == row.project && order.task == row.task)
            .map(|order| LaneTaskAfter {
                project: order.on_project.clone(),
                task: order.on_task.clone(),
            })
            .collect(),
    }
}

fn lane_task_progress(row: &store::LaneTaskRow) -> LaneTaskProgress {
    if row.closed {
        return LaneTaskProgress::Closed;
    }
    if row.pr_merged {
        return LaneTaskProgress::Merged;
    }
    if row.asking {
        return LaneTaskProgress::Asking;
    }
    if row.pr_open {
        return LaneTaskProgress::PrOpen;
    }
    if row.started {
        return LaneTaskProgress::Working;
    }
    if row.waiting {
        return LaneTaskProgress::Waiting;
    }
    LaneTaskProgress::NotStarted
}

fn lane_task_state(row: &store::LaneTaskRow) -> LaneTaskState {
    match (row.started, row.closed) {
        (_, true) => LaneTaskState::Closed,
        (true, false) => LaneTaskState::Started,
        (false, false) => LaneTaskState::NotStarted,
    }
}

pub async fn list_events(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
    lane: &LaneId,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Positioned<ReportedLaneEvent>>, LanesError> {
    require_member(db, user, organization).await?;
    let subject = model::lane_subject(organization, lane);
    let entries = events::list_of_subject(db, &subject, after, limit).await?;
    Ok(entries
        .into_iter()
        .filter_map(positioned_reported)
        .collect())
}

fn positioned_reported(positioned: Positioned<Entry>) -> Option<Positioned<ReportedLaneEvent>> {
    let Positioned { position, value } = positioned;
    match value.event {
        Event::Lanes(event) => Some(Positioned {
            position,
            value: ReportedLaneEvent {
                id: value.id,
                at: value.at,
                event,
            },
        }),
        _ => None,
    }
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &LanesEvent,
    stamp: &Stamp<'_>,
    states: &mut LaneStates,
) -> Result<(), ApplyError> {
    let (organization, lane) = (event.organization(), event.lane());
    if let LanesEvent::LaneOpened(opened) = event {
        let inserted = store::insert_lane(conn, opened, stamp).await?;
        refuse_unless(inserted, "the lane exists already")?;
        states.set(organization, lane, LaneState::Open);
        return Ok(());
    }
    match lane_state(conn, states, organization, lane).await? {
        LaneState::Missing => return Err(refused(NO_SUCH_LANE)),
        LaneState::Closed => return Err(refused("the lane is closed")),
        LaneState::Open => {}
    }
    match event {
        LanesEvent::LaneOpened(_) => Ok(()),
        LanesEvent::LaneClosed(closed) => {
            apply_lane_closed(conn, closed, stamp).await?;
            states.set(organization, lane, LaneState::Closed);
            Ok(())
        }
        LanesEvent::PhasePlanned(planned) => refuse_unless(
            store::insert_phase(conn, planned, stamp).await?,
            NOT_THE_NEXT_PHASE,
        ),
        LanesEvent::PhaseStarted(started) => refuse_unless(
            store::update_phase_started(conn, started, stamp).await?,
            "the phase is not planned",
        ),
        LanesEvent::PhaseSkipped(skipped) => refuse_unless(
            store::update_phase_skipped(conn, skipped, stamp).await?,
            "the phase is not planned or started",
        ),
        LanesEvent::PhaseFinished(finished) => apply_phase_finished(conn, finished, stamp).await,
        LanesEvent::TaskAdded(added) => apply_task_added(conn, added, stamp).await,
        LanesEvent::TaskAfterAdded(added) => apply_task_after_added(conn, added, stamp).await,
        LanesEvent::TaskAfterRemoved(removed) => apply_task_after_removed(conn, removed).await,
        LanesEvent::DecisionMade(_) | LanesEvent::NoteAdded(_) | LanesEvent::HandoffWritten(_) => {
            Ok(())
        }
    }
}

async fn lane_state(
    conn: &mut SqliteConnection,
    states: &mut LaneStates,
    organization: &OrganizationId,
    lane: &LaneId,
) -> Result<LaneState, ApplyError> {
    if let Some(known) = states.get(organization, lane) {
        return Ok(known);
    }
    let state = match store::find_lane(&mut *conn, organization, lane).await? {
        None => LaneState::Missing,
        Some(row) if row.closed_at.is_some() => LaneState::Closed,
        Some(_) => LaneState::Open,
    };
    states.set(organization, lane, state);
    Ok(state)
}

async fn apply_lane_closed(
    conn: &mut SqliteConnection,
    closed: &LaneClosed,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    if let Some(phase) = store::find_first_phase_not_finished_or_skipped(&mut *conn, closed).await?
    {
        return Err(ApplyError::Refused(format!(
            "phase {} is not finished or skipped",
            phase.get()
        )));
    }
    refuse_unless(
        store::update_lane_closed(conn, closed, stamp).await?,
        "the lane is closed",
    )
}

async fn apply_phase_finished(
    conn: &mut SqliteConnection,
    finished: &LanePhaseFinished,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    let unclosed = store::count_unclosed_tasks_of_phase(&mut *conn, finished).await?;
    refuse_unless(unclosed == 0, "a task of the phase is not closed")?;
    refuse_unless(
        store::update_phase_finished(conn, finished, stamp).await?,
        "the phase is not started",
    )
}

async fn apply_task_added(
    conn: &mut SqliteConnection,
    added: &LaneTaskAdded,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    let state =
        store::find_phase_state(&mut *conn, &added.organization, &added.lane, added.phase).await?;
    refuse_unless(state.is_some(), "the lane has no such phase")?;
    refuse_unless(state != Some(PhaseState::Finished), "the phase is finished")?;
    let organization = projects::find_organization_of_project(&mut *conn, &added.project).await?;
    refuse_unless(
        organization.as_ref() == Some(&added.organization),
        "the project is not in the organization of the lane",
    )?;
    refuse_unless(
        store::insert_lane_task(conn, added, stamp).await?,
        "the task is in a lane already",
    )
}

async fn apply_task_after_added(
    conn: &mut SqliteConnection,
    added: &LaneTaskAfterAdded,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    refuse_unless_both_in_lane(
        conn,
        &added.organization,
        &added.lane,
        [
            (&added.project, &added.task),
            (&added.on_project, &added.on_task),
        ],
    )
    .await?;
    let waiting = store::WaitedForRow {
        project: added.project.clone(),
        task: added.task.clone(),
    };
    let waited_for = store::WaitedForRow {
        project: added.on_project.clone(),
        task: added.on_task.clone(),
    };
    let cycle = store::exists_waiting_path(&mut *conn, &waited_for, &waiting).await?;
    refuse_unless(!cycle, "the order makes a cycle")?;
    refuse_unless(
        store::insert_task_after(conn, added, stamp).await?,
        "the task waits for that task already",
    )
}

async fn apply_task_after_removed(
    conn: &mut SqliteConnection,
    removed: &LaneTaskAfterRemoved,
) -> Result<(), ApplyError> {
    refuse_unless_both_in_lane(
        conn,
        &removed.organization,
        &removed.lane,
        [
            (&removed.project, &removed.task),
            (&removed.on_project, &removed.on_task),
        ],
    )
    .await?;
    refuse_unless(
        store::delete_task_after(conn, removed).await?,
        "the task does not wait for that task",
    )
}

async fn refuse_unless_both_in_lane(
    conn: &mut SqliteConnection,
    organization: &OrganizationId,
    lane: &LaneId,
    tasks: [(&ProjectId, &TaskId); 2],
) -> Result<(), ApplyError> {
    for (project, task) in tasks {
        let found = store::exists_lane_task(&mut *conn, organization, lane, project, task).await?;
        refuse_unless(found, "a task is not in the lane")?;
    }
    Ok(())
}

pub(crate) async fn refuse_task_waiting(
    conn: &mut SqliteConnection,
    project: &ProjectId,
    task: &TaskId,
) -> Result<(), ApplyError> {
    match store::find_open_task_waited_for(conn, project, task).await? {
        Some(waited_for) => Err(ApplyError::Refused(format!(
            "the task waits for {}/{}",
            waited_for.project, waited_for.task
        ))),
        None => Ok(()),
    }
}

async fn require_member_of_all(
    db: &Db,
    user: &UserId,
    reported: &[ReportedLaneEvent],
) -> Result<(), LanesError> {
    let organizations: HashSet<&OrganizationId> =
        reported.iter().map(|r| r.event.organization()).collect();
    for organization in organizations {
        require_member(db, user, organization).await?;
    }
    Ok(())
}

async fn require_member(
    db: &Db,
    user: &UserId,
    organization: &OrganizationId,
) -> Result<(), LanesError> {
    match accounts::find_role(db, organization, user).await? {
        Some(_) => Ok(()),
        None => Err(LanesError::NotMember {
            organization: organization.clone(),
        }),
    }
}

fn not_found(organization: &OrganizationId, lane: &LaneId) -> LanesError {
    LanesError::NotFound {
        organization: organization.clone(),
        lane: lane.clone(),
    }
}

fn refuse_unless(done: bool, reason: &'static str) -> Result<(), ApplyError> {
    if done { Ok(()) } else { Err(refused(reason)) }
}

fn refused(reason: &'static str) -> ApplyError {
    ApplyError::Refused(reason.to_owned())
}
