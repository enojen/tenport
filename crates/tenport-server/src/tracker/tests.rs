use time::OffsetDateTime;

use super::*;
use crate::accounts::{AddedUser, Role};
use crate::db;
use crate::events::{self, Actor, Event, EventId};
use crate::fixtures::{add_user, project_of};
use crate::tasks::{Reported, TaskClosed, TaskStarted, TasksEvent, record_events};

fn reported(event: TasksEvent) -> Reported {
    Reported {
        id: EventId::now(),
        at: OffsetDateTime::now_utc(),
        event,
    }
}

fn started(project: &ProjectId, task: &str) -> Reported {
    reported(TasksEvent::TaskStarted(TaskStarted {
        project: project.clone(),
        task: TaskId::parse(task).unwrap(),
        title: None,
        url: None,
        branch: None,
        base: None,
        runs_on: None,
    }))
}

fn closed(project: &ProjectId, task: &str) -> Reported {
    reported(TasksEvent::TaskClosed(TaskClosed {
        project: project.clone(),
        task: TaskId::parse(task).unwrap(),
    }))
}

#[test]
fn a_tracker_url_is_an_http_link() {
    assert!(TrackerUrl::parse("https://app.clickup.com/t/abc").is_ok());
    for bad in ["", "https://", "ftp://x", "https://a b", "app.clickup.com"] {
        assert_eq!(TrackerUrl::parse(bad), Err(TrackerUrlError), "{bad:?}");
    }
}

#[test]
fn a_clickup_date_is_milliseconds_since_1970() {
    let date = clickup::date_of_milliseconds("1764666000000").unwrap();
    assert_eq!(date.unix_timestamp(), 1_764_666_000);
    assert!(clickup::date_of_milliseconds("yesterday").is_err());
}

#[test]
fn a_github_tracker_takes_no_list_and_only_issue_states() {
    let parse = |body: serde_json::Value| serde_json::from_value::<TrackerSettings>(body);
    assert!(parse(serde_json::json!({ "kind": "github", "statuses": { "done": "CLOSED", "queued": "open" } })).is_ok());
    assert!(parse(serde_json::json!({ "kind": "github", "parent": "86c1abcde" })).is_err());
    assert!(
        parse(serde_json::json!({ "kind": "github", "statuses": { "in_progress": "doing" } }))
            .is_err()
    );
    assert!(
        parse(serde_json::json!({ "kind": "clickup", "statuses": { "in_progress": "doing" } }))
            .is_ok()
    );
}

#[test]
fn a_task_from_an_agent_has_the_agent_label_once() {
    let title = crate::name::Name::parse("Add").unwrap();
    let labels = vec![Label::parse("agent").unwrap()];
    let task = NewTrackerTask::new(title.clone(), String::new(), labels, true);
    assert_eq!(task.label_names(), vec!["agent"]);
    let task = NewTrackerTask::new(title, String::new(), vec![], false);
    assert!(task.labels.is_empty());
}

#[test]
fn a_label_has_1_to_50_characters() {
    assert_eq!(
        Label::parse(" needs, triage ").unwrap().as_str(),
        "needs, triage"
    );
    assert!(Label::parse(&"a".repeat(50)).is_ok());
    assert_eq!(Label::parse(&"a".repeat(51)), Err(LabelError));
    assert_eq!(Label::parse("  "), Err(LabelError));
}

async fn set_tracker(db: &Db, owner: &AddedUser, project: &ProjectId) {
    let tracker = serde_json::from_value(serde_json::json!({
        "kind": "clickup",
        "statuses": { "in_progress": "in progress", "done": "complete" }
    }))
    .unwrap();
    projects::write_tracker(db, &owner.user, project, tracker)
        .await
        .unwrap();
}

async fn waiting_changes(db: &Db) -> Vec<TrackerStatusChange> {
    store::list_tracker_status_changes(db).await.unwrap()
}

#[tokio::test]
async fn a_started_task_queues_its_tracker_status_with_the_event() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    set_tracker(&db, &owner, &project).await;
    let start = started(&project, "TEN-1");
    record_events(&db, &owner.user, vec![start.clone()])
        .await
        .unwrap();
    let waiting = waiting_changes(&db).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].status, TrackerTaskStatus::InProgress);
    assert_eq!(waiting[0].event, start.id);
}

#[tokio::test]
async fn a_later_event_overwrites_the_waiting_status() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    set_tracker(&db, &owner, &project).await;
    let start = started(&project, "TEN-1");
    let close = closed(&project, "TEN-1");
    record_events(&db, &owner.user, vec![start.clone(), close.clone()])
        .await
        .unwrap();
    let waiting = waiting_changes(&db).await;
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].status, TrackerTaskStatus::Done);
    assert_eq!(waiting[0].event, close.id);
    let answered_start = TrackerStatusChanged {
        project: project.clone(),
        task: TaskId::parse("TEN-1").unwrap(),
        event: start.id,
        status: TrackerTaskStatus::InProgress,
        result: "in progress".to_owned(),
    };
    events::append(
        &db,
        Actor::Server,
        Event::Tasks(TasksEvent::TrackerStatusChanged(answered_start)),
    )
    .await
    .unwrap();
    assert_eq!(store::count_tracker_status_changes(&db).await.unwrap(), 1);
}

#[tokio::test]
async fn a_project_without_a_tracker_queues_no_status() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(store::count_tracker_status_changes(&db).await.unwrap(), 0);
}

#[tokio::test]
async fn a_status_the_project_does_not_name_is_not_queued() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let tracker = serde_json::from_value(serde_json::json!({
        "kind": "github", "statuses": { "done": "closed" }
    }))
    .unwrap();
    projects::write_tracker(&db, &owner.user, &project, tracker)
        .await
        .unwrap();
    record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(store::count_tracker_status_changes(&db).await.unwrap(), 0);
}
