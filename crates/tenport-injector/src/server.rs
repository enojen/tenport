use std::collections::HashMap;
use std::time::{Duration, Instant};

use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::client::conn::http1;
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HOST};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio::time::timeout;

const CACHE_FOR: Duration = Duration::from_secs(60);
const TIMEOUT: Duration = Duration::from_secs(10);
const RETRY_EVERY: Duration = Duration::from_secs(1);
const RETRY_FOR: Duration = Duration::from_secs(30);

struct AskError {
    retryable: bool,
    message: String,
}

impl AskError {
    fn retryable(message: String) -> AskError {
        AskError {
            retryable: true,
            message,
        }
    }

    fn final_(message: String) -> AskError {
        AskError {
            retryable: false,
            message,
        }
    }
}

pub struct TenboxServer {
    authority: String,
    path: String,
    token: String,
    retry_every: Duration,
    retry_for: Duration,
    cache: Mutex<HashMap<(String, String), (String, Instant)>>,
}

impl TenboxServer {
    pub fn new(url: &str, token: &str) -> Result<TenboxServer, String> {
        TenboxServer::with_retry_times(url, token, RETRY_EVERY, RETRY_FOR)
    }

    pub fn with_retry_times(
        url: &str,
        token: &str,
        retry_every: Duration,
        retry_for: Duration,
    ) -> Result<TenboxServer, String> {
        let rest = url
            .strip_prefix("http://")
            .ok_or_else(|| format!("--server {url}: not http://host:port/path"))?;
        let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
        Ok(TenboxServer {
            authority: authority.to_string(),
            path: format!("/{path}"),
            token: token.trim().to_string(),
            retry_every,
            retry_for,
            cache: Mutex::new(HashMap::new()),
        })
    }

    pub async fn value(&self, placeholder: &str, host: &str) -> Result<String, String> {
        let key = (placeholder.to_string(), host.to_string());
        if let Some((value, at)) = self.cache.lock().await.get(&key)
            && at.elapsed() < CACHE_FOR
        {
            return Ok(value.clone());
        }
        let value = self.ask_with_retry(placeholder, host).await?;
        self.cache
            .lock()
            .await
            .insert(key, (value.clone(), Instant::now()));
        Ok(value)
    }

    async fn ask_with_retry(&self, placeholder: &str, host: &str) -> Result<String, String> {
        let started = Instant::now();
        loop {
            let error = match timeout(TIMEOUT, self.ask(placeholder, host)).await {
                Ok(Ok(value)) => return Ok(value),
                Ok(Err(error)) => error,
                Err(_) => AskError::final_("Tenport did not answer in time".to_string()),
            };
            if !error.retryable || started.elapsed() >= self.retry_for {
                return Err(error.message);
            }
            tokio::time::sleep(self.retry_every).await;
        }
    }

    async fn ask(&self, placeholder: &str, host: &str) -> Result<String, AskError> {
        let down = |e: &dyn std::fmt::Display| AskError::retryable(format!("Tenport: {e}"));
        let stream = TcpStream::connect(&self.authority)
            .await
            .map_err(|e| down(&e))?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(stream))
            .await
            .map_err(|e| down(&e))?;
        tokio::spawn(connection);
        let body = json!({ "placeholder": placeholder, "host": host }).to_string();
        let request = Request::post(&self.path)
            .header(HOST, &self.authority)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(CONTENT_TYPE, "application/json")
            .body(Full::new(Bytes::from(body)))
            .map_err(|e| AskError::final_(format!("Tenport: {e}")))?;
        let response = sender.send_request(request).await.map_err(|e| down(&e))?;
        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .map_err(|e| down(&e))?
            .to_bytes();
        if status != StatusCode::OK {
            let message = format!("Tenport answered {status} for {host}");
            let restarting =
                status == StatusCode::BAD_GATEWAY || status == StatusCode::SERVICE_UNAVAILABLE;
            return Err(AskError {
                retryable: restarting,
                message,
            });
        }
        let answer: Value = serde_json::from_slice(&bytes)
            .map_err(|e| AskError::final_(format!("Tenport: {e}")))?;
        answer
            .get("value")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| AskError::final_("Tenport: no value in the answer".to_string()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct Fake {
        url: String,
        requests: Arc<std::sync::Mutex<Vec<String>>>,
        calls: Arc<AtomicUsize>,
    }

    async fn fake(status: &'static str, body: &'static str) -> Fake {
        fake_sequence(vec![(status, body)]).await
    }

    async fn fake_sequence(answers: Vec<(&'static str, &'static str)>) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/run-credentials", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let calls = Arc::new(AtomicUsize::new(0));
        let (seen, count) = (Arc::clone(&requests), Arc::clone(&calls));
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let turn = count.fetch_add(1, Ordering::SeqCst);
                let (status, body) = answers[turn.min(answers.len() - 1)];
                let mut buf = vec![0u8; 8192];
                let mut read = 0;
                loop {
                    let n = stream.read(&mut buf[read..]).await.unwrap();
                    read += n;
                    let text = String::from_utf8_lossy(&buf[..read]).to_string();
                    if n == 0 || text.ends_with('}') {
                        seen.lock().unwrap().push(text);
                        break;
                    }
                }
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        Fake {
            url,
            requests,
            calls,
        }
    }

    #[tokio::test]
    async fn the_value_comes_from_the_server_with_the_injector_token() {
        let fake = fake("200 OK", r#"{"value":"ghs_real"}"#).await;
        let server = TenboxServer::new(&fake.url, "inj-token\n").unwrap();
        let value = server.value("tbxph_abc", "api.github.com").await;
        assert_eq!(value, Ok("ghs_real".to_string()));
        let request = fake.requests.lock().unwrap()[0].clone();
        assert!(request.starts_with("POST /run-credentials HTTP/1.1\r\n"));
        assert!(request.contains("authorization: Bearer inj-token\r\n"));
        assert!(request.ends_with(r#"{"host":"api.github.com","placeholder":"tbxph_abc"}"#));
    }

    #[tokio::test]
    async fn a_value_is_asked_once_a_minute() {
        let fake = fake("200 OK", r#"{"value":"ghs_real"}"#).await;
        let server = TenboxServer::new(&fake.url, "t").unwrap();
        for _ in 0..3 {
            assert!(server.value("tbxph_abc", "github.com").await.is_ok());
        }
        assert!(server.value("tbxph_abc", "api.github.com").await.is_ok());
        assert_eq!(fake.calls.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn an_unknown_placeholder_is_an_error() {
        let fake = fake("404 Not Found", r#"{"title":"no such run"}"#).await;
        let server = TenboxServer::new(&fake.url, "t").unwrap();
        let value = server.value("tbxph_abc", "github.com").await;
        assert!(value.unwrap_err().contains("404"));
    }

    #[tokio::test]
    async fn a_server_that_is_down_is_an_error() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/run-credentials", listener.local_addr().unwrap());
        drop(listener);
        let server = quick(&url);
        assert!(server.value("tbxph_abc", "github.com").await.is_err());
    }

    fn quick(url: &str) -> TenboxServer {
        TenboxServer::with_retry_times(
            url,
            "t",
            Duration::from_millis(20),
            Duration::from_millis(300),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn a_503_while_tenport_restarts_is_retried() {
        let fake = fake_sequence(vec![
            ("503 Service Unavailable", "{}"),
            ("502 Bad Gateway", "{}"),
            ("200 OK", r#"{"value":"ghs_real"}"#),
        ])
        .await;
        let value = quick(&fake.url).value("tbxph_abc", "github.com").await;
        assert_eq!(value, Ok("ghs_real".to_string()));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 3);
    }

    #[tokio::test]
    async fn a_503_for_good_fails_after_the_retry_time() {
        let fake = fake("503 Service Unavailable", "{}").await;
        let started = Instant::now();
        let value = quick(&fake.url).value("tbxph_abc", "github.com").await;
        assert!(value.unwrap_err().contains("503"));
        assert!(started.elapsed() >= Duration::from_millis(300));
        assert!(fake.calls.load(Ordering::SeqCst) > 2);
    }

    #[tokio::test]
    async fn a_connection_error_is_retried_until_tenport_is_back() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let url = format!("http://{address}/run-credentials");
        let server = quick(&url);
        let asking = tokio::spawn(async move { server.value("tbxph_abc", "github.com").await });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let listener = TcpListener::bind(address).await.unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let _ = stream.read(&mut buf).await.unwrap();
            let body = r#"{"value":"ghs_real"}"#;
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(answer.as_bytes()).await.unwrap();
        });
        assert_eq!(asking.await.unwrap(), Ok("ghs_real".to_string()));
    }

    #[tokio::test]
    async fn a_401_is_not_retried() {
        let fake = fake("401 Unauthorized", "{}").await;
        let value = quick(&fake.url).value("tbxph_abc", "github.com").await;
        assert!(value.unwrap_err().contains("401"));
        assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn the_error_names_tenport() {
        let fake = fake("404 Not Found", "{}").await;
        let value = quick(&fake.url).value("tbxph_abc", "github.com").await;
        assert_eq!(
            value,
            Err("Tenport answered 404 Not Found for github.com".to_string())
        );
    }

    #[test]
    fn only_a_plain_http_url_is_taken() {
        assert!(TenboxServer::new("https://server/run-credentials", "t").is_err());
    }
}
