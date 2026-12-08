use std::io;
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::http::Request;

use super::request_span;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn log_inside_the_span_of(request: &Request<Body>) -> String {
    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_env_filter("info")
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, || {
        let span = request_span(request);
        let _entered = span.enter();
        tracing::warn!("inside the request");
    });
    String::from_utf8(captured.0.lock().unwrap().clone()).unwrap()
}

#[test]
fn a_log_line_of_a_request_carries_its_request_id() {
    let request = Request::builder()
        .uri("/projects")
        .header("x-request-id", "0193-a1")
        .body(Body::empty())
        .unwrap();

    let logs = log_inside_the_span_of(&request);

    let line: serde_json::Value = serde_json::from_str(logs.trim()).unwrap();
    assert_eq!(line["span"]["request_id"], "0193-a1", "{logs}");
    assert_eq!(line["span"]["uri"], "/projects", "{logs}");
}

#[test]
fn a_request_without_a_request_id_logs_none() {
    let request = Request::builder().uri("/me").body(Body::empty()).unwrap();

    let logs = log_inside_the_span_of(&request);

    let line: serde_json::Value = serde_json::from_str(logs.trim()).unwrap();
    assert!(line["span"].get("request_id").is_none(), "{logs}");
}
