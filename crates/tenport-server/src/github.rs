use std::collections::HashMap;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use reqwest::header::{ACCEPT, HeaderMap, RETRY_AFTER, USER_AGENT};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::json;
use time::OffsetDateTime;

use crate::https_client::{HttpsError, https_client};
use crate::projects::Repo;

#[cfg(test)]
mod tests;

pub const GITHUB_API: &str = "https://api.github.com";
pub const GITHUB_HOSTS: [&str; 2] = ["github.com", "api.github.com"];
const JWT_BACK_SECONDS: i64 = 60;
const JWT_AHEAD_SECONDS: i64 = 540;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
pub(crate) const API_ACCEPT: &str = "application/vnd.github+json";
pub(crate) const CLIENT_NAME: &str = "tenport";
const PKCS1_HEADER: &str = "-----BEGIN RSA PRIVATE KEY-----";
const TOKEN_REUSE_MARGIN: time::Duration = time::Duration::minutes(5);
const RATE_LIMIT_STATUSES: [StatusCode; 2] = [StatusCode::FORBIDDEN, StatusCode::TOO_MANY_REQUESTS];
const RATE_LIMIT_REMAINING: &str = "x-ratelimit-remaining";
const RATE_LIMIT_RESET: &str = "x-ratelimit-reset";

#[derive(Debug, thiserror::Error)]
pub enum GithubError {
    #[error("cannot read {}: {source}", path.display())]
    Read { path: PathBuf, source: io::Error },
    #[error("the GitHub App key is not an RSA private key in PEM: {0}")]
    Key(String),
    #[error(transparent)]
    Client(#[from] HttpsError),
    #[error("GitHub did not answer {url}: {source}")]
    Request { url: String, source: reqwest::Error },
    #[error("GitHub answered {url} with {status}")]
    Answer { url: String, status: StatusCode },
    #[error("the GitHub App is not installed on {repo}")]
    NotInstalled { repo: String },
    #[error("GitHub limits the requests to {url}; ask again after {retry_after} seconds")]
    RateLimited { url: String, retry_after: u64 },
}

impl GithubError {
    pub(crate) fn is_temporary(&self) -> bool {
        match self {
            Self::Request { .. } | Self::RateLimited { .. } => true,
            Self::Answer { status, .. } => is_temporary_status(*status),
            _ => false,
        }
    }
}

pub(crate) fn is_temporary_status(status: StatusCode) -> bool {
    status.is_server_error() || status == StatusCode::TOO_MANY_REQUESTS
}

pub struct GithubApp {
    id: String,
    key: RsaKeyPair,
    api: String,
    client: Client,
    repo_tokens: Mutex<HashMap<(Repo, RepoAccess), RepoToken>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RepoAccess {
    Write,
    ReadOnly,
}

impl RepoAccess {
    fn permissions(self) -> serde_json::Value {
        match self {
            Self::Write => json!({
                "contents": "write",
                "pull_requests": "write",
                "issues": "write",
                "checks": "read",
                "statuses": "write",
            }),
            Self::ReadOnly => json!({ "contents": "read" }),
        }
    }
}

#[derive(Clone)]
pub struct RepoToken {
    pub token: String,
    pub expires: OffsetDateTime,
}

#[derive(Deserialize)]
struct Installation {
    id: u64,
}

#[derive(Deserialize)]
struct AccessToken {
    token: String,
    #[serde(with = "time::serde::rfc3339")]
    expires_at: OffsetDateTime,
}

impl GithubApp {
    pub fn new(id: &str, key_pem: &str, api: &str) -> Result<Self, GithubError> {
        Ok(Self {
            id: id.to_owned(),
            key: key_pair(key_pem)?,
            api: api.trim_end_matches('/').to_owned(),
            client: https_client(REQUEST_TIMEOUT)?,
            repo_tokens: Mutex::default(),
        })
    }

    pub fn read(id: &str, key_file: &Path, api: &str) -> Result<Self, GithubError> {
        let pem = std::fs::read_to_string(key_file).map_err(|source| GithubError::Read {
            path: key_file.to_owned(),
            source,
        })?;
        Self::new(id, &pem, api)
    }

    pub fn api(&self) -> &str {
        &self.api
    }

    pub async fn repo_token(
        &self,
        repo: &Repo,
        now: OffsetDateTime,
    ) -> Result<RepoToken, GithubError> {
        self.repo_token_with(repo, RepoAccess::Write, now).await
    }

    pub async fn read_only_repo_token(
        &self,
        repo: &Repo,
        now: OffsetDateTime,
    ) -> Result<RepoToken, GithubError> {
        self.repo_token_with(repo, RepoAccess::ReadOnly, now).await
    }

    async fn repo_token_with(
        &self,
        repo: &Repo,
        access: RepoAccess,
        now: OffsetDateTime,
    ) -> Result<RepoToken, GithubError> {
        let key = (repo.clone(), access);
        if let Some(token) = self.reusable_token(&key, now) {
            return Ok(token);
        }
        let token = self.mint_repo_token(repo, access, now).await?;
        self.lock_repo_tokens().insert(key, token.clone());
        Ok(token)
    }

    fn reusable_token(&self, key: &(Repo, RepoAccess), now: OffsetDateTime) -> Option<RepoToken> {
        self.lock_repo_tokens()
            .get(key)
            .filter(|token| token.expires - now > TOKEN_REUSE_MARGIN)
            .cloned()
    }

    fn lock_repo_tokens(&self) -> MutexGuard<'_, HashMap<(Repo, RepoAccess), RepoToken>> {
        self.repo_tokens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    async fn mint_repo_token(
        &self,
        repo: &Repo,
        access: RepoAccess,
        now: OffsetDateTime,
    ) -> Result<RepoToken, GithubError> {
        let jwt = self.jwt(now)?;
        let installation_url = format!("{}/repos/{}/installation", self.api, repo.as_str());
        let installation: Option<Installation> = self
            .send(self.client.get(&installation_url), &jwt, &installation_url)
            .await?;
        let installation = installation.ok_or_else(|| GithubError::NotInstalled {
            repo: repo.as_str().to_owned(),
        })?;
        let tokens_url = format!(
            "{}/app/installations/{}/access_tokens",
            self.api, installation.id
        );
        let body = json!({
            "repositories": [repo.name()],
            "permissions": access.permissions(),
        });
        let minted: Option<AccessToken> = self
            .send(self.client.post(&tokens_url).json(&body), &jwt, &tokens_url)
            .await?;
        let minted = minted.ok_or_else(|| GithubError::NotInstalled {
            repo: repo.as_str().to_owned(),
        })?;
        Ok(RepoToken {
            token: minted.token,
            expires: minted.expires_at,
        })
    }

    fn jwt(&self, now: OffsetDateTime) -> Result<String, GithubError> {
        let seconds = now.unix_timestamp();
        let header = URL_SAFE_NO_PAD.encode(json!({ "alg": "RS256", "typ": "JWT" }).to_string());
        let claims = json!({
            "iat": seconds - JWT_BACK_SECONDS,
            "exp": seconds + JWT_AHEAD_SECONDS,
            "iss": self.id,
        });
        let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
        let signed = format!("{header}.{payload}");
        let mut signature = vec![0; self.key.public().modulus_len()];
        self.key
            .sign(
                &RSA_PKCS1_SHA256,
                &SystemRandom::new(),
                signed.as_bytes(),
                &mut signature,
            )
            .map_err(|error| GithubError::Key(error.to_string()))?;
        Ok(format!("{signed}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    async fn send<T: DeserializeOwned>(
        &self,
        request: RequestBuilder,
        jwt: &str,
        url: &str,
    ) -> Result<Option<T>, GithubError> {
        let failed = |source| GithubError::Request {
            url: url.to_owned(),
            source,
        };
        let response = request
            .bearer_auth(jwt)
            .header(ACCEPT, API_ACCEPT)
            .header(USER_AGENT, CLIENT_NAME)
            .send()
            .await
            .map_err(failed)?;
        require_no_rate_limit(&response, url)?;
        match response.status() {
            StatusCode::NOT_FOUND => Ok(None),
            status if status.is_success() => Ok(Some(response.json().await.map_err(failed)?)),
            status => Err(GithubError::Answer {
                url: url.to_owned(),
                status,
            }),
        }
    }
}

impl fmt::Debug for GithubApp {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GithubApp")
            .field("id", &self.id)
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

impl fmt::Debug for RepoToken {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RepoToken")
            .field("expires", &self.expires)
            .finish_non_exhaustive()
    }
}

pub(crate) fn require_no_rate_limit(response: &Response, url: &str) -> Result<(), GithubError> {
    let seconds = rate_limit_seconds(
        response.status(),
        response.headers(),
        OffsetDateTime::now_utc(),
    );
    match seconds {
        Some(retry_after) => Err(GithubError::RateLimited {
            url: url.to_owned(),
            retry_after,
        }),
        None => Ok(()),
    }
}

fn rate_limit_seconds(status: StatusCode, headers: &HeaderMap, now: OffsetDateTime) -> Option<u64> {
    if !RATE_LIMIT_STATUSES.contains(&status) {
        return None;
    }
    retry_after_seconds(headers).or_else(|| seconds_to_reset(headers, now))
}

fn retry_after_seconds(headers: &HeaderMap) -> Option<u64> {
    header_text(headers, RETRY_AFTER.as_str())?.parse().ok()
}

fn seconds_to_reset(headers: &HeaderMap, now: OffsetDateTime) -> Option<u64> {
    if header_text(headers, RATE_LIMIT_REMAINING)? != "0" {
        return None;
    }
    let reset: i64 = header_text(headers, RATE_LIMIT_RESET)?.parse().ok()?;
    let seconds = u64::try_from(reset - now.unix_timestamp()).unwrap_or(0);
    Some(seconds.max(1))
}

fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok().map(str::trim)
}

fn key_pair(pem: &str) -> Result<RsaKeyPair, GithubError> {
    let body: String = pem
        .lines()
        .filter(|line| !line.starts_with("-----"))
        .map(str::trim)
        .collect();
    let der = STANDARD
        .decode(body)
        .map_err(|error| GithubError::Key(error.to_string()))?;
    let pair = if pem.contains(PKCS1_HEADER) {
        RsaKeyPair::from_der(&der)
    } else {
        RsaKeyPair::from_pkcs8(&der)
    };
    pair.map_err(|error| GithubError::Key(error.to_string()))
}
