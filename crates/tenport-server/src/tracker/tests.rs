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
