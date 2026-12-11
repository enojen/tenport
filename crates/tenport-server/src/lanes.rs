mod model;
mod store;

#[cfg(test)]
mod tests;

use std::collections::HashSet;

use sqlx::SqliteConnection;
use time::OffsetDateTime;

use crate::accounts::{self, AccountsError, OrganizationId, UserId};
use crate::db::Db;
use crate::events::{
    self, Actor, Appended, ApplyError, Entry, Event, EventId, EventsError, Positioned, Stamp,
};

pub use model::{
    Lane, LaneDecisionMade, LaneHandoffWritten, LaneId, LaneIdError, LaneNoteAdded, LaneOpened,
    LanePhaseFinished, LanePhasePlanned, LanePhaseSkipped, LanePhaseStarted, LaneSummary, LaneTask,
    LaneTaskAdded, LaneTaskProgress, LaneTaskState, LaneText, LanesEvent, Phase, PhaseNumber,
    PhaseState, PhaseSummary,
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
    Ok(Lane {
        organization: organization.clone(),
        id: lane.clone(),
        goal: found.goal,
        opened_at: found.opened_at,
        phases: phases
            .into_iter()
            .map(|phase| phase_with_tasks(phase, &tasks))
            .collect(),
    })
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
        phases: own_phases,
    }
}

fn phase_with_tasks(row: store::PhaseRow, tasks: &[store::LaneTaskRow]) -> Phase {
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
            .map(lane_task)
            .collect(),
    }
}

fn lane_task(row: &store::LaneTaskRow) -> LaneTask {
    LaneTask {
        project: row.project.clone(),
        project_name: row.project_name.clone(),
        task: row.task.clone(),
        title: row.title.clone(),
        url: row.url.clone(),
        state: lane_task_state(row),
        progress: lane_task_progress(row),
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
) -> Result<(), ApplyError> {
    if let LanesEvent::LaneOpened(opened) = event {
        let inserted = store::insert_lane(conn, opened, stamp).await?;
        return refuse_unless(inserted, "the lane exists already");
    }
    let lane = store::find_lane(&mut *conn, event.organization(), event.lane()).await?;
    refuse_unless(lane.is_some(), "the organization has no such lane")?;
    match event {
        LanesEvent::LaneOpened(_) => Ok(()),
        LanesEvent::PhasePlanned(planned) => refuse_unless(
            store::insert_phase(conn, planned, stamp).await?,
            "the phase is not the next number of the lane",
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
        LanesEvent::DecisionMade(_) | LanesEvent::NoteAdded(_) | LanesEvent::HandoffWritten(_) => {
            Ok(())
        }
    }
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
    let organization = store::find_organization_of_project(&mut *conn, &added.project).await?;
    refuse_unless(
        organization.as_ref() == Some(&added.organization),
        "the project is not in the organization of the lane",
    )?;
    refuse_unless(
        store::insert_lane_task(conn, added, stamp).await?,
        "the task is in a lane already",
    )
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
    if done {
        Ok(())
    } else {
        Err(ApplyError::Refused(reason))
    }
}
