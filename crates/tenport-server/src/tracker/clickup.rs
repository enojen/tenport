use reqwest::Client;
use reqwest::header::AUTHORIZATION;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::model::{CreatedTrackerTask, ListId, NewTrackerTask, TrackerComment, TrackerTask};
use super::{TrackerError, read_json};
use crate::name::Name;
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

pub enum ClickUpPlace<'a> {
    List(&'a ListId),
    Parent(&'a TaskId),
}

#[derive(Deserialize)]
struct CreatedTask {
    id: String,
    url: String,
}

#[derive(Deserialize)]
struct StatusOfTask {
    status: Status,
    list: ListOfTask,
}

#[derive(Deserialize)]
struct ListOfTask {
    id: String,
}

#[derive(Deserialize)]
struct List {
    statuses: Vec<ListStatus>,
}

#[derive(Deserialize)]
struct ListStatus {
    status: String,
    orderindex: Value,
}

#[derive(Deserialize)]
struct Status {
    status: String,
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

    pub async fn change_status(
        &self,
        task: &TaskId,
        wanted: &Name,
    ) -> Result<Option<String>, TrackerError> {
        let task_url = format!("{}/task/{}", self.api, task);
        let Some(found) = self.get::<StatusOfTask>(&task_url).await? else {
            return Ok(None);
        };
        let spelling = self.list_spelling(&found.list.id, wanted).await?;
        if found.status.status == spelling {
            return Ok(Some(spelling));
        }
        let request = self
            .client
            .put(&task_url)
            .header(AUTHORIZATION, &self.key)
            .json(&json!({ "status": spelling }));
        let changed: Option<StatusOfTask> = read_json(request, &task_url).await?;
        Ok(changed.map(|task| task.status.status))
    }

    pub async fn create_task(
        &self,
        place: ClickUpPlace<'_>,
        task: &NewTrackerTask,
    ) -> Result<CreatedTrackerTask, TrackerError> {
        let mut body = json!({
            "name": task.title.as_str(),
            "markdown_description": task.description,
            "tags": task.label_names(),
        });
        let list = match place {
            ClickUpPlace::List(list) => list.as_str().to_owned(),
            ClickUpPlace::Parent(parent) => {
                body["parent"] = json!(parent.as_str());
                self.list_of_parent(parent).await?
            }
        };
        let url = format!("{}/list/{}/task", self.api, list);
        let request = self
            .client
            .post(&url)
            .header(AUTHORIZATION, &self.key)
            .json(&body);
        let created: CreatedTask = read_json(request, &url)
            .await?
            .ok_or(TrackerError::NoList { list })?;
        Ok(CreatedTrackerTask {
            id: created.id,
            url: created.url,
        })
    }

    async fn list_of_parent(&self, parent: &TaskId) -> Result<String, TrackerError> {
        let url = format!("{}/task/{}", self.api, parent);
        let found: StatusOfTask = self
            .get(&url)
            .await?
            .ok_or_else(|| TrackerError::NoParent {
                parent: parent.clone(),
            })?;
        Ok(found.list.id)
    }

    async fn list_spelling(&self, list: &str, wanted: &Name) -> Result<String, TrackerError> {
        let list_url = format!("{}/list/{}", self.api, list);
        let statuses = self
            .get::<List>(&list_url)
            .await?
            .map_or_else(Vec::new, |list| list.statuses);
        spelling_in(statuses, wanted)
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>, TrackerError> {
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

fn spelling_in(mut statuses: Vec<ListStatus>, wanted: &Name) -> Result<String, TrackerError> {
    statuses.sort_by(|a, b| order_of(a).total_cmp(&order_of(b)));
    let found = statuses
        .iter()
        .find(|status| status.status.eq_ignore_ascii_case(wanted.as_str()));
    match found {
        Some(status) => Ok(status.status.clone()),
        None => Err(TrackerError::StatusNotInList {
            status: wanted.to_string(),
            statuses: statuses.into_iter().map(|status| status.status).collect(),
        }),
    }
}

fn order_of(status: &ListStatus) -> f64 {
    match &status.orderindex {
        Value::Number(number) => number.as_f64().unwrap_or_default(),
        Value::String(text) => text.parse().unwrap_or_default(),
        _ => 0.0,
    }
}
