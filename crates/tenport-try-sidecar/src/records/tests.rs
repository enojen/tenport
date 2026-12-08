use serde_json::json;

use super::json_or_text;

#[test]
fn a_json_body_stays_json() {
    assert_eq!(json_or_text(br#"{"name":"a"}"#), json!({"name": "a"}));
}

#[test]
fn a_body_that_is_not_json_is_text() {
    assert_eq!(json_or_text(b"The backend"), json!("The backend"));
}

#[test]
fn an_empty_body_is_null() {
    assert_eq!(json_or_text(b""), json!(null));
}
