use std::collections::HashMap;

use reqwest::header::{ACCEPT, ETAG, IF_NONE_MATCH, USER_AGENT};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::PullRequestsError;
use super::ci::{CheckRuns, CommitStatus};
use super::expected_ci::{BranchRule, FileContent, FileEntry};
use super::model::{PullRequestNumber, PullRequestState};
use crate::github::{API_ACCEPT, CLIENT_NAME, require_no_rate_limit};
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

#[derive(Debug, Deserialize)]
pub struct PolledPull {
    pub state: PullRequestState,
    pub draft: bool,
    pub mergeable: Option<bool>,
    #[serde(default)]
    pub mergeable_state: String,
    pub merged: bool,
    pub merge_commit_sha: Option<String>,
    pub head: Head,
    pub base: Base,
}

#[derive(Debug, Deserialize)]
pub struct Base {
    #[serde(rename = "ref")]
    pub name: String,
}

#[derive(Deserialize)]
struct Comparison {
    status: String,
}

const IN_BASE_STATUSES: [&str; 2] = ["behind", "identical"];
const CHECK_RUNS_PER_PAGE: u32 = 100;

#[derive(Default)]
pub struct CachedAnswers {
    earlier: HashMap<String, CachedAnswer>,
    now: HashMap<String, CachedAnswer>,
}

#[derive(Clone)]
struct CachedAnswer {
    etag: String,
    body: Value,
}

impl CachedAnswers {
    pub fn forget_unused(&mut self) {
        self.earlier = std::mem::take(&mut self.now);
    }

    fn find(&self, url: &str) -> Option<&CachedAnswer> {
        self.now.get(url).or_else(|| self.earlier.get(url))
    }

    fn keep(&mut self, url: &str, answer: CachedAnswer) {
        self.now.insert(url.to_owned(), answer);
    }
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

    pub async fn read_pull(
        &self,
        number: PullRequestNumber,
        cache: &mut CachedAnswers,
    ) -> Result<Option<PolledPull>, PullRequestsError> {
        let url = format!("{}/{number}", self.pulls_url());
        self.get_cached(&url, cache).await
    }

    pub async fn read_check_runs(
        &self,
        sha: &str,
        cache: &mut CachedAnswers,
    ) -> Result<CheckRuns, PullRequestsError> {
        let url = format!(
            "{}/check-runs?per_page={CHECK_RUNS_PER_PAGE}",
            self.commit_url(sha)
        );
        Ok(self.get_cached(&url, cache).await?.unwrap_or_default())
    }

    pub async fn read_commit_status(
        &self,
        sha: &str,
        cache: &mut CachedAnswers,
    ) -> Result<CommitStatus, PullRequestsError> {
        let url = format!("{}/status", self.commit_url(sha));
        Ok(self.get_cached(&url, cache).await?.unwrap_or_default())
    }

    pub async fn is_in_base(&self, base: &str, sha: &str) -> Result<bool, PullRequestsError> {
        let url = format!(
            "{}/repos/{}/compare/{base}...{sha}",
            self.api,
            self.repo.as_str()
        );
        let comparison: Comparison = require_found(self.get(&url).await?, url)?;
        Ok(IN_BASE_STATUSES.contains(&comparison.status.as_str()))
    }

    pub async fn read_branch_rules(
        &self,
        branch: &str,
    ) -> Result<Vec<BranchRule>, PullRequestsError> {
        let url = format!(
            "{}/repos/{}/rules/branches/{branch}",
            self.api,
            self.repo.as_str()
        );
        Ok(self.get(&url).await?.unwrap_or_default())
    }

    pub async fn read_folder(
        &self,
        path: &str,
        sha: &str,
    ) -> Result<Vec<FileEntry>, PullRequestsError> {
        Ok(self
            .get(&self.contents_url(path, sha))
            .await?
            .unwrap_or_default())
    }

    pub async fn read_file(
        &self,
        path: &str,
        sha: &str,
    ) -> Result<Option<FileContent>, PullRequestsError> {
        self.get(&self.contents_url(path, sha)).await
    }

    fn contents_url(&self, path: &str, sha: &str) -> String {
        format!(
            "{}/repos/{}/contents/{path}?ref={sha}",
            self.api,
            self.repo.as_str()
        )
    }

    fn commit_url(&self, sha: &str) -> String {
        format!("{}/repos/{}/commits/{sha}", self.api, self.repo.as_str())
    }

    async fn get_cached<T: DeserializeOwned>(
        &self,
        url: &str,
        cache: &mut CachedAnswers,
    ) -> Result<Option<T>, PullRequestsError> {
        let cached = cache.find(url).cloned();
        let mut request = self.with_headers(self.client.get(url));
        if let Some(cached) = &cached {
            request = request.header(IF_NONE_MATCH, &cached.etag);
        }
        let failed = |source| PullRequestsError::Request {
            url: url.to_owned(),
            source,
        };
        let response = request.send().await.map_err(failed)?;
        require_no_rate_limit(&response, url)?;
        let body = match (response.status(), cached) {
            (StatusCode::NOT_MODIFIED, Some(cached)) => cached,
            (StatusCode::NOT_FOUND, _) => return Ok(None),
            (status, _) if status.is_success() => fresh_answer(response, url).await?,
            (status, _) => {
                return Err(PullRequestsError::Answer {
                    url: url.to_owned(),
                    status,
                });
            }
        };
        let parsed = serde_json::from_value(body.body.clone()).map_err(|source| {
            PullRequestsError::Unreadable {
                url: url.to_owned(),
                source,
            }
        })?;
        if !body.etag.is_empty() {
            cache.keep(url, body);
        }
        Ok(Some(parsed))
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

async fn fresh_answer(response: Response, url: &str) -> Result<CachedAnswer, PullRequestsError> {
    let etag = response
        .headers()
        .get(ETAG)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_owned();
    let body = response
        .json()
        .await
        .map_err(|source| PullRequestsError::Request {
            url: url.to_owned(),
            source,
        })?;
    Ok(CachedAnswer { etag, body })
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
    require_no_rate_limit(&response, url)?;
    match response.status() {
        StatusCode::NOT_FOUND => Ok(None),
        status if status.is_success() => Ok(Some(response.json().await.map_err(failed)?)),
        status => Err(PullRequestsError::Answer {
            url: url.to_owned(),
            status,
        }),
    }
}
