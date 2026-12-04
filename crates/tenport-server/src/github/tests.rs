use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::extract::{Path, State};
use axum::http::HeaderValue;
use axum::response::{IntoResponse, Response as AxumResponse};
use axum::routing::{get, post};
use ring::signature::{RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey};
use serde_json::Value;
use time::macros::datetime;
use tokio::net::TcpListener;

use super::*;

const TEST_KEY: &str = include_str!("../../tests/github-app-test-key.pem");

fn app() -> GithubApp {
    GithubApp::new("5669876", TEST_KEY, "https://api.example.test/").unwrap()
}

fn claims(jwt: &str) -> Value {
    let payload = jwt.split('.').nth(1).unwrap();
    serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap()
}

#[test]
fn the_app_jwt_is_signed_with_the_app_key_and_good_for_ten_minutes_around_now() {
    let app = app();
    let now = datetime!(2026-11-18 10:00:00 UTC);

    let jwt = app.jwt(now).unwrap();

    let (signed, signature) = jwt.rsplit_once('.').unwrap();
    let public = UnparsedPublicKey::new(&RSA_PKCS1_2048_8192_SHA256, app.key.public().as_ref());
    public
        .verify(
            signed.as_bytes(),
            &URL_SAFE_NO_PAD.decode(signature).unwrap(),
        )
        .unwrap();
    let claims = claims(&jwt);
    assert_eq!(claims["iss"], "5669876");
    assert_eq!(claims["iat"], now.unix_timestamp() - 60);
    assert_eq!(claims["exp"], now.unix_timestamp() + 540);
}

#[test]
fn a_key_that_is_not_an_rsa_key_is_refused() {
    let broken = "-----BEGIN RSA PRIVATE KEY-----\nbm90IGEga2V5\n-----END RSA PRIVATE KEY-----\n";

    assert!(matches!(
        GithubApp::new("1", broken, GITHUB_API),
        Err(GithubError::Key(_))
    ));
}

#[test]
fn the_debug_texts_hide_the_key_and_the_token() {
    let token = RepoToken {
        token: "ghs_secret".to_owned(),
        expires: datetime!(2026-11-18 11:00:00 UTC),
    };

    assert!(!format!("{token:?}").contains("ghs_secret"));
    assert!(format!("{:?}", app()).contains("5669876"));
}

const TOKEN_EXPIRES: &str = "2026-11-18T11:00:00Z";
const RATE_LIMITED_OWNER: &str = "limited";

async fn installation(Path((owner, _)): Path<(String, String)>) -> AxumResponse {
    if owner == RATE_LIMITED_OWNER {
        let mut response = StatusCode::TOO_MANY_REQUESTS.into_response();
        response
            .headers_mut()
            .insert(RETRY_AFTER, HeaderValue::from_static("42"));
        return response;
    }
    axum::Json(json!({ "id": 7 })).into_response()
}

async fn access_token(State(mints): State<Arc<AtomicUsize>>) -> axum::Json<Value> {
    let count = mints.fetch_add(1, Ordering::SeqCst) + 1;
    axum::Json(json!({ "token": format!("ghs_{count}"), "expires_at": TOKEN_EXPIRES }))
}

async fn fake_github() -> (GithubApp, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mints = Arc::new(AtomicUsize::new(0));
    let router = Router::new()
        .route("/repos/{owner}/{repo}/installation", get(installation))
        .route("/app/installations/{id}/access_tokens", post(access_token))
        .with_state(mints.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    (GithubApp::new("5669876", TEST_KEY, &url).unwrap(), mints)
}

fn repo(name: &str) -> Repo {
    Repo::parse(name).unwrap()
}

#[tokio::test]
async fn a_repo_token_is_reused_for_the_same_repo_until_five_minutes_before_it_expires() {
    let (app, mints) = fake_github().await;
    let tenport = repo("enojen/tenport");

    let first = app
        .repo_token(&tenport, datetime!(2026-11-18 10:00:00 UTC))
        .await
        .unwrap();
    let reused = app
        .repo_token(&tenport, datetime!(2026-11-18 10:54:59 UTC))
        .await
        .unwrap();
    let near_expiry = app
        .repo_token(&tenport, datetime!(2026-11-18 10:55:00 UTC))
        .await
        .unwrap();

    assert_eq!(first.token, "ghs_1");
    assert_eq!(reused.token, "ghs_1");
    assert_eq!(near_expiry.token, "ghs_2");
    assert_eq!(mints.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn another_repo_gets_its_own_token() {
    let (app, mints) = fake_github().await;
    let now = datetime!(2026-11-18 10:00:00 UTC);

    let tenport = app.repo_token(&repo("enojen/tenport"), now).await.unwrap();
    let tenbox = app.repo_token(&repo("enojen/tenbox"), now).await.unwrap();

    assert_eq!(tenport.token, "ghs_1");
    assert_eq!(tenbox.token, "ghs_2");
    assert_eq!(mints.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn a_rate_limited_answer_is_rate_limited_with_the_seconds_of_retry_after() {
    let (app, mints) = fake_github().await;
    let now = datetime!(2026-11-18 10:00:00 UTC);

    let error = app
        .repo_token(&repo("limited/tenport"), now)
        .await
        .unwrap_err();

    assert!(
        matches!(error, GithubError::RateLimited { retry_after: 42, ref url } if url.ends_with("/repos/limited/tenport/installation")),
        "{error:?}"
    );
    assert_eq!(mints.load(Ordering::SeqCst), 0);
}

fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
    pairs
        .iter()
        .map(|(name, value)| {
            (
                reqwest::header::HeaderName::from_static(name),
                reqwest::header::HeaderValue::from_static(value),
            )
        })
        .collect()
}

#[test]
fn retry_after_on_403_or_429_gives_its_seconds() {
    let now = datetime!(2026-11-18 10:00:00 UTC);
    let retry = headers(&[("retry-after", "60")]);

    assert_eq!(
        rate_limit_seconds(StatusCode::FORBIDDEN, &retry, now),
        Some(60)
    );
    assert_eq!(
        rate_limit_seconds(StatusCode::TOO_MANY_REQUESTS, &retry, now),
        Some(60)
    );
    assert_eq!(
        rate_limit_seconds(StatusCode::INTERNAL_SERVER_ERROR, &retry, now),
        None
    );
}

#[test]
fn no_remaining_requests_waits_until_the_reset_time() {
    let now = datetime!(2026-11-18 10:00:00 UTC);
    let reset = (now.unix_timestamp() + 90).to_string();
    let mut limited = headers(&[("x-ratelimit-remaining", "0")]);
    limited.insert(
        RATE_LIMIT_RESET,
        reqwest::header::HeaderValue::from_str(&reset).unwrap(),
    );

    assert_eq!(
        rate_limit_seconds(StatusCode::FORBIDDEN, &limited, now),
        Some(90)
    );
    assert_eq!(
        rate_limit_seconds(
            StatusCode::FORBIDDEN,
            &limited,
            now + time::Duration::minutes(5)
        ),
        Some(1)
    );
}

#[test]
fn a_403_without_rate_limit_headers_is_not_rate_limited() {
    let now = datetime!(2026-11-18 10:00:00 UTC);
    let remaining = headers(&[
        ("x-ratelimit-remaining", "12"),
        ("x-ratelimit-reset", "1795000000"),
    ]);

    assert_eq!(
        rate_limit_seconds(StatusCode::FORBIDDEN, &HeaderMap::new(), now),
        None
    );
    assert_eq!(
        rate_limit_seconds(StatusCode::FORBIDDEN, &remaining, now),
        None
    );
}
