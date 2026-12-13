use super::parse;

fn args(list: &[&str]) -> impl Iterator<Item = String> {
    list.iter()
        .map(|a| a.to_string())
        .collect::<Vec<_>>()
        .into_iter()
}

#[test]
fn takes_every_flag() {
    let o = parse(args(&[
        "--listen",
        "0.0.0.0:18081",
        "--proxy-listen",
        "0.0.0.0:18080",
        "--project",
        "127.0.0.1:8080",
        "--database",
        "sqlite:///data/tenport.db",
    ]))
    .unwrap();
    assert_eq!(o.listen, "0.0.0.0:18081");
    assert_eq!(o.proxy_listen, "0.0.0.0:18080");
    assert_eq!(o.project, "127.0.0.1:8080");
    assert_eq!(o.database.as_deref(), Some("sqlite:///data/tenport.db"));
}

#[test]
fn a_project_without_a_database_has_none() {
    let o = parse(args(&[
        "--listen",
        "a",
        "--proxy-listen",
        "b",
        "--project",
        "c",
    ]))
    .unwrap();
    assert!(o.database.is_none());
}

#[test]
fn refuses_a_missing_project() {
    let error = parse(args(&["--listen", "a", "--proxy-listen", "b"]))
        .err()
        .unwrap();
    assert_eq!(error, "--project is needed");
}

#[test]
fn refuses_an_unknown_flag() {
    let error = parse(args(&["--port", "1"])).err().unwrap();
    assert_eq!(error, "unknown flag --port");
}

#[test]
fn listens_on_the_default_ports_without_flags() {
    let o = parse(args(&["--project", "c"])).unwrap();
    assert_eq!(o.proxy_listen, "0.0.0.0:7700");
    assert_eq!(o.listen, "0.0.0.0:7701");
}

#[test]
fn a_flag_overrides_a_default_port() {
    let o = parse(args(&["--project", "c", "--listen", "a"])).unwrap();
    assert_eq!(o.listen, "a");
    assert_eq!(o.proxy_listen, "0.0.0.0:7700");
}
