use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use time::OffsetDateTime;

use super::model::{CreatedTrackerTask, Label, NewTrackerTask, TrackerComment, TrackerTask};
use super::{TrackerError, read_answer, send_request};
use crate::github::{API_ACCEPT, CLIENT_NAME, require_no_rate_limit};
use crate::name::Name;
use crate::projects::Repo;
use crate::tasks::TaskId;

const COMMENTS_PER_PAGE: usize = 100;

pub struct GithubIssues<'a> {
    client: &'a Client,
    api: &'a str,
    repo: Repo,
    token: String,
}

#[derive(Deserialize)]
struct Issue {
    number: u64,
    title: String,
    body: Option<String>,
    html_url: String,
}

#[derive(Deserialize)]
struct IssueState {
    state: String,
}

#[derive(Deserialize)]
struct Comment {
    user: User,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    body: Option<String>,
}

#[derive(Deserialize)]
struct User {
    login: String,
}

impl<'a> GithubIssues<'a> {
    pub fn new(client: &'a Client, api: &'a str, repo: Repo, token: String) -> Self {
        Self {
            client,
            api,
            repo,
            token,
        }
    }

    pub async fn read_task(&self, task: &TaskId) -> Result<Option<TrackerTask>, TrackerError> {
        let number = issue_number(task)?;
        let issue_url = format!("{}/repos/{}/issues/{number}", self.api, self.repo.as_str());
        let Some(issue) = self.get::<Issue>(&issue_url).await? else {
            return Ok(None);
        };
        let comments = self.list_comments(&issue_url).await?;
        Ok(Some(TrackerTask {
            id: issue.number.to_string(),
            title: issue.title,
            description: issue.body,
            url: issue.html_url,
            comments: comments.into_iter().map(tracker_comment).collect(),
        }))
    }

    pub async fn change_status(
        &self,
        task: &TaskId,
        wanted: &Name,
    ) -> Result<Option<String>, TrackerError> {
        let number = issue_number(task)?;
        let issue_url = format!("{}/repos/{}/issues/{number}", self.api, self.repo.as_str());
        let state = wanted.as_str().to_ascii_lowercase();
        let request = self
            .with_headers(self.client.patch(&issue_url))
            .json(&json!({ "state": state }));
        let changed: Option<IssueState> = read_json(request, &issue_url).await?;
        Ok(changed.map(|issue| issue.state))
    }

    pub async fn create_task(
        &self,
        task: &NewTrackerTask,
    ) -> Result<CreatedTrackerTask, TrackerError> {
        self.create_missing_labels(&task.labels).await?;
        let body = json!({
            "title": task.title.as_str(),
            "body": task.description,
            "labels": task.label_names(),
        });
        let url = format!("{}/repos/{}/issues", self.api, self.repo.as_str());
        let request = self.with_headers(self.client.post(&url)).json(&body);
        let created: Issue = read_json(request, &url)
            .await?
            .ok_or(TrackerError::Answer {
                url,
                status: StatusCode::NOT_FOUND,
            })?;
        Ok(CreatedTrackerTask {
            id: created.number.to_string(),
            url: created.html_url,
        })
    }

    async fn create_missing_labels(&self, labels: &[Label]) -> Result<(), TrackerError> {
        for label in labels {
            self.create_label_if_missing(label).await?;
        }
        Ok(())
    }

    async fn create_label_if_missing(&self, label: &Label) -> Result<(), TrackerError> {
        let labels_url = format!("{}/repos/{}/labels", self.api, self.repo.as_str());
        let mut label_url = Url::parse(&labels_url)?;
        label_url
            .path_segments_mut()
            .map_err(|()| url::ParseError::RelativeUrlWithCannotBeABaseBase)?
            .push(label.as_str());
        if self.get::<Value>(label_url.as_str()).await?.is_some() {
            return Ok(());
        }
        let request = self
            .with_headers(self.client.post(&labels_url))
            .json(&json!({ "name": label.as_str() }));
        match read_json::<Value>(request, &labels_url).await {
            Err(TrackerError::Answer {
                status: StatusCode::UNPROCESSABLE_ENTITY,
                ..
            }) => Ok(()),
            other => other.map(|_| ()),
        }
    }

    async fn list_comments(&self, issue_url: &str) -> Result<Vec<Comment>, TrackerError> {
        let mut comments = Vec::new();
        for page in 1.. {
            let url = format!("{issue_url}/comments?per_page={COMMENTS_PER_PAGE}&page={page}");
            let found: Vec<Comment> = self.get(&url).await?.unwrap_or_default();
            let is_last = found.len() < COMMENTS_PER_PAGE;
            comments.extend(found);
            if is_last {
                break;
            }
        }
        Ok(comments)
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>, TrackerError> {
        read_json(self.with_headers(self.client.get(url)), url).await
    }

    fn with_headers(&self, request: RequestBuilder) -> RequestBuilder {
        request
            .bearer_auth(&self.token)
            .header(ACCEPT, API_ACCEPT)
            .header(USER_AGENT, CLIENT_NAME)
    }
}

fn issue_number(task: &TaskId) -> Result<u64, TrackerError> {
    task.as_str()
        .parse()
        .map_err(|_| TrackerError::NotIssueNumber { task: task.clone() })
}

fn tracker_comment(comment: Comment) -> TrackerComment {
    TrackerComment {
        author: comment.user.login,
        date: comment.created_at,
        body: comment.body.unwrap_or_default(),
    }
}

async fn read_json<T: DeserializeOwned>(
    request: RequestBuilder,
    url: &str,
) -> Result<Option<T>, TrackerError> {
    let response = send_request(request, url).await?;
    require_no_rate_limit(&response, url)?;
    read_answer(response, url).await
}
