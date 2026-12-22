use super::error::TasksError;
use super::model::{CheckTier, LastChecks, Reported, StartedTask, TaskId, TasksEvent};
use super::state::{TaskState, WorktreeHead};
use super::{model, state, store};
use crate::accounts::UserId;
use crate::db::Db;
use crate::events::{self, Entry, Event, Positioned};
use crate::projects::{self, ProjectId};

const CHECK_FINISHED: &str = "check.finished";
pub(super) const ALL_EVENTS: i64 = i64::MAX;

pub async fn list_events(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Positioned<Reported>>, TasksError> {
    projects::require_member(db, user, project).await?;
    let subject = model::task_subject(project, task);
    let entries = events::list_of_subject(db, &subject, after, limit).await?;
    Ok(entries
        .into_iter()
        .filter_map(positioned_reported)
        .collect())
}

pub async fn fold_task(
    db: &Db,
    user: &UserId,
    project: &ProjectId,
    task: &TaskId,
) -> Result<TaskState, TasksError> {
    let events = list_events(db, user, project, task, None, ALL_EVENTS).await?;
    Ok(state::fold(
        events.iter().map(|positioned| &positioned.value),
    ))
}

pub fn worktree_of(state: &TaskState, given: Option<WorktreeHead>) -> Option<WorktreeHead> {
    given.or_else(|| state.worktree.clone())
}

pub(super) fn positioned_reported(positioned: Positioned<Entry>) -> Option<Positioned<Reported>> {
    let Positioned { position, value } = positioned;
    match value.event {
        Event::Tasks(event) => Some(Positioned {
            position,
            value: Reported {
                id: value.id,
                at: value.at,
                event,
            },
        }),
        _ => None,
    }
}

pub async fn find_task(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<Option<StartedTask>, TasksError> {
    Ok(store::find_task(db, project, task).await?)
}

pub async fn find_last_checks(
    db: &Db,
    project: &ProjectId,
    task: &TaskId,
) -> Result<LastChecks, TasksError> {
    let subject = model::task_subject(project, task);
    let mut entries = events::list_of_subject_and_kind(db, &subject, CHECK_FINISHED).await?;
    entries.sort_by_key(|entry| (entry.at, entry.id));
    Ok(entries.into_iter().fold(LastChecks::default(), with_check))
}

fn with_check(mut last: LastChecks, entry: Entry) -> LastChecks {
    let Event::Tasks(TasksEvent::CheckFinished(check)) = entry.event else {
        return last;
    };
    match check.tier {
        Some(CheckTier::Fast) => last.fast = Some(check),
        Some(CheckTier::Full) => last.full = Some(check),
        None => {}
    }
    last
}
