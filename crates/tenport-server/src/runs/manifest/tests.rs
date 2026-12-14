use super::*;

fn parsed(text: &str) -> Manifest {
    Manifest::parse(text).unwrap()
}

#[test]
fn the_setup_and_the_full_checks_come_in_the_order_of_the_file() {
    let manifest = parsed(
        "setup: bun install\nchecks:\n  fast:\n    types: tsc\n  full:\n    zeta: bun test z\n    alpha: bun test a\n",
    );

    assert_eq!(manifest.setup, "bun install");
    assert_eq!(
        manifest.full_checks_text(),
        "zeta=bun test z\nalpha=bun test a"
    );
}

#[test]
fn a_missing_setup_is_empty() {
    let manifest = parsed("checks:\n  full:\n    e2e: bun test e2e\n");

    assert_eq!(manifest.setup, "");
}

#[test]
fn a_block_scalar_command_loses_its_last_newline() {
    let manifest = parsed("checks:\n  full:\n    e2e: |\n      bun test e2e\n");

    assert_eq!(manifest.full_checks_text(), "e2e=bun test e2e");
}

#[test]
fn a_command_on_more_than_one_line_is_refused_with_its_check() {
    let error =
        Manifest::parse("checks:\n  full:\n    e2e: |\n      bun install\n      bun test\n")
            .unwrap_err();

    assert_eq!(
        error,
        ManifestError::Multiline {
            name: "e2e".to_owned()
        }
    );
}

#[test]
fn checks_of_one_tier_a_missing_full_tier_and_an_empty_full_tier_have_no_full_tier() {
    let one_tier = Manifest::parse("checks:\n  types: tsc\n  unit: bun test\n");
    let fast_only = Manifest::parse("checks:\n  fast:\n    types: tsc\n");
    let empty = Manifest::parse("checks:\n  full: {}\n");
    let no_checks = Manifest::parse("setup: bun install\n");

    for found in [one_tier, fast_only, empty, no_checks] {
        assert_eq!(found.unwrap_err(), ManifestError::NoFullTier);
    }
}

#[test]
fn a_check_called_full_in_the_one_tier_form_is_no_full_tier() {
    let error = Manifest::parse("checks:\n  full: bun test\n").unwrap_err();

    assert_eq!(error, ManifestError::NoFullTier);
}

#[test]
fn text_that_is_not_yaml_or_has_a_wrong_shape_is_not_valid() {
    for text in ["checks: [unclosed", "setup: [1, 2]\n"] {
        let error = Manifest::parse(text).unwrap_err();

        assert!(
            matches!(error, ManifestError::Invalid(_)),
            "{text}: {error:?}"
        );
    }
}

#[test]
fn the_other_keys_of_tenbox_yaml_are_ignored() {
    let manifest = parsed(
        "id: abc123\nproject: tenport\nbase: main\nmodel: sonnet\nnames: { branch: \"feat/{id}\" }\nchecks:\n  full:\n    t: cargo test\n",
    );

    assert_eq!(manifest.full_checks_text(), "t=cargo test");
}

#[test]
fn try_database_is_read_and_a_manifest_without_it_has_none() {
    let with = TryDatabase::parse("try:\n  database:\n    service: app\n    path: /data/app.db\n");
    let without = TryDatabase::parse("setup: x\n");
    assert_eq!(
        with.unwrap(),
        Some(TryDatabase {
            service: "app".to_owned(),
            path: "/data/app.db".to_owned()
        })
    );
    assert_eq!(without.unwrap(), None);
}
