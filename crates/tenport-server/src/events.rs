mod model;
mod store;

#[cfg(test)]
mod tests;

use std::fmt::Display;
use std::slice;

use sqlx::SqliteConnection;
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::db::Db;
use crate::{accounts, agents, lanes, projects, reports, runs, tasks};

pub(crate) use model::event_enum;
pub use model::{Actor, ActorError, Entry, Event, EventId};

const APPEND_ATTEMPTS: u32 = 5;
const UNIQUE_POSITION: &str = "events.position";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Positioned<T> {
    pub position: i64,
    pub value: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Appended {
    New,
    Duplicate,
}

pub struct Stamp<'a> {
    pub id: &'a str,
    pub at: &'a str,
    pub actor: &'a str,
}

impl Stamp<'_> {
    pub fn is_server(&self) -> bool {
        self.actor == model::SERVER_ACTOR
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("{0}")]
    Refused(String),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

#[derive(Debug, thiserror::Error)]
pub enum EventsError {
    #[error("the event {id} was recorded before with other content")]
    Conflict { id: EventId },
    #[error("the event {id} is refused: {reason}")]
    Refused { id: EventId, reason: String },
    #[error("cannot encode the event: {0}")]
    Encode(#[from] serde_json::Error),
    #[error("cannot write the time of the event: {0}")]
    Time(#[from] time::error::Format),
    #[error("cannot record the event: {0}")]
    Database(#[from] sqlx::Error),
    #[error("cannot read the stored event {id}: {reason}")]
    Unreadable { id: String, reason: String },
}

impl EventsError {
    pub fn takes_a_taken_position(&self) -> bool {
        self.violates_unique(UNIQUE_POSITION)
    }

    pub fn violates_unique(&self, column: &str) -> bool {
        match self {
            Self::Database(sqlx::Error::Database(error)) => {
                error.is_unique_violation() && error.message().contains(column)
            }
            _ => false,
        }
    }
}

pub async fn append(db: &Db, actor: Actor, event: Event) -> Result<EventId, EventsError> {
    let entry = new_entry(actor, event, OffsetDateTime::now_utc());
    append_entries(db, slice::from_ref(&entry)).await?;
    Ok(entry.id)
}

pub async fn append_all(
    db: &Db,
    actor: Actor,
    events: Vec<Event>,
) -> Result<Vec<EventId>, EventsError> {
    let at = OffsetDateTime::now_utc();
    let entries: Vec<Entry> = events
        .into_iter()
        .map(|event| new_entry(actor.clone(), event, at))
        .collect();
    append_entries(db, &entries).await?;
    Ok(entries.iter().map(|entry| entry.id).collect())
}

pub async fn append_entries(db: &Db, entries: &[Entry]) -> Result<Vec<Appended>, EventsError> {
    let mut attempt = 1;
    loop {
        match append_once(db, entries).await {
            Err(error) if error.takes_a_taken_position() && attempt < APPEND_ATTEMPTS => {
                attempt += 1;
            }
            appended => return appended,
        }
    }
}

async fn append_once(db: &Db, entries: &[Entry]) -> Result<Vec<Appended>, EventsError> {
    let mut tx = db.begin().await?;
    let mut appended = Vec::with_capacity(entries.len());
    let mut lane_states = lanes::LaneStates::default();
    for entry in entries {
        appended.push(write(&mut tx, entry, &mut lane_states).await?);
    }
    tx.commit().await?;
    Ok(appended)
}

pub async fn list_of_subject(
    db: &Db,
    subject: &str,
    after: Option<i64>,
    limit: i64,
) -> Result<Vec<Positioned<Entry>>, EventsError> {
    let rows = store::list_events_of_subject(db, subject, after.unwrap_or(0), limit).await?;
    rows.iter().map(positioned_entry).collect()
}

pub async fn list_all(db: &Db) -> Result<Vec<Entry>, EventsError> {
    let rows = store::list_events(db).await?;
    rows.iter().map(entry).collect()
}

pub async fn list_of_subject_and_kind(
    db: &Db,
    subject: &str,
    kind: &str,
) -> Result<Vec<Entry>, EventsError> {
    let rows = store::list_events_of_subject_and_type(db, subject, kind).await?;
    rows.iter().map(entry).collect()
}

fn positioned_entry(row: &store::PositionedRow) -> Result<Positioned<Entry>, EventsError> {
    Ok(Positioned {
        position: row.position,
        value: entry(row)?,
    })
}

fn entry(row: &store::PositionedRow) -> Result<Entry, EventsError> {
    Ok(Entry {
        id: EventId::parse(&row.id).map_err(unreadable(&row.id))?,
        at: OffsetDateTime::parse(&row.at, &Rfc3339).map_err(unreadable(&row.id))?,
        actor: Actor::parse(&row.actor).map_err(unreadable(&row.id))?,
        event: serde_json::from_str(&row.body).map_err(unreadable(&row.id))?,
    })
}

fn unreadable<E: Display>(id: &str) -> impl FnOnce(E) -> EventsError + '_ {
    move |error| EventsError::Unreadable {
        id: id.to_owned(),
        reason: error.to_string(),
    }
}

fn new_entry(actor: Actor, event: Event, at: OffsetDateTime) -> Entry {
    Entry {
        id: EventId::now(),
        at,
        actor,
        event,
    }
}

async fn write(
    conn: &mut SqliteConnection,
    entry: &Entry,
    lane_states: &mut lanes::LaneStates,
) -> Result<Appended, EventsError> {
    let row = row(entry)?;
    if !store::insert_event(conn, &row).await? {
        return duplicate(conn, &row, entry.id).await;
    }
    apply(conn, entry, &row, lane_states)
        .await
        .map_err(|error| applied_error(error, entry.id))?;
    Ok(Appended::New)
}

async fn duplicate(
    conn: &mut SqliteConnection,
    row: &store::Row,
    id: EventId,
) -> Result<Appended, EventsError> {
    match store::find_event_by_id(conn, &row.id).await? {
        Some(existing) if existing == *row => Ok(Appended::Duplicate),
        _ => Err(EventsError::Conflict { id }),
    }
}

async fn apply(
    conn: &mut SqliteConnection,
    entry: &Entry,
    row: &store::Row,
    lane_states: &mut lanes::LaneStates,
) -> Result<(), ApplyError> {
    let stamp = Stamp {
        id: &row.id,
        at: &row.at,
        actor: &row.actor,
    };
    match &entry.event {
        Event::Accounts(event) => accounts::apply(conn, event, &stamp).await?,
        Event::Agents(event) => agents::apply(conn, event, &stamp).await?,
        Event::Projects(event) => projects::apply(conn, event, &stamp).await?,
        Event::Tasks(event) => tasks::apply(conn, event, &stamp).await?,
        Event::Runs(event) => runs::apply(conn, event, &stamp).await?,
        Event::Reports(event) => reports::apply(conn, event, &stamp).await?,
        Event::Lanes(event) => lanes::apply(conn, event, &stamp, lane_states).await?,
    }
    Ok(())
}

fn applied_error(error: ApplyError, id: EventId) -> EventsError {
    match error {
        ApplyError::Refused(reason) => EventsError::Refused { id, reason },
        ApplyError::Database(error) => EventsError::Database(error),
    }
}

fn row(entry: &Entry) -> Result<store::Row, EventsError> {
    Ok(store::Row {
        id: entry.id.to_string(),
        kind: entry.event.kind().to_owned(),
        subject: entry.event.subject(),
        actor: entry.actor.to_string(),
        at: entry.at.format(&Rfc3339)?,
        body: serde_json::to_string(&entry.event)?,
    })
}
