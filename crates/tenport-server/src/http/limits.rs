use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::{Semaphore, SemaphorePermit};

use super::AppState;
use super::error::HttpError;
use super::github_webhooks::WEBHOOK_PATH;
use crate::accounts::UserId;

#[cfg(test)]
mod tests;

const WEBHOOK_RETRY_SECONDS: u64 = 1;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub request_timeout: Duration,
    pub concurrent_requests: usize,
    pub concurrent_webhooks: usize,
    pub requests_per_second: u32,
    pub request_burst: u32,
    pub log_streams_per_user: usize,
    pub event_streams_per_user: usize,
    pub body_bytes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            request_timeout: Duration::from_secs(30),
            concurrent_requests: 64,
            concurrent_webhooks: 8,
            requests_per_second: 10,
            request_burst: 20,
            log_streams_per_user: 5,
            event_streams_per_user: 5,
            body_bytes: 2 * 1024 * 1024,
        }
    }
}

pub struct Limiter {
    limits: Limits,
    requests: Semaphore,
    webhooks: Semaphore,
    buckets: Mutex<HashMap<UserId, Bucket>>,
    log_streams: OpenStreams,
    event_streams: OpenStreams,
}

type OpenStreams = Arc<Mutex<HashMap<UserId, usize>>>;

struct Bucket {
    tokens: f64,
    filled_at: Instant,
}

pub struct StreamPermit {
    streams: OpenStreams,
    user: UserId,
}

impl Limiter {
    pub fn new(limits: Limits) -> Self {
        Self {
            limits,
            requests: Semaphore::new(limits.concurrent_requests),
            webhooks: Semaphore::new(limits.concurrent_webhooks),
            buckets: Mutex::new(HashMap::new()),
            log_streams: OpenStreams::default(),
            event_streams: OpenStreams::default(),
        }
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }

    async fn take_place(&self, path: &str) -> Result<SemaphorePermit<'_>, HttpError> {
        if path == WEBHOOK_PATH {
            return self
                .webhooks
                .try_acquire()
                .map_err(|_| HttpError::TooManyRequests {
                    retry_after: WEBHOOK_RETRY_SECONDS,
                });
        }
        self.requests.acquire().await.map_err(HttpError::internal)
    }

    pub fn take_request(&self, user: &UserId, now: Instant) -> Result<(), HttpError> {
        let rate = f64::from(self.limits.requests_per_second);
        let burst = f64::from(self.limits.request_burst);
        let mut buckets = lock(&self.buckets);
        let bucket = buckets.entry(user.clone()).or_insert(Bucket {
            tokens: burst,
            filled_at: now,
        });
        let elapsed = now
            .saturating_duration_since(bucket.filled_at)
            .as_secs_f64();
        bucket.tokens = (bucket.tokens + elapsed * rate).min(burst);
        bucket.filled_at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            return Ok(());
        }
        Err(HttpError::TooManyRequests {
            retry_after: seconds_until_one_token(bucket.tokens, rate),
        })
    }

    pub fn open_log_stream(&self, user: &UserId) -> Result<StreamPermit, HttpError> {
        let limit = self.limits.log_streams_per_user;
        open_stream(&self.log_streams, user, limit).ok_or(HttpError::TooManyLogStreams { limit })
    }

    pub fn open_event_stream(&self, user: &UserId) -> Result<StreamPermit, HttpError> {
        let limit = self.limits.event_streams_per_user;
        open_stream(&self.event_streams, user, limit)
            .ok_or(HttpError::TooManyEventStreams { limit })
    }
}

fn open_stream(streams: &OpenStreams, user: &UserId, limit: usize) -> Option<StreamPermit> {
    let mut open_streams = lock(streams);
    let open = open_streams.entry(user.clone()).or_insert(0);
    if *open >= limit {
        return None;
    }
    *open += 1;
    Some(StreamPermit {
        streams: streams.clone(),
        user: user.clone(),
    })
}

impl Drop for StreamPermit {
    fn drop(&mut self) {
        let mut streams = lock(&self.streams);
        if let Some(open) = streams.get_mut(&self.user) {
            *open = open.saturating_sub(1);
            if *open == 0 {
                streams.remove(&self.user);
            }
        }
    }
}

pub async fn limit_requests(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    let limiter = &state.limiter;
    let _place = match limiter.take_place(request.uri().path()).await {
        Ok(place) => place,
        Err(refused) => return refused.into_response(),
    };
    let timeout = limiter.limits.request_timeout;
    match tokio::time::timeout(timeout, next.run(request)).await {
        Ok(response) => response,
        Err(_) => HttpError::Timeout {
            seconds: timeout.as_secs(),
        }
        .into_response(),
    }
}

fn seconds_until_one_token(tokens: f64, rate: f64) -> u64 {
    let seconds = ((1.0 - tokens) / rate).ceil();
    if seconds < 1.0 { 1 } else { seconds as u64 }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}
