use std::collections::VecDeque;
use std::convert::Infallible;
use std::time::Duration;

use axum::response::sse::{Event, KeepAlive, Sse};
use futures::Stream;
use futures::stream;

use super::limits::StreamPermit;
use super::tasks::StoredEvent;
use crate::accounts::UserId;
use crate::db::Db;
use crate::projects::ProjectId;
use crate::tasks::{self, TaskId};

const READ_EVERY: Duration = Duration::from_secs(1);
const EVENTS_PER_READ: i64 = 100;

pub struct FollowedTask {
    pub db: Db,
    pub user: UserId,
    pub project: ProjectId,
    pub task: TaskId,
}

struct Following {
    followed: FollowedTask,
    _permit: StreamPermit,
    after: Option<i64>,
    pending: VecDeque<StoredEvent>,
}

pub fn task_events(
    followed: FollowedTask,
    permit: StreamPermit,
    after: Option<i64>,
    stored: Vec<StoredEvent>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let following = Following {
        followed,
        _permit: permit,
        after,
        pending: stored.into(),
    };
    Sse::new(stream::unfold(following, next_event)).keep_alive(KeepAlive::default())
}

async fn next_event(mut following: Following) -> Option<(Result<Event, Infallible>, Following)> {
    loop {
        if let Some(stored) = following.pending.pop_front() {
            following.after = Some(stored.position);
            let event = Event::default()
                .id(stored.position.to_string())
                .json_data(&stored)
                .ok()?;
            return Some((Ok(event), following));
        }
        tokio::time::sleep(READ_EVERY).await;
        let FollowedTask {
            db,
            user,
            project,
            task,
        } = &following.followed;
        let found = tasks::list_events(db, user, project, task, following.after, EVENTS_PER_READ)
            .await
            .ok()?;
        following
            .pending
            .extend(found.into_iter().map(StoredEvent::from));
    }
}
