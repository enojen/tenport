use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use tokio::time::Instant;

use crate::events::EventId;

#[derive(Debug, Clone, Copy)]
pub struct StatusRetry {
    pub first_wait: Duration,
    pub longest_wait: Duration,
    pub give_up_after: time::Duration,
}

impl Default for StatusRetry {
    fn default() -> Self {
        Self {
            first_wait: Duration::from_secs(10),
            longest_wait: Duration::from_secs(3600),
            give_up_after: time::Duration::hours(24),
        }
    }
}

impl StatusRetry {
    fn wait_after(&self, attempts: u32) -> Duration {
        let doubled = 2_u32.saturating_pow(attempts.saturating_sub(1));
        self.first_wait
            .saturating_mul(doubled)
            .min(self.longest_wait)
    }
}

#[derive(Debug, Clone, Copy)]
struct Retry {
    attempts: u32,
    next: Instant,
}

pub struct Retries {
    policy: StatusRetry,
    waiting: Mutex<HashMap<EventId, Retry>>,
}

impl Retries {
    pub fn new(policy: StatusRetry) -> Self {
        Self {
            policy,
            waiting: Mutex::default(),
        }
    }

    pub fn is_due(&self, event: EventId) -> bool {
        self.lock()
            .get(&event)
            .is_none_or(|retry| retry.next <= Instant::now())
    }

    pub fn is_too_late(&self, at: OffsetDateTime) -> bool {
        OffsetDateTime::now_utc() - at >= self.policy.give_up_after
    }

    pub fn wait_for_retry(&self, event: EventId, at_least: Duration) {
        let mut waiting = self.lock();
        let attempts = waiting.get(&event).map_or(1, |retry| retry.attempts + 1);
        let wait = self.policy.wait_after(attempts).max(at_least);
        waiting.insert(
            event,
            Retry {
                attempts,
                next: Instant::now() + wait,
            },
        );
    }

    pub fn forget(&self, event: EventId) {
        self.lock().remove(&event);
    }

    pub fn forget_all_but(&self, events: &[EventId]) {
        self.lock().retain(|event, _| events.contains(event));
    }

    pub fn next_retry(&self) -> Option<Instant> {
        self.lock().values().map(|retry| retry.next).min()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<EventId, Retry>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
