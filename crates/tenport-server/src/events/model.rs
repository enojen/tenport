use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::accounts::{AccountsEvent, UserId};
use crate::agents::AgentsEvent;
use crate::id::IdError;
use crate::projects::ProjectsEvent;
use crate::reports::ReportsEvent;
use crate::runs::RunsEvent;
use crate::tasks::TasksEvent;

const SERVER_ACTOR: &str = "server";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct EventId(Uuid);

impl EventId {
    pub fn now() -> Self {
        Self(Uuid::now_v7())
    }

    pub fn parse(raw: &str) -> Result<Self, uuid::Error> {
        Uuid::parse_str(raw).map(Self)
    }
}

impl fmt::Display for EventId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Actor {
    Server,
    User(UserId),
}

impl Actor {
    pub fn parse(raw: &str) -> Result<Self, IdError> {
        if raw == SERVER_ACTOR {
            return Ok(Self::Server);
        }
        UserId::parse(raw).map(Self::User)
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server => f.write_str(SERVER_ACTOR),
            Self::User(id) => id.fmt(f),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Event {
    Accounts(AccountsEvent),
    Agents(AgentsEvent),
    Projects(ProjectsEvent),
    Tasks(TasksEvent),
    Runs(RunsEvent),
    Reports(ReportsEvent),
}

impl Event {
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Accounts(event) => event.kind(),
            Self::Agents(event) => event.kind(),
            Self::Projects(event) => event.kind(),
            Self::Tasks(event) => event.kind(),
            Self::Runs(event) => event.kind(),
            Self::Reports(event) => event.kind(),
        }
    }

    pub fn subject(&self) -> String {
        match self {
            Self::Accounts(event) => event.subject(),
            Self::Agents(event) => event.subject(),
            Self::Projects(event) => event.subject(),
            Self::Tasks(event) => event.subject(),
            Self::Runs(event) => event.subject(),
            Self::Reports(event) => event.subject(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: EventId,
    pub at: OffsetDateTime,
    pub actor: Actor,
    pub event: Event,
}
