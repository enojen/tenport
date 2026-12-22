use serde_json::{Value, json};
use tenport_server::accounts::{Role, Token};
use uuid::Uuid;

use crate::client;
use crate::query_record::{self, WholeTableRead};
use crate::server::TestServer;

const LANE: &str = "thin-tenbox";

async fn organization_of(server: &TestServer, token: &Token) -> String {
    let me: Value = reqwest::Client::new()
        .get(server.url("/me"))
        .bearer_auth(token.expose())
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    me["organizations"][0]["id"].as_str().unwrap().to_owned()
}

fn lane_event(organization: &str, kind: &str, fields: Value) -> Value {
    let mut event = json!({
        "id": Uuid::now_v7().to_string(),
        "at": "2026-12-08T10:00:00Z",
        "type": kind,
        "organization": organization,
        "lane": LANE,
    });
    event
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    event
}

fn four_lane_events(organization: &str) -> Value {
    let planned = |phase: i64| {
        lane_event(
            organization,
            "lane.phase_planned",
            json!({ "phase": phase, "name": format!("Phase {phase}"), "done_when": "The tests pass" }),
        )
    };
    json!([
        lane_event(
            organization,
            "lane.opened",
            json!({ "goal": "Tenbox gets thin" })
        ),
        planned(1),
        planned(2),
        planned(3),
    ])
}

const LANE_READ: &str = "from lanes where organization_id = ? and id = ?";
const PHASE_INSERT: &str = "insert into lane_phases";

async fn admin_of_organization(server: &TestServer) -> (Token, String) {
    let token = server.add_user("acme", "ada", Role::Admin).await;
    let organization = organization_of(server, &token).await;
    (token, organization)
}

#[tokio::test]
async fn the_record_names_the_statement_that_ran_more_than_once_with_its_count() {
    let server = TestServer::start().await;
    let (token, organization) = admin_of_organization(&server).await;
    let body = four_lane_events(&organization);
    let (response, record) =
        client::record_queries(&server, client::record_events(&server, &token, &body)).await;
    assert_eq!(response.status(), 200);
    let repeated_phase_inserts: Vec<_> = record
        .repeats()
        .into_iter()
        .filter(|repeat| repeat.statement.contains(PHASE_INSERT))
        .collect();
    assert_eq!(repeated_phase_inserts.len(), 1, "{record}");
    assert_eq!(repeated_phase_inserts[0].count, 3, "{record}");
    assert_eq!(record.count_of(PHASE_INSERT), 3, "{record}");
}

#[tokio::test]
async fn the_record_holds_the_statements_of_its_call_and_none_of_another_call_at_the_same_time() {
    let server = TestServer::start().await;
    let (token, organization) = admin_of_organization(&server).await;
    let query = [("organization", organization.as_str())];
    let body = four_lane_events(&organization);
    let ((_, events_record), (_, lane_record)) = tokio::join!(
        client::record_queries(&server, client::record_events(&server, &token, &body)),
        client::record_queries(
            &server,
            client::read_lane(&server, &token, "other-lane", &query)
        ),
    );
    assert_eq!(
        events_record.count_of("insert into events"),
        4,
        "{events_record}"
    );
    assert_eq!(
        events_record.count_of("from lane_tasks"),
        0,
        "{events_record}"
    );
    assert_eq!(lane_record.count_of("insert into"), 0, "{lane_record}");
    assert_eq!(lane_record.count_of(LANE_READ), 1, "{lane_record}");
}

#[tokio::test]
async fn the_record_holds_the_statements_of_the_call_and_not_those_of_the_setup() {
    let server = TestServer::start().await;
    let (token, organization) = admin_of_organization(&server).await;
    let query = [("organization", organization.as_str())];
    let (_, record) =
        client::record_queries(&server, client::read_lane(&server, &token, LANE, &query)).await;
    assert_eq!(record.count_of("insert into"), 0, "{record}");
    assert_eq!(record.count_of("from tokens"), 1, "{record}");
}

#[tokio::test]
async fn the_record_names_the_table_of_a_statement_that_reads_the_whole_table() {
    let server = TestServer::start().await;
    let statements = [
        "select id from events where type = 'lane.opened'".to_owned(),
        "select id from events where subject = ?".to_owned(),
    ];
    let reads = query_record::whole_table_reads_of(&server.db, &statements).await;
    let expected = WholeTableRead {
        statement: statements[0].clone(),
        table: "events".to_owned(),
    };
    assert_eq!(reads, [expected]);
}

#[tokio::test]
async fn a_call_that_uses_indexes_has_no_whole_table_read_in_its_record() {
    let server = TestServer::start().await;
    let (token, organization) = admin_of_organization(&server).await;
    let query = [("organization", organization.as_str())];
    let (_, record) =
        client::record_queries(&server, client::read_lane(&server, &token, LANE, &query)).await;
    assert_eq!(record.whole_table_reads(), [], "{record}");
}
