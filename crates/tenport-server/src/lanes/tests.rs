use super::*;

#[test]
fn a_lane_id_is_a_short_lower_case_name() {
    assert!(LaneId::parse("thin-tenbox").is_ok());
    assert!(LaneId::parse("phase2").is_ok());
    assert_eq!(LaneId::parse(""), Err(LaneIdError));
    assert_eq!(LaneId::parse("-thin"), Err(LaneIdError));
    assert_eq!(LaneId::parse("Thin"), Err(LaneIdError));
    assert_eq!(LaneId::parse("thin_tenbox"), Err(LaneIdError));
    assert_eq!(LaneId::parse("thin/tenbox"), Err(LaneIdError));
    assert_eq!(LaneId::parse(&"a".repeat(41)), Err(LaneIdError));
}

#[test]
fn lane_text_cannot_be_empty() {
    assert!(LaneText::parse(" \n ").is_err());
    assert_eq!(
        LaneText::parse(" the goal \n").unwrap().as_str(),
        "the goal"
    );
}

#[test]
fn a_phase_number_starts_at_one() {
    assert!(PhaseNumber::parse(0).is_err());
    assert_eq!(PhaseNumber::parse(1).unwrap().get(), 1);
}

fn lane_task_row(started: bool, closed: bool) -> store::LaneTaskRow {
    store::LaneTaskRow {
        phase: PhaseNumber::parse(1).unwrap(),
        project: crate::projects::ProjectId::parse("k3x9qa").unwrap(),
        project_name: crate::name::Name::parse("Tenport").unwrap(),
        task: crate::tasks::TaskId::parse("TEN-301").unwrap(),
        title: None,
        url: None,
        started,
        closed,
        asking: false,
        pr_open: false,
        pr_merged: false,
        waiting: false,
    }
}

#[test]
fn a_closed_task_is_closed_even_with_no_start() {
    let state = |started, closed| lane_task_state(&lane_task_row(started, closed));
    assert_eq!(state(false, false), LaneTaskState::NotStarted);
    assert_eq!(state(true, false), LaneTaskState::Started);
    assert_eq!(state(true, true), LaneTaskState::Closed);
}

#[test]
fn the_progress_of_a_task_is_the_furthest_of_its_events() {
    let progress = |row| lane_task_progress(&row);
    let started = lane_task_row(true, false);
    assert_eq!(
        progress(lane_task_row(false, false)),
        LaneTaskProgress::NotStarted
    );
    assert_eq!(
        progress(lane_task_row(false, true)),
        LaneTaskProgress::Closed
    );
    assert_eq!(progress(started), LaneTaskProgress::Working);
    let waiting = store::LaneTaskRow {
        waiting: true,
        ..lane_task_row(false, false)
    };
    assert_eq!(progress(waiting), LaneTaskProgress::Waiting);
    let waiting_but_started = store::LaneTaskRow {
        waiting: true,
        ..lane_task_row(true, false)
    };
    assert_eq!(progress(waiting_but_started), LaneTaskProgress::Working);
    let asking = store::LaneTaskRow {
        asking: true,
        ..lane_task_row(true, false)
    };
    assert_eq!(progress(asking), LaneTaskProgress::Asking);
    let pr_open = store::LaneTaskRow {
        pr_open: true,
        ..lane_task_row(true, false)
    };
    assert_eq!(progress(pr_open), LaneTaskProgress::PrOpen);
    let merged = store::LaneTaskRow {
        pr_merged: true,
        ..lane_task_row(true, false)
    };
    assert_eq!(progress(merged), LaneTaskProgress::Merged);
    let closed = store::LaneTaskRow {
        pr_merged: true,
        ..lane_task_row(true, true)
    };
    assert_eq!(progress(closed), LaneTaskProgress::Closed);
}

#[tokio::test]
async fn the_decisions_of_a_lane_are_read_without_a_scan_of_the_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::open(&dir.path().join("tenport.db"))
        .await
        .unwrap();
    let sql = format!(
        "explain query plan {}",
        include_str!("list_decisions_of_lane.sql")
    );
    let plan: Vec<(i64, i64, i64, String)> = sqlx::query_as(sqlx::AssertSqlSafe(sql))
        .bind("lane:o/l")
        .bind("o")
        .bind("l")
        .bind("o")
        .bind("l")
        .fetch_all(&db)
        .await
        .unwrap();
    let details: Vec<&str> = plan.iter().map(|row| row.3.as_str()).collect();
    let scans: Vec<&&str> = details
        .iter()
        .filter(|detail| detail.starts_with("SCAN") && !detail.contains("subquery"))
        .collect();
    assert!(scans.is_empty(), "{details:#?}");
    assert!(
        details
            .iter()
            .any(|detail| detail.contains("events_by_subject_position")),
        "{details:#?}"
    );
}
