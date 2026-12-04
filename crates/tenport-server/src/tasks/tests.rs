use super::model::{CheckFinished, CheckTier, CommitSha, CommitShaError, NoteAdded};
use super::*;
use crate::accounts::Role;
use crate::db;
use crate::fixtures::{add_user, project_of};
use crate::name::Name;
use crate::tracker::TrackerUrl;

fn started(project: &ProjectId, task: &str) -> Reported {
    reported(TasksEvent::TaskStarted(TaskStarted {
        project: project.clone(),
        task: TaskId::parse(task).unwrap(),
        title: Some(Name::parse("Add projects").unwrap()),
        url: Some(TrackerUrl::parse("https://github.com/enojen/tenport/issues/7").unwrap()),
        branch: None,
        base: None,
    }))
}

fn closed(project: &ProjectId, task: &str) -> Reported {
    reported(TasksEvent::TaskClosed(TaskClosed {
        project: project.clone(),
        task: TaskId::parse(task).unwrap(),
    }))
}

fn reported(event: TasksEvent) -> Reported {
    Reported {
        id: EventId::now(),
        at: OffsetDateTime::now_utc(),
        event,
    }
}

async fn open_tasks(db: &Db) -> i64 {
    store::count_open_tasks(db).await.unwrap()
}

#[tokio::test]
async fn a_started_task_is_open_until_it_is_closed() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(open_tasks(&db).await, 1);
    record_events(&db, &owner.user, vec![closed(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(open_tasks(&db).await, 0);
}

#[tokio::test]
async fn the_same_events_sent_again_are_skipped() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let batch = vec![started(&project, "TEN-1"), closed(&project, "TEN-1")];
    let first = record_events(&db, &owner.user, batch.clone())
        .await
        .unwrap();
    let again = record_events(&db, &owner.user, batch).await.unwrap();
    assert_eq!(
        first,
        Recorded {
            stored: 2,
            skipped: 0,
            finished_checks: vec![]
        }
    );
    assert_eq!(
        again,
        Recorded {
            stored: 0,
            skipped: 2,
            finished_checks: vec![]
        }
    );
}

#[tokio::test]
async fn closing_a_task_that_never_started_is_refused() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let error = record_events(&db, &owner.user, vec![closed(&project, "TEN-1")])
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            TasksError::Events(EventsError::Refused {
                reason: "the task is not open",
                ..
            })
        ),
        "{error}"
    );
}

#[tokio::test]
async fn an_open_task_is_not_started_again() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap();
    let error = record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            TasksError::Events(EventsError::Refused {
                reason: "the task is open already",
                ..
            })
        ),
        "{error}"
    );
}

#[tokio::test]
async fn a_closed_task_starts_again() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let first_round = vec![started(&project, "TEN-1"), closed(&project, "TEN-1")];
    record_events(&db, &owner.user, first_round).await.unwrap();
    record_events(&db, &owner.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(open_tasks(&db).await, 1);
    record_events(&db, &owner.user, vec![closed(&project, "TEN-1")])
        .await
        .unwrap();
    assert_eq!(open_tasks(&db).await, 0);
}

#[tokio::test]
async fn a_refused_event_leaves_the_whole_batch_out() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let batch = vec![started(&project, "TEN-1"), closed(&project, "TEN-2")];
    record_events(&db, &owner.user, batch).await.unwrap_err();
    assert_eq!(open_tasks(&db).await, 0);
}

#[tokio::test]
async fn only_a_member_of_the_organization_reports_its_tasks() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let stranger = add_user(&db, "Other", "ali", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let error = record_events(&db, &stranger.user, vec![started(&project, "TEN-1")])
        .await
        .unwrap_err();
    assert!(
        matches!(&error, TasksError::Projects(ProjectsError::NotMember { project: refused }) if *refused == project),
        "{error}"
    );
    assert_eq!(open_tasks(&db).await, 0);
}

#[test]
fn a_task_id_follows_the_tenbox_rule() {
    for good in ["TEN-301", "42", "a_b-c"] {
        assert!(TaskId::parse(good).is_ok(), "{good:?}");
    }
    for bad in ["", "-a", "_a", "a b", "TEN/1", "#12"] {
        assert_eq!(TaskId::parse(bad), Err(TaskIdError), "{bad:?}");
    }
}

#[test]
fn an_event_without_a_title_or_url_still_reads() {
    let body = serde_json::json!({ "type": "task.started", "project": "k7f3qa", "task": "TEN-1" });
    let event: TasksEvent = serde_json::from_value(body).unwrap();
    assert!(matches!(
        event,
        TasksEvent::TaskStarted(TaskStarted {
            title: None,
            url: None,
            ..
        })
    ));
}

#[test]
fn a_commit_sha_is_full_lower_case_hex() {
    let sha1 = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
    let sha256 = "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321";
    for good in [sha1, sha256] {
        assert!(CommitSha::parse(good).is_ok(), "{good:?}");
    }
    let upper = sha1.to_uppercase();
    for bad in ["", "4b825dc", upper.as_str(), &sha1.replace('b', "g")] {
        assert_eq!(CommitSha::parse(bad), Err(CommitShaError), "{bad:?}");
    }
}

#[test]
fn the_fields_of_a_task_event_hold_only_what_tenport_does_not_know() {
    let body = serde_json::json!({
        "type": "note.added",
        "project": "k7f3qa",
        "task": "TEN-1",
        "sha": "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        "text": "a note",
        "tags": ["a"]
    });
    let event: TasksEvent = serde_json::from_value(body).unwrap();
    let TasksEvent::NoteAdded(NoteAdded { fields, .. }) = event else {
        panic!("not a note.added: {event:?}");
    };
    let expected = serde_json::json!({ "text": "a note", "tags": ["a"] });
    assert_eq!(serde_json::Value::Object(fields), expected);
}

#[test]
fn a_check_finished_reads_its_tier_ok_and_summary_and_keeps_the_rest() {
    let body = serde_json::json!({
        "type": "check.finished",
        "project": "k7f3qa",
        "task": "TEN-1",
        "tier": "fast",
        "ok": true,
        "summary": "all 3 check(s) pass",
        "checks": []
    });
    let event: TasksEvent = serde_json::from_value(body).unwrap();
    let TasksEvent::CheckFinished(finished) = event else {
        panic!("not a check.finished: {event:?}");
    };
    assert_eq!(finished.tier, Some(CheckTier::Fast));
    assert_eq!(finished.ok, Some(true));
    assert_eq!(finished.summary.as_deref(), Some("all 3 check(s) pass"));
    let expected = serde_json::json!({ "checks": [] });
    assert_eq!(serde_json::Value::Object(finished.fields), expected);
}

#[test]
fn a_check_finished_without_tier_ok_or_summary_writes_none_of_them() {
    let body =
        serde_json::json!({ "type": "check.finished", "project": "k7f3qa", "task": "TEN-1" });
    let event: TasksEvent = serde_json::from_value(body).unwrap();
    assert!(matches!(
        event,
        TasksEvent::CheckFinished(CheckFinished {
            tier: None,
            ok: None,
            summary: None,
            ..
        })
    ));
    let written = serde_json::to_value(&event).unwrap();
    let expected = serde_json::json!({
        "type": "check.finished",
        "project": "k7f3qa",
        "task": "TEN-1",
        "sha": null
    });
    assert_eq!(written, expected);
}

#[test]
fn a_check_finished_with_a_wrong_tier_or_ok_does_not_read() {
    for (field, wrong) in [
        ("tier", serde_json::json!("slow")),
        ("ok", serde_json::json!("yes")),
        ("summary", serde_json::json!(["a"])),
    ] {
        let mut body =
            serde_json::json!({ "type": "check.finished", "project": "k7f3qa", "task": "TEN-1" });
        body[field] = wrong;
        assert!(
            serde_json::from_value::<TasksEvent>(body).is_err(),
            "{field}"
        );
    }
}

#[test]
fn a_task_started_without_a_branch_writes_none() {
    let body = serde_json::json!({ "type": "task.started", "project": "k7f3qa", "task": "TEN-1" });
    let event: TasksEvent = serde_json::from_value(body).unwrap();
    let written = serde_json::to_value(&event).unwrap();
    assert!(written.get("branch").is_none(), "{written}");
    assert!(written.get("base").is_none(), "{written}");
}

#[tokio::test]
async fn a_client_cannot_report_a_pull_request_opened() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let body = serde_json::json!({ "type": "pr.opened", "project": project, "task": "TEN-1" });
    let opened = reported(serde_json::from_value(body).unwrap());
    let error = record_events(&db, &owner.user, vec![opened])
        .await
        .unwrap_err();
    assert!(
        matches!(error, TasksError::PullRequestEventNotAllowed { .. }),
        "{error}"
    );
}

async fn set_tracker(db: &Db, owner: &crate::accounts::AddedUser, project: &ProjectId) {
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

#[tokio::test]
async fn a_client_cannot_report_a_tracker_status_change() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let changed = reported(TasksEvent::TrackerStatusChanged(TrackerStatusChanged {
        project,
        task: TaskId::parse("TEN-1").unwrap(),
        event: EventId::now(),
        status: TrackerTaskStatus::Done,
        result: "complete".to_owned(),
    }));
    let error = record_events(&db, &owner.user, vec![changed])
        .await
        .unwrap_err();
    assert!(
        matches!(error, TasksError::TrackerEventNotAllowed { .. }),
        "{error}"
    );
}

fn fast_check(project: &ProjectId, summary: &str, at: OffsetDateTime) -> Reported {
    let body = serde_json::json!({
        "type": "check.finished",
        "project": project,
        "task": "TEN-1",
        "tier": "fast",
        "summary": summary
    });
    Reported {
        at,
        ..reported(serde_json::from_value(body).unwrap())
    }
}

#[tokio::test]
async fn the_last_check_is_the_one_made_last_also_when_it_came_first() {
    let (db, _dir) = db::temp().await;
    let owner = add_user(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let now = OffsetDateTime::now_utc();
    let newer = fast_check(&project, "newer", now);
    let older = fast_check(&project, "older", now - time::Duration::minutes(5));
    record_events(&db, &owner.user, vec![newer, older])
        .await
        .unwrap();
    let task = TaskId::parse("TEN-1").unwrap();
    let last = find_last_checks(&db, &project, &task).await.unwrap();
    let summary = last.fast.and_then(|fast| fast.summary);
    assert_eq!(summary.as_deref(), Some("newer"));
    assert!(last.full.is_none());
}
