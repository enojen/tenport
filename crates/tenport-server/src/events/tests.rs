use serde_json::Value;

use super::*;
use crate::accounts::{AccountsEvent, OrganizationAdded, OrganizationId, Role};
use crate::name::Name;
use crate::{db, fixtures};

fn organization_added(name: &str) -> Event {
    Event::Accounts(AccountsEvent::OrganizationAdded(OrganizationAdded {
        id: OrganizationId::random(),
        name: Name::parse(name).unwrap(),
    }))
}

fn entry(event: Event) -> Entry {
    Entry {
        id: EventId::now(),
        at: OffsetDateTime::now_utc(),
        actor: Actor::Server,
        event,
    }
}

async fn events_in(db: &Db) -> i64 {
    store::count_events(db).await.unwrap()
}

#[tokio::test]
async fn writes_the_event_and_its_table_together() {
    let (db, _dir) = db::temp().await;
    let event = organization_added("Wegobi");
    let id = append(&db, Actor::Server, event.clone()).await.unwrap();
    let row = store::find_event_by_id(&db, &id.to_string())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.kind, "organization.added");
    assert_eq!(row.subject, event.subject());
    assert_eq!(row.actor, "server");
    assert!(fixtures::organization_exists(&db, "Wegobi").await);
}

#[tokio::test]
async fn the_body_names_its_own_type() {
    let event = organization_added("Wegobi");
    let body: Value = serde_json::to_value(&event).unwrap();
    assert_eq!(body["type"], event.kind());
    assert_eq!(serde_json::from_value::<Event>(body).unwrap(), event);
}

#[test]
fn an_unknown_type_is_refused() {
    let body = serde_json::json!({ "type": "organization.renamed", "id": "o-abcdef" });
    assert!(serde_json::from_value::<Event>(body).is_err());
}

#[tokio::test]
async fn the_same_event_twice_is_appended_once() {
    let (db, _dir) = db::temp().await;
    let entry = entry(organization_added("Wegobi"));
    assert_eq!(
        append_entries(&db, slice::from_ref(&entry)).await.unwrap()[0],
        Appended::New
    );
    assert_eq!(
        append_entries(&db, slice::from_ref(&entry)).await.unwrap()[0],
        Appended::Duplicate
    );
    assert_eq!(events_in(&db).await, 1);
}

#[tokio::test]
async fn the_same_id_with_other_content_is_a_conflict() {
    let (db, _dir) = db::temp().await;
    let first = entry(organization_added("Wegobi"));
    append_entries(&db, slice::from_ref(&first)).await.unwrap();
    let second = Entry {
        event: organization_added("Other"),
        ..first.clone()
    };
    let error = append_entries(&db, slice::from_ref(&second))
        .await
        .unwrap_err();
    assert!(
        matches!(error, EventsError::Conflict { id } if id == first.id),
        "{error}"
    );
    assert!(!fixtures::organization_exists(&db, "Other").await);
}

#[tokio::test]
async fn a_failed_table_write_leaves_no_event() {
    let (db, _dir) = db::temp().await;
    append(&db, Actor::Server, organization_added("Wegobi"))
        .await
        .unwrap();
    let error = append(&db, Actor::Server, organization_added("Wegobi"))
        .await
        .unwrap_err();
    assert!(error.violates_unique("organizations.name"), "{error}");
    assert_eq!(events_in(&db).await, 1);
}

#[test]
fn ids_follow_the_time_they_were_made() {
    let first = EventId::now();
    let second = EventId::now();
    assert!(first < second);
}

#[tokio::test]
async fn a_batch_is_written_whole_or_not_at_all() {
    let (db, _dir) = db::temp().await;
    let error = append_all(
        &db,
        Actor::Server,
        vec![organization_added("Wegobi"), organization_added("Wegobi")],
    )
    .await
    .unwrap_err();
    assert!(error.violates_unique("organizations.name"), "{error}");
    assert_eq!(events_in(&db).await, 0);
    assert!(!fixtures::organization_exists(&db, "Wegobi").await);
}

async fn positions_of(db: &Db, subject: &str) -> Vec<i64> {
    store::list_positions_of_subject(db, subject).await.unwrap()
}

#[tokio::test]
async fn each_subject_numbers_its_own_events_from_one() {
    let (db, _dir) = db::temp().await;
    let first = fixtures::add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let second = fixtures::add_user(&db, "Wegobi", "veli", Role::Member).await;
    let organization = format!("organization:{}", first.organization);
    assert_eq!(positions_of(&db, &organization).await, [1]);
    assert_eq!(
        positions_of(&db, &format!("user:{}", first.user)).await,
        [1, 2, 3]
    );
    assert_eq!(
        positions_of(&db, &format!("user:{}", second.user)).await,
        [1, 2, 3]
    );
}

#[tokio::test]
async fn a_duplicate_takes_no_position() {
    let (db, _dir) = db::temp().await;
    let first = entry(organization_added("Wegobi"));
    append_entries(&db, slice::from_ref(&first)).await.unwrap();
    append_entries(&db, slice::from_ref(&first)).await.unwrap();
    let subject = first.event.subject();
    assert_eq!(positions_of(&db, &subject).await, [1]);
}

#[tokio::test]
async fn a_position_taken_twice_is_told_apart_from_other_unique_errors() {
    let (db, _dir) = db::temp().await;
    let insert = "insert into events (id, type, subject, actor, at, body, position)
                  values (?, 'x', 'task:p/TEN-1', 'server', '', '{}', 1)";
    sqlx::query(insert).bind("a").execute(&db).await.unwrap();
    let error = sqlx::query(insert)
        .bind("b")
        .execute(&db)
        .await
        .unwrap_err();
    let error = EventsError::Database(error);
    assert!(error.takes_a_taken_position(), "{error}");
    assert!(!error.violates_unique("organizations.name"), "{error}");
}

#[test]
fn an_actor_reads_back_as_it_was_written() {
    let run = crate::runs::RunName::parse("task-ten-301-1207-101500").unwrap();
    let actors = [
        Actor::Server,
        Actor::User(crate::accounts::UserId::random()),
        Actor::Run(run),
    ];
    for actor in actors {
        assert_eq!(Actor::parse(&actor.to_string()), Ok(actor));
    }
    assert_eq!(Actor::parse("run:"), Err(ActorError));
    assert_eq!(Actor::parse("nobody"), Err(ActorError));
}

#[tokio::test]
async fn the_whole_log_is_read_in_the_order_it_was_stored() {
    let (db, _dir) = db::temp().await;
    assert!(list_all(&db).await.unwrap().is_empty());
    let first = fixtures::add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    fixtures::add_user(&db, "Other", "veli", Role::Member).await;
    let all = list_all(&db).await.unwrap();
    assert_eq!(all.len() as i64, events_in(&db).await);
    let organization = OrganizationId::parse(&first.organization.to_string()).unwrap();
    assert!(matches!(
        &all[0].event,
        Event::Accounts(AccountsEvent::OrganizationAdded(added)) if added.id == organization
    ));
    let ids: Vec<EventId> = all.iter().map(|entry| entry.id).collect();
    let mut sorted = ids.clone();
    sorted.sort();
    assert_eq!(ids, sorted);
}
