use super::*;
use crate::tasks::{CommitSha, Finding, Intent, NewWord, Proof, Review, ReviewItem, TryRun};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn recorded() -> TaskState {
    TaskState {
        intent: Some(Intent {
            goal: "Cancel a booking".to_owned(),
            behaviours: strings(&["frees the slot"]),
            new_files: strings(&["a.ts"]),
        }),
        decisions: strings(&["keep the slot table"]),
        proofs: vec![Proof {
            behaviour: "frees the slot".to_owned(),
            file: "a.test.ts".to_owned(),
            test: "frees".to_owned(),
            failure: "expected 1, got 0".to_owned(),
        }],
        try_record: Some(TryRecord::NoTry {
            none: true,
            reason: "no HTTP change".to_owned(),
        }),
        ..TaskState::default()
    }
}

fn review(items: Vec<ReviewItem>, new_words: Vec<NewWord>, findings: Vec<Finding>) -> Review {
    Review {
        items,
        new_words,
        findings,
        text: None,
        sha: None,
        agent: None,
    }
}

fn word(word: &str, meaning: &str) -> NewWord {
    NewWord {
        word: word.to_owned(),
        meaning: meaning.to_owned(),
    }
}

fn with_scenarios(runs: Vec<TryRun>) -> TaskState {
    TaskState {
        try_record: Some(TryRecord::Scenarios {
            scenarios: strings(&["list the items", "add an item"]),
        }),
        try_runs: runs,
        ..TaskState::default()
    }
}

fn try_run(errors: &[&str], warnings: &[&str]) -> TryRun {
    TryRun {
        sha: CommitSha::parse(SHA).unwrap(),
        ok: errors.is_empty(),
        errors: strings(errors),
        warnings: strings(warnings),
    }
}

#[test]
fn the_description_has_a_section_for_each_record_of_the_task() {
    assert_eq!(
        pull_request_description(&recorded()),
        [
            "## Intent",
            "",
            "Cancel a booking",
            "",
            "Behaviours:",
            "- frees the slot",
            "",
            "New files:",
            "- `a.ts`",
            "",
            "## Decisions",
            "",
            "- keep the slot table",
            "",
            "## Proofs",
            "",
            "- frees the slot: `frees` in `a.test.ts`; before the change it failed: expected 1, got 0",
            "",
            "## New words",
            "",
            "No new words.",
            "",
            "## Try",
            "",
            "No Try: no HTTP change",
            "",
            "## Review",
            "",
            "No review was recorded.",
        ]
        .join("\n")
    );
}

#[test]
fn without_records_each_section_says_that_nothing_was_recorded() {
    let description = pull_request_description(&TaskState::default());

    assert!(description.contains("## Intent\n\nNo intent was recorded."));
    assert!(description.contains("## Decisions\n\nNo decision was recorded."));
    assert!(description.contains("## Proofs\n\nNo proof was recorded."));
    assert!(description.contains("## Try\n\nNo Try record was written."));
}

#[test]
fn the_new_words_of_every_review_and_the_last_review_go_into_new_words_and_review() {
    let fixed = ReviewItem {
        file: "b.ts".to_owned(),
        lines: None,
        reason: "fixed".to_owned(),
    };
    let open = ReviewItem {
        file: "a.ts".to_owned(),
        lines: Some("1".to_owned()),
        reason: "a stays 1 after the cancel".to_owned(),
    };
    let finding = Finding {
        title: "Old slots stay".to_owned(),
        why: "w".to_owned(),
        what: "x".to_owned(),
        done: "d".to_owned(),
    };
    let state = TaskState {
        reviews: vec![
            review(vec![fixed], vec![word("slot", "a free time")], Vec::new()),
            review(
                vec![open],
                vec![word("slot", "a free time of a room")],
                vec![finding],
            ),
        ],
        ..TaskState::default()
    };

    let description = pull_request_description(&state);

    assert!(description.contains("## New words\n\n- `slot`: a free time of a room\n"));
    assert!(
        description.ends_with(
            &[
                "## Review",
                "",
                "Reviews: 2.",
                "",
                "Open items of the last review:",
                "- a.ts:1: a stays 1 after the cancel",
                "",
                "Findings outside the task:",
                "- Old slots stay. Why: w What: x Done when: d",
            ]
            .join("\n")
        )
    );
}

#[test]
fn a_last_review_without_a_json_block_shows_its_text() {
    let state = TaskState {
        reviews: vec![Review {
            text: Some("No bugs.\nAll good.".to_owned()),
            ..review(Vec::new(), Vec::new(), Vec::new())
        }],
        ..TaskState::default()
    };

    assert!(
        pull_request_description(&state).ends_with(
            &[
                "Reviews: 1.",
                "",
                "The last review ended without a JSON block. Its text:",
                "> No bugs.",
                "> All good.",
            ]
            .join("\n")
        )
    );
}

#[test]
fn scenarios_without_a_try_run_say_so() {
    assert!(pull_request_description(&with_scenarios(Vec::new())).contains(
        "## Try\n\nScenarios:\n- list the items\n- add an item\n\nNo Try run was recorded.\n\n## Review"
    ));
}

#[test]
fn the_last_try_run_gives_its_errors_and_warnings() {
    let failed = with_scenarios(vec![try_run(&["POST /items gives 500", "e2"], &[])]);
    let green = with_scenarios(vec![try_run(&["e1"], &[]), try_run(&[], &[])]);
    let warned = with_scenarios(vec![try_run(&[], &["N+1 in GET /items"])]);
    let both = with_scenarios(vec![try_run(&["e1"], &["w1", "w2"])]);

    assert!(
        pull_request_description(&failed)
            .contains("Try run: failed with 2 errors:\n- POST /items gives 500\n- e2\n\n## Review")
    );
    assert!(pull_request_description(&green).contains("Try run: green.\n\n## Review"));
    assert!(
        pull_request_description(&warned)
            .contains("Try run: green, with 1 warning:\n- N+1 in GET /items\n\n## Review")
    );
    assert!(
        pull_request_description(&both)
            .contains("Try run: failed with 1 errors:\n- e1\n\nWarnings:\n- w1\n- w2\n\n## Review")
    );
}
