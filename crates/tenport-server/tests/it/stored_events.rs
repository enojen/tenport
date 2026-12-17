use reqwest::StatusCode;
use serde_json::Value;
use tenport_server::accounts::Token;

use crate::client;
use crate::server::TestServer;

pub struct TaskScope<'a> {
    pub token: &'a Token,
    pub project: &'a str,
    pub task: &'a str,
}

pub async fn stored_events(server: &TestServer, scope: &TaskScope<'_>) -> Vec<Value> {
    let query = [("project", scope.project), ("limit", "100")];
    let response = client::list_task_events(server, scope.token, scope.task, &query).await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut events: Vec<Value> = response.json().await.unwrap();
    for event in &mut events {
        let body = event.as_object_mut().unwrap();
        body.remove("position");
        body.remove("id");
        body.remove("at");
    }
    events
}

pub async fn stored_events_of_type(
    server: &TestServer,
    scope: &TaskScope<'_>,
    kind: &str,
) -> Vec<Value> {
    let mut events = stored_events(server, scope).await;
    events.retain(|event| event["type"] == kind);
    events
}
