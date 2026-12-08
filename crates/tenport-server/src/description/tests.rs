use super::*;

#[test]
fn trims_the_description() {
    assert_eq!(
        Description::parse("  The backend ").unwrap().as_str(),
        "The backend"
    );
}

#[test]
fn refuses_an_empty_description() {
    assert_eq!(Description::parse("   "), Err(DescriptionError::Empty));
}

#[test]
fn refuses_a_description_that_is_too_long() {
    assert_eq!(
        Description::parse(&"a".repeat(201)),
        Err(DescriptionError::TooLong)
    );
    assert!(Description::parse(&"ş".repeat(200)).is_ok());
}

#[test]
fn json_with_an_empty_description_does_not_read() {
    assert!(serde_json::from_str::<Description>("\" \"").is_err());
}
