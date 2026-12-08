mod accounts;
mod agents;
mod auth;
mod error;
mod extract;
mod github_webhooks;
mod health;
mod lanes;
mod limits;
mod openapi;
mod page;
mod projects;
mod pull_requests;
mod reports;
mod router;
mod run_credentials;
mod runs;
mod sse;
mod tasks;
mod tries;

use std::sync::Arc;

use ring::hmac;

use crate::cluster::{Cluster, FakeCluster};
use crate::db::Db;
use crate::fakes::{FakeGithub, FakeRequests};
use crate::pull_requests::PullRequests;
use crate::run_credentials::{InjectorToken, RunCredentials};
use crate::runs::Runs;
use crate::task_archives::TaskArchiveBucket;
use crate::tracker::Trackers;

pub use limits::{Limiter, Limits};
pub use router::router;

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub cluster: Arc<dyn Cluster>,
    pub runs: Arc<Runs>,
    pub run_credentials: Arc<RunCredentials>,
    pub task_archives: Arc<TaskArchiveBucket>,
    pub trackers: Arc<Trackers>,
    pub pull_requests: Arc<PullRequests>,
    pub injector_token: Arc<InjectorToken>,
    pub limiter: Arc<Limiter>,
    pub github_webhook_secret: Option<hmac::Key>,
    pub fake_cluster: Option<Arc<FakeCluster>>,
    pub fake_github: Option<FakeGithub>,
    pub fake_requests: Option<FakeRequests>,
}
