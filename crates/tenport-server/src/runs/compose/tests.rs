use super::*;

fn only_service(text: &str) -> BackingService {
    let mut file = ComposeFile::parse(text).unwrap();
    assert_eq!(file.backing_services.len(), 1);
    file.backing_services.remove(0)
}

#[test]
fn environment_as_a_list_and_a_bare_port_are_read() {
    let service = only_service(
        "services:\n  db:\n    image: pg\n    environment:\n      - A=1\n      - B=x=y\n    ports: [\"5432\", \"6379:6379/tcp\"]\n",
    );

    assert_eq!(
        service.environment,
        [("A".into(), "1".into()), ("B".into(), "x=y".into())]
    );
    assert_eq!(service.ports, [5432, 6379]);
    assert_eq!(service.healthcheck, None);
}

#[test]
fn a_cmd_healthcheck_and_a_string_healthcheck_become_commands_with_the_defaults() {
    let cmd = only_service(
        "services:\n  db:\n    image: pg\n    healthcheck:\n      test: [\"CMD\", \"pg_isready\", \"-U\", \"x\"]\n",
    );
    let shell =
        only_service("services:\n  db:\n    image: pg\n    healthcheck:\n      test: ping\n");

    let cmd = cmd.healthcheck.unwrap();
    assert_eq!(cmd.command, ["pg_isready", "-U", "x"]);
    assert_eq!(cmd.interval_seconds, DEFAULT_INTERVAL_SECONDS);
    assert_eq!(cmd.timeout_seconds, DEFAULT_TIMEOUT_SECONDS);
    assert_eq!(cmd.retries, DEFAULT_RETRIES);
    assert_eq!(shell.healthcheck.unwrap().command, ["sh", "-c", "ping"]);
}

#[test]
fn a_file_with_no_services_has_no_backing_services() {
    assert_eq!(
        ComposeFile::parse("name: x\n").unwrap(),
        ComposeFile::default()
    );
}

#[test]
fn a_service_with_neither_image_nor_build_is_refused() {
    let error = ComposeFile::parse("services:\n  db:\n    ports: [\"1:1\"]\n").unwrap_err();

    assert_eq!(
        error,
        ComposeError::NoImage {
            service: "db".into()
        }
    );
}

#[test]
fn a_healthcheck_key_outside_the_subset_names_the_key() {
    let error = ComposeFile::parse(
        "services:\n  db:\n    image: pg\n    healthcheck:\n      test: ping\n      start_period: 5s\n",
    )
    .unwrap_err();

    assert_eq!(
        error,
        ComposeError::UnsupportedKey {
            service: "db".into(),
            key: "healthcheck.start_period".into()
        }
    );
}

#[test]
fn a_duration_that_is_not_whole_seconds_is_refused() {
    let error = ComposeFile::parse(
        "services:\n  db:\n    image: pg\n    healthcheck:\n      test: ping\n      interval: 1m\n",
    )
    .unwrap_err();

    assert!(matches!(error, ComposeError::UnreadableValue { .. }));
}

#[test]
fn text_that_is_not_yaml_is_invalid() {
    assert!(matches!(
        ComposeFile::parse("services: [unclosed"),
        Err(ComposeError::Invalid(_))
    ));
}

#[test]
fn the_project_service_keeps_the_container_port_when_the_host_port_differs() {
    let file = ComposeFile::parse(
        "services:\n  app:\n    build: .\n    ports: [\"18080:8080\"]\n    environment:\n      A: \"1\"\n  db:\n    image: pg\n",
    )
    .unwrap();
    let project = file.project_service().unwrap();
    assert_eq!(project.ports, [8080]);
    assert_eq!(project.environment, [("A".to_owned(), "1".to_owned())]);
    assert_eq!(file.service_names(), ["app", "db"]);
}

#[test]
fn a_build_service_with_a_host_port_that_differs_does_not_stop_a_check_run_parse() {
    assert!(
        ComposeFile::parse("services:\n  app:\n    build: .\n    ports: [\"1:2\", \"x\"]\n")
            .is_ok()
    );
}
