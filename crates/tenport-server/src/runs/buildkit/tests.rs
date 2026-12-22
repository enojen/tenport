use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;

use super::super::tests::{BUILDKIT_IDLE, buildkitd, runs_on};
use super::super::{ClassName, Finish, RunFinished, RunKind, RunName, RunStarted, Runs, RunsEvent};
use crate::accounts::Role;
use crate::cluster::FakeCluster;
use crate::db::{self, Db};
use crate::events::{self, Actor, Event};
use crate::fixtures::{add_user_with_agent, project_of};
use crate::projects::ProjectId;
use crate::tasks::TaskId;

const JUST_BEFORE_IDLE: Duration = Duration::from_secs(29 * 60);
const JUST_AFTER_IDLE: Duration = Duration::from_secs(31 * 60);

struct Fixture {
    db: Db,
    project: ProjectId,
    cluster: Arc<FakeCluster>,
    _dir: tempfile::TempDir,
}

async fn fixture() -> Fixture {
    let (db, dir) = db::temp().await;
    let owner = add_user_with_agent(&db, "Wegobi", "enojen", Role::Admin).await;
    let project = project_of(&db, &owner).await;
    let cluster = Arc::new(FakeCluster::default());
    cluster.set_scale(&buildkitd(), 1);
    Fixture {
        db,
        project,
        cluster,
        _dir: dir,
    }
}

fn task() -> TaskId {
    TaskId::parse("TEN-1").unwrap()
}

async fn append(fixture: &Fixture, event: RunsEvent) {
    let events = vec![Event::Runs(event)];
    events::append_all(&fixture.db, Actor::Server, events)
        .await
        .unwrap();
}

async fn start_run(fixture: &Fixture, name: &str, kind: RunKind) {
    start_run_with(fixture, name, kind, false).await;
}

async fn start_run_with(fixture: &Fixture, name: &str, kind: RunKind, build_image: bool) {
    let started = RunStarted {
        project: fixture.project.clone(),
        task: task(),
        run: RunName::parse(name).unwrap(),
        kind,
        command: None,
        class: ClassName::parse("build").unwrap(),
        agent: None,
        build_image,
    };
    append(fixture, RunsEvent::RunStarted(started)).await;
}

async fn finish_run(fixture: &Fixture, name: &str) {
    let finished = RunFinished {
        project: fixture.project.clone(),
        task: task(),
        run: RunName::parse(name).unwrap(),
        finish: Finish::stopped(),
    };
    append(fixture, RunsEvent::RunFinished(finished)).await;
}

async fn scale_down_after(fixture: &Fixture, runs: &Runs, wait: Duration) -> bool {
    let now = OffsetDateTime::now_utc() + wait;
    runs.scale_buildkit_to_the_check_runs(&fixture.db, now)
        .await
        .unwrap()
}

#[tokio::test]
async fn buildkitd_goes_to_0_when_the_last_check_run_finished_the_idle_time_ago() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    finish_run(&fixture, "check-run-ten-1-a").await;

    assert!(scale_down_after(&fixture, &runs, BUILDKIT_IDLE).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(0));
}

#[tokio::test]
async fn buildkitd_stays_up_until_the_idle_time_has_passed() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    finish_run(&fixture, "check-run-ten-1-a").await;

    assert!(!scale_down_after(&fixture, &runs, JUST_BEFORE_IDLE).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(1));
}

#[tokio::test]
async fn an_open_check_run_keeps_buildkitd_up_however_long_it_runs() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    start_run(&fixture, "check-run-ten-1-b", RunKind::CheckRun).await;
    finish_run(&fixture, "check-run-ten-1-a").await;

    assert!(!scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(1));
}

#[tokio::test]
async fn a_worker_agent_does_not_count_as_a_check_run() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    finish_run(&fixture, "check-run-ten-1-a").await;
    start_run(&fixture, "build-ten-1-b", RunKind::WorkerAgent).await;

    assert!(scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await);
}

#[tokio::test]
async fn a_restarted_tenport_still_scales_down_from_the_runs_it_keeps() {
    let fixture = fixture().await;
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    finish_run(&fixture, "check-run-ten-1-a").await;
    let restarted = runs_on(fixture.cluster.clone());

    assert!(scale_down_after(&fixture, &restarted, JUST_AFTER_IDLE).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(0));
}

#[tokio::test]
async fn buildkitd_goes_to_0_when_no_check_run_ever_ran() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());

    assert!(scale_down_after(&fixture, &runs, Duration::ZERO).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(0));
}

#[tokio::test]
async fn a_scale_that_is_0_already_is_not_set_again() {
    let fixture = fixture().await;
    fixture.cluster.set_scale(&buildkitd(), 0);
    let runs = runs_on(fixture.cluster.clone());

    assert!(!scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await);
    assert!(!scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await);

    assert_eq!(fixture.cluster.scale_writes(), Vec::<u32>::new());
}

#[tokio::test]
async fn buildkitd_at_0_goes_up_while_a_run_that_builds_an_image_is_open() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run_with(&fixture, "check-run-ten-1-a", RunKind::CheckRun, true).await;
    fixture.cluster.set_scale(&buildkitd(), 0);

    assert!(!scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await);

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(1));
}

#[tokio::test]
async fn buildkitd_at_0_stays_down_for_a_check_run_that_builds_no_image() {
    let fixture = fixture().await;
    let runs = runs_on(fixture.cluster.clone());
    start_run(&fixture, "check-run-ten-1-a", RunKind::CheckRun).await;
    fixture.cluster.set_scale(&buildkitd(), 0);

    scale_down_after(&fixture, &runs, JUST_AFTER_IDLE).await;

    assert_eq!(fixture.cluster.scale_of(&buildkitd()), Some(0));
}
