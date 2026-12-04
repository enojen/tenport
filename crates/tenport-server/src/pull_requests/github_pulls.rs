use reqwest::header::{ACCEPT, USER_AGENT};
use reqwest::{Client, RequestBuilder, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::PullRequestsError;
use super::model::{PullRequestNumber, PullRequestState};
use crate::github::{API_ACCEPT, CLIENT_NAME};
use crate::projects::Repo;
use crate::runs::Branch;

const MARK_READY: &str = "mutation($id: ID!) { markPullRequestReadyForReview(input: { pullRequestId: $id }) { pullRequest { isDraft } } }";

pub struct GithubPulls<'a> {
    client: &'a Client,
    api: &'a str,
    repo: Repo,
    token: String,
}

#[derive(Debug, Deserialize)]
pub struct GithubPull {
    pub number: PullRequestNumber,
    pub html_url: String,
    pub draft: bool,
    pub state: PullRequestState,
    pub node_id: String,
    pub head: Head,
}

#[derive(Debug, Deserialize)]
pub struct Head {
    pub sha: String,
}

#[derive(Deserialize)]
struct Reference {
    object: Head,
}

#[derive(Deserialize)]
struct GraphqlAnswer {
    data: Option<Value>,
    #[serde(default)]
    errors: Vec<GraphqlError>,
}

#[derive(Deserialize)]
struct GraphqlError {
    message: String,
}

pub struct NewPull<'a> {
    pub title: &'a str,
    pub body: &'a str,
    pub branch: &'a Branch,
    pub base: &'a Branch,
    pub draft: bool,
}

impl<'a> GithubPulls<'a> {
    pub fn new(client: &'a Client, api: &'a str, repo: Repo, token: String) -> Self {
        Self {
            client,
            api,
            repo,
            token,
        }
    }

    pub async fn find_open(
        &self,
        branch: &Branch,
    ) -> Result<Option<GithubPull>, PullRequestsError> {
        let url = format!(
            "{}?head={}:{}&state=open",
            self.pulls_url(),
            self.repo.owner(),
            branch.as_str()
        );
        let found: Vec<GithubPull> = self.get(&url).await?.unwrap_or_default();
        Ok(found.into_iter().next())
    }

    pub async fn read_branch_head(
        &self,
        branch: &Branch,
    ) -> Result<Option<String>, PullRequestsError> {
        let url = format!(
            "{}/repos/{}/git/ref/heads/{}",
            self.api,
            self.repo.as_str(),
            branch.as_str()
        );
        let found: Option<Reference> = self.get(&url).await?;
        Ok(found.map(|reference| reference.object.sha))
    }

    pub async fn create(&self, pull: &NewPull<'_>) -> Result<GithubPull, PullRequestsError> {
        let body = json!({
            "title": pull.title,
            "body": pull.body,
            "head": pull.branch.as_str(),
            "base": pull.base.as_str(),
            "draft": pull.draft,
        });
        let url = self.pulls_url();
        let request = self.with_headers(self.client.post(&url)).json(&body);
        require_found(read_json(request, &url).await?, url)
    }

    pub async fn update(
        &self,
        number: PullRequestNumber,
        title: &str,
        body: &str,
    ) -> Result<GithubPull, PullRequestsError> {
        let url = format!("{}/{number}", self.pulls_url());
        let request = self
            .with_headers(self.client.patch(&url))
            .json(&json!({ "title": title, "body": body }));
        require_found(read_json(request, &url).await?, url)
    }

    pub async fn mark_ready(&self, pull: &GithubPull) -> Result<(), PullRequestsError> {
        let url = format!("{}/graphql", self.api);
        let request = self
            .with_headers(self.client.post(&url))
            .json(&json!({ "query": MARK_READY, "variables": { "id": pull.node_id } }));
        let answer: GraphqlAnswer = require_found(read_json(request, &url).await?, url)?;
        require_no_graphql_errors(answer)
    }

    fn pulls_url(&self) -> String {
        format!("{}/repos/{}/pulls", self.api, self.repo.as_str())
    }

    async fn get<T: DeserializeOwned>(&self, url: &str) -> Result<Option<T>, PullRequestsError> {
        read_json(self.with_headers(self.client.get(url)), url).await
    }

    fn with_headers(&self, request: RequestBuilder) -> RequestBuilder {
        request
            .bearer_auth(&self.token)
            .header(ACCEPT, API_ACCEPT)
            .header(USER_AGENT, CLIENT_NAME)
    }
}

fn require_no_graphql_errors(answer: GraphqlAnswer) -> Result<(), PullRequestsError> {
    if answer.errors.is_empty() && answer.data.is_some() {
        return Ok(());
    }
    let messages: Vec<String> = answer
        .errors
        .into_iter()
        .map(|error| error.message)
        .collect();
    Err(PullRequestsError::Graphql {
        messages: messages.join("; "),
    })
}

fn require_found<T>(found: Option<T>, url: String) -> Result<T, PullRequestsError> {
    found.ok_or(PullRequestsError::Answer {
        url,
        status: StatusCode::NOT_FOUND,
    })
}

async fn read_json<T: DeserializeOwned>(
    request: RequestBuilder,
    url: &str,
) -> Result<Option<T>, PullRequestsError> {
    let failed = |source| PullRequestsError::Request {
        url: url.to_owned(),
        source,
    };
    let response = request.send().await.map_err(failed)?;
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        status if status.is_success() => Ok(Some(response.json().await.map_err(failed)?)),
        status => Err(PullRequestsError::Answer {
            url: url.to_owned(),
            status,
        }),
    }
}
