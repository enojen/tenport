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

mod batch {
    use super::*;
    use crate::accounts::{AccountsEvent, OrganizationAdded};
    use crate::db;
    use crate::events::Appended;

    struct Fixture {
        organization: OrganizationId,
        lane: LaneId,
    }

    impl Fixture {
        fn opened(&self) -> Entry {
            self.entry(LanesEvent::LaneOpened(LaneOpened {
                organization: self.organization.clone(),
                lane: self.lane.clone(),
                goal: LaneText::parse("the goal").unwrap(),
            }))
        }

        fn closed(&self) -> Entry {
            self.entry(LanesEvent::LaneClosed(LaneClosed {
                organization: self.organization.clone(),
                lane: self.lane.clone(),
                reason: LaneText::parse("done").unwrap(),
            }))
        }

        fn decided(&self) -> Entry {
            self.entry(LanesEvent::DecisionMade(LaneDecisionMade {
                organization: self.organization.clone(),
                lane: self.lane.clone(),
                phase: None,
                fields: Map::new(),
            }))
        }

        fn entry(&self, event: LanesEvent) -> Entry {
            Entry {
                id: EventId::now(),
                at: OffsetDateTime::now_utc(),
                actor: Actor::Server,
                event: Event::Lanes(event),
            }
        }
    }

    async fn fixture(db: &Db) -> Fixture {
        let organization = OrganizationId::random();
        let added = Event::Accounts(AccountsEvent::OrganizationAdded(OrganizationAdded {
            id: organization.clone(),
            name: Name::parse("Wegobi").unwrap(),
        }));
        events::append(db, Actor::Server, added).await.unwrap();
        Fixture {
            organization,
            lane: LaneId::parse("thin-tenbox").unwrap(),
        }
    }

    async fn apply_decision(
        db: &Db,
        fixture: &Fixture,
        states: &mut LaneStates,
    ) -> Result<(), ApplyError> {
        let mut conn = db.acquire().await.unwrap();
        let entry = fixture.decided();
        let Event::Lanes(event) = &entry.event else {
            unreachable!()
        };
        let stamp = Stamp {
            id: "e-1",
            at: "2026-12-15T10:00:00Z",
            actor: "server",
        };
        apply(&mut conn, event, &stamp, states).await
    }

    #[tokio::test]
    async fn a_lane_is_read_once_for_the_events_of_a_batch() {
        let (db, _dir) = db::temp().await;
        let fixture = fixture(&db).await;
        events::append_entries(&db, &[fixture.opened()])
            .await
            .unwrap();
        let mut states = LaneStates::default();
        apply_decision(&db, &fixture, &mut states).await.unwrap();
        sqlx::query("update lanes set closed_at = '2026-12-15T10:00:00Z'")
            .execute(&db)
            .await
            .unwrap();
        apply_decision(&db, &fixture, &mut states).await.unwrap();
    }

    #[tokio::test]
    async fn a_lane_closed_in_a_batch_refuses_the_events_after_it() {
        let (db, _dir) = db::temp().await;
        let fixture = fixture(&db).await;
        let batch = [fixture.opened(), fixture.closed(), fixture.decided()];
        let error = events::append_entries(&db, &batch).await.unwrap_err();
        assert!(matches!(
            error,
            EventsError::Refused { reason, .. } if reason == "the lane is closed"
        ));
    }

    #[tokio::test]
    async fn a_lane_opened_in_a_batch_lets_the_next_events_see_it() {
        let (db, _dir) = db::temp().await;
        let fixture = fixture(&db).await;
        let batch = [fixture.opened(), fixture.decided(), fixture.decided()];
        let appended = events::append_entries(&db, &batch).await.unwrap();
        assert_eq!(appended, vec![Appended::New; 3]);
    }

    #[tokio::test]
    async fn an_event_of_a_missing_lane_is_refused() {
        let (db, _dir) = db::temp().await;
        let fixture = fixture(&db).await;
        let error = events::append_entries(&db, &[fixture.decided()])
            .await
            .unwrap_err();
        assert!(matches!(
            error,
            EventsError::Refused { reason, .. } if reason == NO_SUCH_LANE
        ));
    }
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
