use std::fmt;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::accounts::{AccountsEvent, UserId};
use crate::agents::AgentsEvent;
use crate::lanes::LanesEvent;
use crate::projects::ProjectsEvent;
use crate::reports::ReportsEvent;
use crate::runs::{RunName, RunsEvent};
use crate::tasks::TasksEvent;

macro_rules! event_enum {
    (
        $(#[$attribute:meta])*
        $visibility:vis enum $name:ident {
            $($kind:tt => $variant:ident($body:ty),)*
        }
    ) => {
        $(#[$attribute])*
        $visibility enum $name {
            $(
                #[serde(rename = $kind)]
                $variant($body),
            )*
        }

        impl $name {
            pub fn kind(&self) -> &'static str {
                match self {
                    $(Self::$variant(_) => $kind,)*
                }
            }
        }
    };
}

pub(crate) use event_enum;

pub(super) const SERVER_ACTOR: &str = "server";
const RUN_ACTOR_PREFIX: &str = "run:";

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
    Run(RunName),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("an actor is server, a user id, or {RUN_ACTOR_PREFIX} and a run name")]
pub struct ActorError;

impl Actor {
    pub fn parse(raw: &str) -> Result<Self, ActorError> {
        if raw == SERVER_ACTOR {
            return Ok(Self::Server);
        }
        if let Some(run) = raw.strip_prefix(RUN_ACTOR_PREFIX) {
            return RunName::parse(run).map(Self::Run).map_err(|_| ActorError);
        }
        UserId::parse(raw).map(Self::User).map_err(|_| ActorError)
    }
}

impl fmt::Display for Actor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server => f.write_str(SERVER_ACTOR),
            Self::User(id) => id.fmt(f),
            Self::Run(run) => write!(f, "{RUN_ACTOR_PREFIX}{run}"),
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
    Lanes(LanesEvent),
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
            Self::Lanes(event) => event.kind(),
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
            Self::Lanes(event) => event.subject(),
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
