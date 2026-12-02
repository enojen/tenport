use reqwest::Client;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;
use time::OffsetDateTime;

use super::model::{TrackerComment, TrackerTask};
use super::{TrackerError, read_json};
use crate::tasks::TaskId;

pub const CLICKUP_API: &str = "https://api.clickup.com/api/v2";
const NANOSECONDS_PER_MILLISECOND: i128 = 1_000_000;

pub struct ClickUp<'a> {
    client: &'a Client,
    api: &'a str,
    key: String,
}

#[derive(Deserialize)]
struct Task {
    id: String,
    name: String,
    markdown_description: Option<String>,
    url: String,
}

#[derive(Deserialize)]
struct Comments {
    comments: Vec<Comment>,
}

#[derive(Deserialize)]
struct Comment {
    comment_text: String,
    user: User,
    date: String,
}

#[derive(Deserialize)]
struct User {
    username: String,
}

impl<'a> ClickUp<'a> {
    pub fn new(client: &'a Client, api: &'a str, key: String) -> Self {
        Self { client, api, key }
    }

    pub async fn read_task(&self, task: &TaskId) -> Result<Option<TrackerTask>, TrackerError> {
        let task_url = format!(
            "{}/task/{}?include_markdown_description=true",
            self.api, task
        );
        let Some(found) = self.get::<Task>(&task_url).await? else {
            return Ok(None);
        };
        let comments_url = format!("{}/task/{}/comment", self.api, task);
        let comments = self
            .get::<Comments>(&comments_url)
            .await?
            .map_or_else(Vec::new, |page| page.comments);
        Ok(Some(TrackerTask {
            id: found.id,
            title: found.name,
            description: found.markdown_description,
            url: found.url,
            comments: oldest_first(comments)?,
        }))
    }

    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
    ) -> Result<Option<T>, TrackerError> {
        let request = self.client.get(url).header(AUTHORIZATION, &self.key);
        read_json(request, url).await
    }
}

fn oldest_first(newest_first: Vec<Comment>) -> Result<Vec<TrackerComment>, TrackerError> {
    newest_first
        .into_iter()
        .rev()
        .map(tracker_comment)
        .collect()
}

fn tracker_comment(comment: Comment) -> Result<TrackerComment, TrackerError> {
    Ok(TrackerComment {
        author: comment.user.username,
        date: date_of_milliseconds(&comment.date)?,
        body: comment.comment_text,
    })
}

pub(super) fn date_of_milliseconds(date: &str) -> Result<OffsetDateTime, TrackerError> {
    let invalid = || TrackerError::Date {
        date: date.to_owned(),
    };
    let milliseconds: i128 = date.parse().map_err(|_| invalid())?;
    OffsetDateTime::from_unix_timestamp_nanos(milliseconds * NANOSECONDS_PER_MILLISECOND)
        .map_err(|_| invalid())
}
