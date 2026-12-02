use reqwest::Client;
use reqwest::header::{ACCEPT, USER_AGENT};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use time::OffsetDateTime;

use super::model::{TrackerComment, TrackerTask};
use super::{TrackerError, read_json};
use crate::github::{API_ACCEPT, CLIENT_NAME};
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
        let request = self
            .client
            .get(url)
            .bearer_auth(&self.token)
            .header(ACCEPT, API_ACCEPT)
            .header(USER_AGENT, CLIENT_NAME);
        read_json(request, url).await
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
