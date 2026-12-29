use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::Request;
use axum::middleware::{self, Next};
use tempfile::TempDir;
use tenport_server::accounts::{self, GithubLogin, NewUser, Role, Token};
use tenport_server::cluster::{FakeCluster, StatefulSetRef};
use tenport_server::db::{self, Db};
use tenport_server::events::Actor;
use tenport_server::fakes::{FakeClickUp, FakeGithub, FakeRequests};
use tenport_server::github::GithubApp;
use tenport_server::github_webhooks;
use tenport_server::http::{AppState, Limiter, Limits, router};
use tenport_server::name::Name;
use tenport_server::pull_requests::PullRequests;
use tenport_server::retries::StatusRetry;
use tenport_server::run_credentials::{InjectorToken, RunCredentialKey, RunCredentials};
use tenport_server::runs::{Buildkit, ProjectRuntimeSettings, RunTemplate, Runs};
use tenport_server::steps::{RuntimeWait, Steps};
use tenport_server::tracker::Trackers;
use tokio::net::TcpListener;
use tracing::Instrument;

use crate::client;
use crate::query_record::{self, CALL_HEADER, CALL_SPAN_TARGET};

pub struct TestServer {
    pub address: SocketAddr,
    pub db: Db,
    pub cluster: Arc<FakeCluster>,
    pub github: FakeGithub,
    pub clickup: FakeClickUp,
    pub pull_requests: Arc<PullRequests>,
    _dir: TempDir,
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_on(FakeCluster::default()).await
    }

    pub async fn start_on(cluster: FakeCluster) -> Self {
        Self::start_with(cluster, Limits::default()).await
    }

    pub async fn start_with(cluster: FakeCluster, limits: Limits) -> Self {
        Self::start_with_options(
            cluster,
            limits,
            Some(GITHUB_WEBHOOK_SECRET),
            false,
            TEST_STATUS_RETRY,
        )
        .await
    }

    pub async fn start_without_github_webhook_secret() -> Self {
        Self::start_with_options(
            FakeCluster::default(),
            Limits::default(),
            None,
            false,
            TEST_STATUS_RETRY,
        )
        .await
    }

    pub async fn start_in_try_mode(cluster: FakeCluster) -> Self {
        Self::start_with_options(
            cluster,
            Limits::default(),
            Some(GITHUB_WEBHOOK_SECRET),
            true,
            TEST_STATUS_RETRY,
        )
        .await
    }

    pub async fn start_with_status_retry(status_retry: StatusRetry) -> Self {
        Self::start_with_options(
            FakeCluster::default(),
            Limits::default(),
            Some(GITHUB_WEBHOOK_SECRET),
            false,
            status_retry,
        )
        .await
    }

    async fn start_with_options(
        cluster: FakeCluster,
        limits: Limits,
        webhook_secret: Option<&str>,
        in_try_mode: bool,
        status_retry: StatusRetry,
    ) -> Self {
        let _ = rustls::crypto::ring::default_provider().install_default();
        query_record::install();
        let dir = tempfile::tempdir().unwrap();
        let db = db::open(&dir.path().join("tenport.db")).await.unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let cluster = Arc::new(cluster);
        let requests = FakeRequests::default();
        let github = FakeGithub::start(&requests).await.unwrap();
        let clickup = FakeClickUp::start(&requests).await.unwrap();
        let github_app =
            Arc::new(GithubApp::new(GITHUB_APP_ID, GITHUB_APP_KEY, &github.url).unwrap());
        let run_credentials = Arc::new(run_credentials_on(cluster.clone(), github_app.clone()));
        let trackers = Arc::new(
            Trackers::new(
                cluster.clone(),
                github_app.clone(),
                &clickup.url,
                status_retry,
            )
            .unwrap(),
        );
        let pull_requests =
            Arc::new(PullRequests::new(github_app, trackers.clone(), status_retry).unwrap());
        tokio::spawn(
            pull_requests
                .clone()
                .write_commit_statuses_every(db.clone(), Duration::from_secs(3600)),
        );
        tokio::spawn(
            trackers
                .clone()
                .send_status_changes_every(db.clone(), Duration::from_secs(3600)),
        );
        let runs = runs_on(
            cluster.clone(),
            run_credentials.clone(),
            pull_requests.clone(),
        );
        let runs = Arc::new(runs);
        let steps = Arc::new(Steps::new(runs.clone(), RUNTIME_WAIT));
        let app = tag_query_record_calls(router(AppState {
            db: db.clone(),
            cluster: cluster.clone(),
            runs,
            steps,
            run_credentials,
            trackers,
            pull_requests: pull_requests.clone(),
            injector_token: Arc::new(InjectorToken::new(INJECTOR_TOKEN)),
            limiter: Arc::new(Limiter::new(limits)),
            github_webhook_secret: webhook_secret.map(github_webhooks::secret_key),
            fake_cluster: in_try_mode.then(|| cluster.clone()),
            fake_github: in_try_mode.then(|| github.clone()),
            fake_requests: in_try_mode.then(|| requests.clone()),
        }));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            address,
            db,
            cluster,
            github,
            clickup,
            pull_requests,
            _dir: dir,
        }
    }

    pub fn new_pull_requests(&self) -> PullRequests {
        self.new_pull_requests_retrying(TEST_STATUS_RETRY)
    }

    pub fn new_pull_requests_retrying(&self, status_retry: StatusRetry) -> PullRequests {
        let github_app =
            Arc::new(GithubApp::new(GITHUB_APP_ID, GITHUB_APP_KEY, &self.github.url).unwrap());
        let trackers = Arc::new(
            Trackers::new(
                self.cluster.clone(),
                github_app.clone(),
                &self.clickup.url,
                status_retry,
            )
            .unwrap(),
        );
        PullRequests::new(github_app, trackers, status_retry).unwrap()
    }

    pub fn url(&self, path: &str) -> String {
        format!("http://{}{path}", self.address)
    }
}

impl TestServer {
    pub async fn add_user(&self, organization: &str, github: &str, role: Role) -> Token {
        let new_user = NewUser {
            organization_name: Name::parse(organization).unwrap(),
            name: Name::parse(github).unwrap(),
            email: None,
            github: GithubLogin::parse(github).unwrap(),
            role,
            token_name: Name::parse("test").unwrap(),
        };
        accounts::add_user(&self.db, Actor::Server, new_user)
            .await
            .unwrap()
            .token
    }

    pub async fn add_user_with_agent(&self, organization: &str, github: &str, role: Role) -> Token {
        let token = self.add_user(organization, github, role).await;
        let body = serde_json::json!({ "kind": "claude-code", "name": "personal" });
        let response = client::add_agent(self, &token, &body).await;
        assert_eq!(response.status(), reqwest::StatusCode::CREATED);
        token
    }
}

fn runs_on(
    cluster: Arc<FakeCluster>,
    run_credentials: Arc<RunCredentials>,
    pull_requests: Arc<PullRequests>,
) -> Runs {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let template = RunTemplate {
        dir: tests.join("run-template"),
    };
    Runs::new(
        cluster,
        template,
        "box:1".to_owned(),
        run_credentials,
        pull_requests,
        Buildkit {
            statefulset: buildkitd(),
            idle: BUILDKIT_IDLE,
        },
        ProjectRuntimeSettings {
            registry: Some(REGISTRY.to_owned()),
            sidecar_image: Some(SIDECAR_IMAGE.to_owned()),
        },
    )
}

fn tag_query_record_calls(router: Router) -> Router {
    router.layer(middleware::from_fn(
        |request: Request, next: Next| async move {
            let call = request
                .headers()
                .get(CALL_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let Some(call) = call else {
                return next.run(request).await;
            };
            let span = tracing::info_span!(target: CALL_SPAN_TARGET, "call", query_record = %call);
            next.run(request).instrument(span).await
        },
    ))
}

const RUNTIME_WAIT: RuntimeWait = RuntimeWait {
    timeout: Duration::from_secs(3),
    poll: Duration::from_millis(20),
};

pub const BUILDKIT_IDLE: Duration = Duration::from_secs(30 * 60);

pub fn buildkitd() -> StatefulSetRef {
    StatefulSetRef {
        namespace: "buildkit".to_owned(),
        name: "buildkitd".to_owned(),
    }
}

fn run_credentials_on(cluster: Arc<FakeCluster>, github: Arc<GithubApp>) -> RunCredentials {
    RunCredentials::new(cluster, RunCredentialKey::new(RUN_CREDENTIAL_KEY), github)
}

const TEST_STATUS_RETRY: StatusRetry = StatusRetry {
    first_wait: Duration::from_millis(50),
    longest_wait: Duration::from_millis(200),
    give_up_after: time::Duration::hours(24),
};

pub const REGISTRY: &str = "registry.test:5000";
pub const SIDECAR_IMAGE: &str = "ghcr.io/enojen/tenport-try-sidecar@sha256:0000";
pub const RUN_CREDENTIAL_KEY: &str = "key-for-tests";
pub const INJECTOR_TOKEN: &str = "injector-token-for-tests";
pub const GITHUB_WEBHOOK_SECRET: &str = "webhook-secret-for-tests";
pub const GITHUB_APP_ID: &str = "5669876";
const GITHUB_APP_KEY: &str = include_str!("../github-app-test-key.pem");
