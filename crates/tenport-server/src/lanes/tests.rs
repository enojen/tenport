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

#[test]
fn a_closed_task_is_closed_even_with_no_start() {
    let row = |started, closed| store::LaneTaskRow {
        phase: PhaseNumber::parse(1).unwrap(),
        project: crate::projects::ProjectId::parse("k3x9qa").unwrap(),
        project_name: crate::name::Name::parse("Tenport").unwrap(),
        task: crate::tasks::TaskId::parse("TEN-301").unwrap(),
        title: None,
        url: None,
        started,
        closed,
    };
    assert_eq!(
        lane_task_state(&row(false, false)),
        LaneTaskState::NotStarted
    );
    assert_eq!(lane_task_state(&row(true, false)), LaneTaskState::Started);
    assert_eq!(lane_task_state(&row(true, true)), LaneTaskState::Closed);
}
