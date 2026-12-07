use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Context;
use tenport_server::accounts::{GithubLogin, NewUser, Role, Token};
use tenport_server::cluster::{Cluster, FakeCluster, KubeCluster, StatefulSetRef};
use tenport_server::command::{self, Command, USAGE};
use tenport_server::config::{Config, Mode, TaskArchiveBucketConfig};
use tenport_server::events::Actor;
use tenport_server::fakes::{FakeBucket, FakeClickUp, FakeGithub, FakeRequests};
use tenport_server::github::{GITHUB_API, GithubApp};
use tenport_server::http::{self, AppState, Limiter, Limits};
use tenport_server::name::Name;
use tenport_server::pull_requests::PullRequests;
use tenport_server::retries::StatusRetry;
use tenport_server::run_credentials::{InjectorToken, RunCredentialKey, RunCredentials};
use tenport_server::runs::{Buildkit, RunTemplate, Runs};
use tenport_server::task_archives::TaskArchiveBucket;
use tenport_server::tracker::{CLICKUP_API, Trackers};
use tenport_server::{accounts, db, github_webhooks, logs};
use tokio::net::TcpListener;
use tokio::signal::unix::{Signal, SignalKind, signal};

const USAGE_EXIT: u8 = 2;
const FINISHED_RUNS_PERIOD: Duration = Duration::from_secs(30);
const BUILDKIT_IDLE_PERIOD: Duration = Duration::from_secs(60);
const STATUS_CHANGES_PERIOD: Duration = Duration::from_secs(60);
const COMMIT_STATUSES_PERIOD: Duration = Duration::from_secs(60);

#[tokio::main]
async fn main() -> ExitCode {
    logs::init();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = match command::parse(&args) {
        Ok(command) => command,
        Err(error) => {
            tracing::error!("{error}\n{USAGE}");
            return ExitCode::from(USAGE_EXIT);
        }
    };
    let result = match command {
        Command::Serve => serve().await,
        Command::UserAdd(new_user) => add_user(new_user).await,
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!("{error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn add_user(new_user: accounts::NewUser) -> anyhow::Result<()> {
    let config = Config::from_env()?;
    let db = db::open(&config.database).await?;
    let added = accounts::add_user(&db, Actor::Server, new_user).await?;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &added)?;
    writeln!(out)?;
    Ok(())
}

async fn serve() -> anyhow::Result<()> {
    let config = Config::from_env()?;
    let fakes = start_fakes(&config).await?;
    let bucket = config.task_archive_bucket.as_ref().context(
        "TENPORT_TASK_ARCHIVE_BUCKET is not set: runs need the bucket of the task archives",
    )?;
    let task_archives = TaskArchiveBucket::open(&bucket_of(bucket, fakes.as_ref()))?;
    let key_file = config
        .run_credential_key_file
        .as_ref()
        .context("TENPORT_RUN_CREDENTIAL_KEY_FILE is not set: each run needs a placeholder")?;
    let run_credential_key = RunCredentialKey::read(key_file)?;
    let injector_token = InjectorToken::read(
        config
            .injector_token_file
            .as_ref()
            .context("TENPORT_INJECTOR_TOKEN_FILE is not set: the injector needs it to ask")?,
    )?;
    let github = Arc::new(GithubApp::read(
        config
            .github_app_id
            .as_deref()
            .context("TENPORT_GITHUB_APP_ID is not set: runs need the GitHub App")?,
        config
            .github_app_key_file
            .as_ref()
            .context("TENPORT_GITHUB_APP_KEY_FILE is not set: runs need the GitHub App")?,
        fakes.as_ref().map_or(GITHUB_API, |fakes| &fakes.github.url),
    )?);
    let github_webhook_secret = config
        .github_webhook_secret_file
        .as_deref()
        .map(github_webhooks::read_secret)
        .transpose()?;
    if github_webhook_secret.is_none() {
        tracing::info!(
            "TENPORT_GITHUB_WEBHOOK_SECRET_FILE is not set: POST /github/webhook answers 404"
        );
    }
    let db = db::open(&config.database).await?;
    let (cluster, fake_cluster) = connect_cluster(&config).await?;
    if let Mode::Try { token } = &config.mode {
        add_try_user(&db, token.clone()).await?;
    }
    let buildkit_statefulset = buildkit_statefulset(&config);
    let template = RunTemplate {
        dir: config.run_template,
        services_dir: config.run_services,
    };
    let task_archives = Arc::new(task_archives);
    let run_credentials = Arc::new(RunCredentials::new(
        cluster.clone(),
        run_credential_key,
        github.clone(),
    ));
    let trackers = Arc::new(Trackers::new(
        cluster.clone(),
        github.clone(),
        fakes
            .as_ref()
            .map_or(CLICKUP_API, |fakes| &fakes.clickup.url),
        StatusRetry::default(),
    )?);
    let pull_requests = Arc::new(PullRequests::new(
        github,
        trackers.clone(),
        StatusRetry::default(),
    )?);
    let buildkit = Buildkit {
        statefulset: buildkit_statefulset,
        idle: config.buildkit_idle,
    };
    let runs = Runs::new(
        cluster.clone(),
        template,
        config.box_image,
        task_archives.clone(),
        run_credentials.clone(),
        pull_requests.clone(),
        buildkit,
    );
    let listener = TcpListener::bind(config.listen)
        .await
        .with_context(|| format!("cannot listen on {}", config.listen))?;
    let terminate = signal(SignalKind::terminate()).context("cannot watch SIGTERM")?;
    tracing::info!(address = %config.listen, "listening");
    let runs = Arc::new(runs);
    tokio::spawn(
        runs.clone()
            .record_finished_runs_every(db.clone(), FINISHED_RUNS_PERIOD),
    );
    tokio::spawn(
        runs.clone()
            .scale_down_buildkit_when_idle_every(db.clone(), BUILDKIT_IDLE_PERIOD),
    );
    tokio::spawn(
        trackers
            .clone()
            .send_status_changes_every(db.clone(), STATUS_CHANGES_PERIOD),
    );
    tokio::spawn(
        pull_requests
            .clone()
            .write_commit_statuses_every(db.clone(), COMMIT_STATUSES_PERIOD),
    );
    tokio::spawn(refresh_open_pull_requests(
        pull_requests.clone(),
        db.clone(),
    ));
    let state = AppState {
        db,
        cluster,
        runs,
        run_credentials,
        task_archives,
        trackers,
        pull_requests,
        injector_token: Arc::new(injector_token),
        limiter: Arc::new(Limiter::new(Limits::default())),
        github_webhook_secret,
        fake_cluster,
        fake_github: fakes.as_ref().map(|fakes| fakes.github.clone()),
        fake_requests: fakes.map(|fakes| fakes.requests),
    };
    axum::serve(listener, http::router(state))
        .with_graceful_shutdown(stopped(terminate))
        .await?;
    tracing::info!("stopped");
    Ok(())
}

async fn connect_cluster(
    config: &Config,
) -> anyhow::Result<(Arc<dyn Cluster>, Option<Arc<FakeCluster>>)> {
    if let Mode::Try { .. } = config.mode {
        tracing::info!("TENPORT_MODE is try: the runs go to a fake cluster");
        let cluster = Arc::new(FakeCluster::default());
        cluster.set_scale(&buildkit_statefulset(config), 0);
        return Ok((cluster.clone(), Some(cluster)));
    }
    let cluster = KubeCluster::connect(&config.run_namespace)
        .await
        .context("cannot reach the Kubernetes API")?;
    Ok((Arc::new(cluster), None))
}

struct Fakes {
    requests: FakeRequests,
    github: FakeGithub,
    clickup: FakeClickUp,
    bucket: FakeBucket,
}

async fn start_fakes(config: &Config) -> anyhow::Result<Option<Fakes>> {
    let Mode::Try { .. } = config.mode else {
        return Ok(None);
    };
    let requests = FakeRequests::default();
    let github = FakeGithub::start(&requests)
        .await
        .context("cannot start the fake GitHub")?;
    github.install_every_repo();
    let clickup = FakeClickUp::start(&requests)
        .await
        .context("cannot start the fake ClickUp")?;
    let bucket = FakeBucket::start(&requests)
        .await
        .context("cannot start the fake bucket")?;
    tracing::info!("TENPORT_MODE is try: GitHub, ClickUp and the bucket are fakes");
    Ok(Some(Fakes {
        requests,
        github,
        clickup,
        bucket,
    }))
}

fn bucket_of(config: &TaskArchiveBucketConfig, fakes: Option<&Fakes>) -> TaskArchiveBucketConfig {
    let mut config = config.clone();
    if let Some(fakes) = fakes {
        config.url.clone_from(&fakes.bucket.url);
    }
    config
}

fn buildkit_statefulset(config: &Config) -> StatefulSetRef {
    StatefulSetRef {
        namespace: config.buildkit_namespace.clone(),
        name: config.buildkit_statefulset.clone(),
    }
}

async fn add_try_user(db: &db::Db, token: Token) -> anyhow::Result<()> {
    if accounts::authenticate(db, &token).await?.is_some() {
        return Ok(());
    }
    let try_user = NewUser {
        organization_name: Name::parse("Try")?,
        name: Name::parse("Try")?,
        email: None,
        github: GithubLogin::parse("try-user")?,
        role: Role::Admin,
        token_name: Name::parse("try")?,
    };
    accounts::add_user_with_token(db, Actor::Server, try_user, token).await?;
    tracing::info!("TENPORT_MODE is try: the try user is added");
    Ok(())
}

async fn refresh_open_pull_requests(pull_requests: Arc<PullRequests>, db: db::Db) {
    if let Err(error) = pull_requests.refresh_open_pull_requests(&db).await {
        tracing::warn!(%error, "cannot read the open pull requests again from GitHub");
    }
}

async fn stopped(mut terminate: Signal) {
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}
