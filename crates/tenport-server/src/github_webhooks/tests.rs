use super::*;

const SECRET: &str = "It's a Secret to Everybody";
const BODY: &[u8] = b"Hello, World!";
const GITHUB_EXAMPLE_SIGNATURE: &str =
    "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";

#[test]
fn the_signature_of_githubs_example_is_valid() {
    let secret = secret_key(SECRET);
    assert!(verify_signature(&secret, Some(GITHUB_EXAMPLE_SIGNATURE), BODY).is_ok());
}

#[test]
fn a_signature_of_another_body_is_refused() {
    let secret = secret_key(SECRET);
    let refused = verify_signature(&secret, Some(GITHUB_EXAMPLE_SIGNATURE), b"Hello, World?");
    assert!(matches!(refused, Err(GithubWebhooksError::BadSignature)));
}

#[test]
fn a_signature_made_with_another_secret_is_refused() {
    let secret = secret_key("another secret");
    let refused = verify_signature(&secret, Some(GITHUB_EXAMPLE_SIGNATURE), BODY);
    assert!(matches!(refused, Err(GithubWebhooksError::BadSignature)));
}

#[test]
fn a_missing_signature_or_one_without_sha256_is_refused() {
    let secret = secret_key(SECRET);
    let without_prefix = GITHUB_EXAMPLE_SIGNATURE.trim_start_matches(SIGNATURE_PREFIX);
    for signature in [None, Some(without_prefix), Some("sha256=not-hex"), Some("")] {
        let refused = verify_signature(&secret, signature, BODY);
        assert!(
            matches!(refused, Err(GithubWebhooksError::BadSignature)),
            "{signature:?}"
        );
    }
}

#[test]
fn a_push_to_a_branch_names_the_branch() {
    assert_eq!(
        pushed_branch("refs/heads/release/1.2").map(String::from),
        Some("release/1.2".to_owned())
    );
}

#[test]
fn a_push_of_a_tag_names_no_branch() {
    assert_eq!(pushed_branch("refs/tags/v1.2"), None);
}

#[test]
fn reads_the_secret_without_its_newline() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret");
    std::fs::write(&path, format!("{SECRET}\n")).unwrap();
    let secret = read_secret(&path).unwrap();
    assert!(verify_signature(&secret, Some(GITHUB_EXAMPLE_SIGNATURE), BODY).is_ok());
}

#[test]
fn refuses_an_empty_secret() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("secret");
    std::fs::write(&path, "\n").unwrap();
    assert!(matches!(
        read_secret(&path),
        Err(GithubWebhooksError::Empty { .. })
    ));
}
