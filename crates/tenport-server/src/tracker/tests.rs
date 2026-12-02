use super::*;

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
