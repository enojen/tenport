use std::collections::BTreeSet;

use reqwest::{Response, StatusCode};
use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use tenport_server::cluster::FakeCluster;
use tenport_server::http::Limits;
use uuid::Uuid;

use crate::client;
use crate::pull_requests::{HEAD, task_with_checks, wanted};
use crate::runs::{build, organization_of};
use crate::server::TestServer;

const LANE: &str = "thin-tenbox";
const AT: &str = "2026-12-16T10:00:00Z";
const CLICKUP_TASK: &str = "86c1abcde";
const LOGIN: &str = r#"{"claudeAiOauth":{"accessToken":"not-a-real-token"}}"#;

const WITHOUT_ORGANIZATION: [(&str, &str); 11] = [
    ("GET /health", "answers for the server, with no user"),
    ("GET /me", "answers with the memberships of the caller only"),
    (
        "POST /agents",
        "adds an agent to the caller; an agent belongs to a user, not to an organization",
    ),
    (
        "POST /github/webhook",
        "is signed by GitHub and has no user",
    ),
    (
        "POST /run-credentials",
        "is called with the token of an injector, not of a user",
    ),
    (
        "PUT /try/github/branches/{branch}",
        "only in try mode: sets the fake GitHub, which holds no data of an organization",
    ),
    (
        "POST /try/github/pulls/{number}/merge",
        "only in try mode: sets the fake GitHub, which holds no data of an organization",
    ),
    (
        "GET /try/requests",
        "only in try mode: lists what the fakes received, which holds no data of an organization",
    ),
    (
        "GET /try/jobs/{name}",
        "only in try mode: shows a job of the fake cluster, which holds no data of an organization",
    ),
    (
        "POST /try/jobs/{name}",
        "only in try mode: ends a job of the fake cluster, which holds no data of an organization",
    ),
    (
        "POST /try/tick",
        "only in try mode: runs the steps of the server, for no organization",
    ),
];

#[derive(Debug, PartialEq)]
enum Expect {
    Refused,
    ListsNothing,
}

struct Answer {
    response: Response,
    expect: Expect,
}

fn refused(response: Response) -> Option<Answer> {
    Some(Answer {
        response,
        expect: Expect::Refused,
    })
}

fn lists_nothing(response: Response) -> Option<Answer> {
    Some(Answer {
        response,
        expect: Expect::ListsNothing,
    })
}

struct World {
    server: TestServer,
    owner: Token,
    stranger: Token,
    organization: String,
    project: String,
    run: String,
    report: String,
    agent: String,
    pull_request: String,
}

fn event(kind: &str, fields: Value) -> Value {
    let mut event = json!({ "id": Uuid::now_v7().to_string(), "at": AT, "type": kind });
    event
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    event
}

async fn record_ok(server: &TestServer, token: &Token, events: Vec<Value>) {
    let response = client::record_events(server, token, &json!(events)).await;
    assert_eq!(response.status(), StatusCode::OK);
}

async fn json_of(response: Response) -> Value {
    response.json().await.unwrap()
}

impl World {
    async fn start() -> Self {
        let limits = Limits {
            requests_per_second: 100_000,
            request_burst: 100_000,
            ..Limits::default()
        };
        let server = TestServer::start_with(FakeCluster::default(), limits).await;
        let owner = server
            .add_user_with_agent("Wegobi", "enojen", Role::Admin)
            .await;
        let stranger = server.add_user("Other", "veli", Role::Admin).await;
        let project = task_with_checks(&server, &owner, None).await;
        let organization = organization_of(&server, &owner).await;
        let tracker = json!({
            "kind": "clickup",
            "statuses": { "queued": "to do", "in_progress": "in progress", "done": "complete" },
            "list": "901234567",
            "parent": null
        });
        client::write_tracker(&server, &owner, &project, &tracker).await;
        client::write_secret(
            &server,
            &owner,
            &project,
            "tracker_api_key",
            &json!({ "value": "pk_not_a_real_key" }),
        )
        .await;
        server.clickup.add_list("901234567", &["to do"]);
        let task = json!({
            "id": CLICKUP_TASK,
            "name": "Add the tracker",
            "markdown_description": null,
            "url": "https://app.clickup.com/t/86c1abcde",
            "status": { "status": "to do" },
            "list": { "id": "901234567" }
        });
        server.clickup.add_task(CLICKUP_TASK, task, vec![]);
        let lane = |kind: &str, fields: Value| {
            let mut fields = fields;
            let object = fields.as_object_mut().unwrap();
            object.insert("organization".to_owned(), json!(organization));
            object.insert("lane".to_owned(), json!(LANE));
            event(kind, fields)
        };
        let lane_events = vec![
            lane("lane.opened", json!({ "goal": "Tenbox gets thin" })),
            lane(
                "lane.phase_planned",
                json!({ "phase": 1, "name": "Phase 1", "done_when": "The tests pass" }),
            ),
        ];
        record_ok(&server, &owner, lane_events).await;
        let run: Value = json_of(client::start_run(&server, &owner, &build(&project)).await).await;
        let report = new_report(&project);
        let report = json_of(client::file_report(&server, &owner, &report).await).await;
        let opened = client::open_pull_request(&server, &owner, &wanted(&project, false)).await;
        assert_eq!(opened.status(), StatusCode::CREATED);
        let pull_request = json_of(opened).await["number"].to_string();
        let found =
            client::find_pull_request(&server, &owner, &pull_request, &[("project", &project)])
                .await;
        assert_eq!(found.status(), StatusCode::OK);
        let agents = json_of(client::list_agents(&server, &owner).await).await;
        Self {
            run: run["name"].as_str().unwrap().to_owned(),
            report: report["id"].as_str().unwrap().to_owned(),
            pull_request,
            agent: agents[0]["id"].as_str().unwrap().to_owned(),
            server,
            owner,
            stranger,
            organization,
            project,
        }
    }

    fn query(&self) -> [(&str, &str); 1] {
        [("project", &self.project)]
    }

    async fn snapshot(&self) -> Value {
        let (server, owner, project) = (&self.server, &self.owner, &self.project);
        let task_query = [("project", &project[..]), ("task", "TEN-301")];
        let lane_query = [("organization", &self.organization[..])];
        json!({
            "projects": json_of(client::list_projects(server, owner, &[]).await).await,
            "secrets": json_of(client::list_secrets(server, owner, project).await).await,
            "tracker": json_of(client::find_tracker(server, owner, project).await).await,
            "task events": json_of(
                client::list_task_events(server, owner, "TEN-301", &self.query()).await
            ).await,
            "lane": json_of(client::read_lane(server, owner, LANE, &lane_query).await).await,
            "lane events": json_of(
                client::list_lane_events(server, owner, LANE, &lane_query).await
            ).await,
            "lanes": json_of(client::list_lanes(server, owner, &lane_query).await).await,
            "runs": json_of(client::list_runs(server, owner, &task_query).await).await,
            "reports": json_of(client::list_reports(server, owner, &[]).await).await,
            "pull requests": json_of(
                client::list_pull_requests(server, owner, &task_query).await
            ).await,
            "agents": json_of(client::list_agents(server, owner).await).await,
            "jobs": server.cluster.jobs().len(),
            "pull writes": server.github.pull_writes(),
            "issues": server.github.created_issues(),
            "clickup created": server.clickup.created(),
            "clickup statuses": server.clickup.status_changes(),
        })
    }

    async fn call(&self, operation: &str) -> Option<Answer> {
        let (server, token) = (&self.server, &self.stranger);
        let project = &self.project[..];
        let organization = &self.organization[..];
        let own_project = [("project", project)];
        let of_organization = [("organization", organization)];
        match operation {
            "GET /agents" => lists_nothing(client::list_agents(server, token).await),
            "PUT /agents/login" => {
                let body = json!({ "agent_name": "personal", "value": LOGIN });
                refused(client::write_login_by_name(server, token, &body).await)
            }
            "PUT /agents/{agent}/login" => {
                let body = json!({ "value": LOGIN });
                refused(client::write_login(server, token, &self.agent, &body).await)
            }
            "POST /events" => {
                let started = event(
                    "task.started",
                    json!({ "project": project, "task": "TEN-2" }),
                );
                refused(client::record_events(server, token, &json!([started])).await)
            }
            "GET /lanes" => refused(client::list_lanes(server, token, &of_organization).await),
            "GET /lanes/{lane}" => {
                refused(client::read_lane(server, token, LANE, &of_organization).await)
            }
            "GET /lanes/{lane}/events" => {
                refused(client::list_lane_events(server, token, LANE, &of_organization).await)
            }
            "POST /lanes/{lane}/phases" => {
                let body = json!({
                    "organization": organization,
                    "name": "Phase 2",
                    "done_when": "The tests pass"
                });
                refused(client::plan_phase(server, token, LANE, &body).await)
            }
            "POST /lanes/{lane}/task-orders" => {
                let body = json!({
                    "organization": organization,
                    "project_name": "Tenport",
                    "task": "TEN-302",
                    "on_project_name": "Tenport",
                    "on_task": "TEN-301"
                });
                refused(client::order_lane_tasks(server, token, LANE, &body).await)
            }
            "POST /lanes/{lane}/tasks" => {
                let body = json!({
                    "organization": organization,
                    "phase": 1,
                    "project_name": "Tenport",
                    "task": "TEN-301"
                });
                refused(client::add_lane_task(server, token, LANE, &body).await)
            }
            "GET /projects" => lists_nothing(client::list_projects(server, token, &[]).await),
            "POST /projects" => {
                let body = json!({
                    "organization": organization,
                    "name": "Stolen",
                    "repo": "enojen/stolen"
                });
                refused(client::add_project(server, token, &body).await)
            }
            "GET /projects/{project}/secrets" => {
                refused(client::list_secrets(server, token, project).await)
            }
            "PUT /projects/{project}/secrets/{name}" => {
                let body = json!({ "value": "https://ntfy.sh/x" });
                refused(client::write_secret(server, token, project, "ntfy_url", &body).await)
            }
            "DELETE /projects/{project}/secrets/{name}" => {
                refused(client::delete_secret(server, token, project, "tracker_api_key").await)
            }
            "GET /projects/{project}/tracker" => {
                refused(client::find_tracker(server, token, project).await)
            }
            "PUT /projects/{project}/tracker" => {
                let body = json!({ "kind": "github", "statuses": { "done": "closed" } });
                refused(client::write_tracker(server, token, project, &body).await)
            }
            "DELETE /projects/{project}/tracker" => {
                refused(client::delete_tracker(server, token, project).await)
            }
            "GET /pull-requests" => {
                let query = [("project", project), ("task", "TEN-301")];
                refused(client::list_pull_requests(server, token, &query).await)
            }
            "POST /pull-requests" => {
                refused(client::open_pull_request(server, token, &wanted(project, false)).await)
            }
            "GET /pull-requests/{number}" => refused(
                client::find_pull_request(server, token, &self.pull_request, &own_project).await,
            ),
            "GET /reports" => lists_nothing(client::list_reports(server, token, &[]).await),
            "POST /reports" => {
                refused(client::file_report(server, token, &new_report(project)).await)
            }
            "GET /reports/{report}" => {
                refused(client::read_report(server, token, &self.report).await)
            }
            "POST /reports/{report}/dismiss" => {
                let body = json!({ "reason": "The evidence shows a network error" });
                refused(client::dismiss_report(server, token, &self.report, &body).await)
            }
            "POST /reports/{report}/issue" => {
                refused(client::open_issue(server, token, &self.report).await)
            }
            "GET /runs" => {
                let query = [("project", project), ("task", "TEN-301")];
                refused(client::list_runs(server, token, &query).await)
            }
            "POST /runs" => refused(client::start_run(server, token, &build(project)).await),
            "GET /runs/{name}" => refused(client::find_run(server, token, &self.run).await),
            "DELETE /runs/{name}" => refused(client::stop_run(server, token, &self.run).await),
            "GET /runs/{name}/log" => {
                refused(client::read_log(server, token, &self.run, &[]).await)
            }
            "POST /tasks" => {
                let body = json!({ "title": "Stolen", "description": "Why" });
                refused(client::create_task(server, token, &own_project, &body).await)
            }
            "GET /tasks/{task}" => {
                refused(client::read_task(server, token, CLICKUP_TASK, &own_project).await)
            }
            "DELETE /tasks/{task}" => {
                refused(client::delete_task(server, token, "TEN-301", &own_project).await)
            }
            "GET /tasks/{task}/events" => {
                refused(client::list_task_events(server, token, "TEN-301", &own_project).await)
            }
            "POST /tasks/{task}/gate" => {
                let body = json!({ "head": HEAD, "clean": true, "full_checks": true });
                refused(client::pass_gate(server, token, "TEN-301", &own_project, &body).await)
            }
            "POST /tasks/{task}/next" => {
                refused(client::start_next_step(server, token, "TEN-301", &own_project).await)
            }
            "GET /tasks/{task}/state" => {
                let query = [
                    ("project", project),
                    ("head", HEAD),
                    ("clean", "true"),
                    ("full_checks", "true"),
                ];
                refused(client::fold_task(server, token, "TEN-301", &query).await)
            }
            _ => None,
        }
    }
}

fn new_report(project: &str) -> Value {
    json!({
        "title": "tenbox check loses the output of a failed check",
        "why": "The agent cannot see why a check failed.",
        "what": "Keep the output of a failed check.",
        "done": "tenbox check shows the output.",
        "evidence": "$ tenbox check\nfailed: exit 1, no output",
        "labels": ["cli"],
        "repository": "tenbox",
        "project": project,
        "task": "TEN-301",
        "from_agent": true
    })
}

fn operations_of_openapi_json() -> BTreeSet<String> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/openapi.json");
    let api: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let mut operations = BTreeSet::new();
    for (path, item) in api["paths"].as_object().unwrap() {
        for method in item.as_object().unwrap().keys() {
            operations.insert(format!("{} {path}", method.to_uppercase()));
        }
    }
    operations
}

fn operations_without_an_organization() -> BTreeSet<String> {
    WITHOUT_ORGANIZATION
        .iter()
        .map(|(operation, _)| (*operation).to_owned())
        .collect()
}

fn changed_parts(before: &Value, after: &Value) -> Vec<String> {
    let parts = before.as_object().unwrap();
    let same = |(name, part): &(&String, &Value)| after[name.as_str()] != **part;
    parts
        .iter()
        .filter(same)
        .map(|(name, _)| name.clone())
        .collect()
}

async fn nothing_of_the_first_organization(response: Response) -> bool {
    let body: Value = response.json().await.unwrap();
    body.as_array().is_some_and(Vec::is_empty)
}

#[tokio::test]
async fn every_operation_refuses_a_user_of_another_organization() {
    let world = World::start().await;
    let without = operations_without_an_organization();
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    for operation in operations_of_openapi_json() {
        if without.contains(&operation) {
            continue;
        }
        let before = world.snapshot().await;
        let Some(answer) = world.call(&operation).await else {
            missing.push(operation);
            continue;
        };
        let status = answer.response.status();
        let held = match answer.expect {
            Expect::Refused => [StatusCode::FORBIDDEN, StatusCode::NOT_FOUND].contains(&status),
            Expect::ListsNothing => {
                status == StatusCode::OK && nothing_of_the_first_organization(answer.response).await
            }
        };
        let after = world.snapshot().await;
        if !held || after != before {
            let changed = changed_parts(&before, &after);
            failed.push(format!(
                "{operation} (status {status}, changed {changed:?})"
            ));
        }
    }
    assert!(
        missing.is_empty(),
        "no case for a user of another organization, and not in WITHOUT_ORGANIZATION: {missing:?}"
    );
    assert!(
        failed.is_empty(),
        "a user of another organization is not refused, or a call changed something: {failed:?}"
    );
}

#[tokio::test]
async fn the_operations_without_an_organization_are_all_in_openapi_json() {
    let operations = operations_of_openapi_json();
    let unknown: Vec<_> = operations_without_an_organization()
        .into_iter()
        .filter(|operation| !operations.contains(operation))
        .collect();
    assert!(unknown.is_empty(), "not in openapi.json: {unknown:?}");
}
