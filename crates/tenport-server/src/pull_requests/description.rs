use crate::tasks::{
    Finding, Intent, NewWord, Proof, Review, ReviewItem, TaskState, TryRecord, TryRun,
};

#[cfg(test)]
mod tests;

pub fn pull_request_description(state: &TaskState) -> String {
    let proofs: Vec<String> = state.proofs.iter().map(proof_line).collect();
    let new_words: Vec<String> = new_words(&state.reviews)
        .iter()
        .map(new_word_line)
        .collect();
    let try_section = (state.try_record.is_some() || !state.try_runs.is_empty())
        .then(|| section("Try", try_lines(state)));
    [
        Some(section("Intent", intent_lines(state.intent.as_ref()))),
        Some(section(
            "Decisions",
            list_lines(&state.decisions, "No decision was recorded."),
        )),
        Some(section(
            "Proofs",
            list_lines(&proofs, "No proof was recorded."),
        )),
        Some(section(
            "New words",
            list_lines(&new_words, "No new words."),
        )),
        try_section,
        Some(section("Review", review_lines(&state.reviews))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join("\n\n")
}

fn section(title: &str, lines: Vec<String>) -> String {
    [vec![format!("## {title}"), String::new()], lines]
        .concat()
        .join("\n")
}

fn intent_lines(intent: Option<&Intent>) -> Vec<String> {
    let Some(intent) = intent else {
        return vec!["No intent was recorded.".to_owned()];
    };
    let new_files: Vec<String> = intent.new_files.iter().map(|file| code(file)).collect();
    [
        vec![intent.goal.clone()],
        titled_list("Behaviours:", &intent.behaviours),
        titled_list("New files:", &new_files),
    ]
    .concat()
}

fn titled_list(title: &str, items: &[String]) -> Vec<String> {
    if items.is_empty() {
        return Vec::new();
    }
    [vec![String::new(), title.to_owned()], bullets(items)].concat()
}

fn list_lines(items: &[String], none: &str) -> Vec<String> {
    if items.is_empty() {
        vec![none.to_owned()]
    } else {
        bullets(items)
    }
}

fn bullets(items: &[String]) -> Vec<String> {
    items.iter().map(|item| format!("- {item}")).collect()
}

fn proof_line(proof: &Proof) -> String {
    format!(
        "{}: {} in {}; before the change it failed: {}",
        proof.behaviour,
        code(&proof.test),
        code(&proof.file),
        proof.failure
    )
}

fn new_words(reviews: &[Review]) -> Vec<NewWord> {
    let mut words: Vec<NewWord> = Vec::new();
    for new_word in reviews.iter().flat_map(|review| &review.new_words) {
        match words.iter_mut().find(|known| known.word == new_word.word) {
            Some(known) => known.meaning.clone_from(&new_word.meaning),
            None => words.push(new_word.clone()),
        }
    }
    words
}

fn new_word_line(new_word: &NewWord) -> String {
    format!("{}: {}", code(&new_word.word), new_word.meaning)
}

fn review_lines(reviews: &[Review]) -> Vec<String> {
    let Some(last) = reviews.last() else {
        return vec!["No review was recorded.".to_owned()];
    };
    let items: Vec<String> = last.items.iter().map(review_item_line).collect();
    let findings: Vec<String> = last.findings.iter().map(finding_line).collect();
    [
        vec![format!("Reviews: {}.", reviews.len())],
        last_review_text(last),
        titled_list("Open items of the last review:", &items),
        titled_list("Findings outside the task:", &findings),
    ]
    .concat()
}

fn last_review_text(review: &Review) -> Vec<String> {
    let Some(text) = &review.text else {
        return Vec::new();
    };
    let quoted = text.split('\n').map(|line| format!("> {line}"));
    [
        String::new(),
        "The last review ended without a JSON block. Its text:".to_owned(),
    ]
    .into_iter()
    .chain(quoted)
    .collect()
}

fn review_item_line(item: &ReviewItem) -> String {
    match &item.lines {
        Some(lines) => format!("{}:{lines}: {}", item.file, item.reason),
        None => format!("{}: {}", item.file, item.reason),
    }
}

fn finding_line(finding: &Finding) -> String {
    format!(
        "{}. Why: {} What: {} Done when: {}",
        finding.title, finding.why, finding.what, finding.done
    )
}

fn try_lines(state: &TaskState) -> Vec<String> {
    match &state.try_record {
        None => vec!["No Try record was written.".to_owned()],
        Some(TryRecord::NoTry { reason, .. }) => vec![format!("No Try: {reason}")],
        Some(TryRecord::Scenarios { scenarios }) => [
            vec!["Scenarios:".to_owned()],
            bullets(scenarios),
            vec![String::new()],
            try_run_lines(state.try_runs.last()),
        ]
        .concat(),
    }
}

fn try_run_lines(run: Option<&TryRun>) -> Vec<String> {
    let Some(run) = run else {
        return vec!["No Try run was recorded.".to_owned()];
    };
    if run.ok {
        return green_try_run_lines(&run.warnings);
    }
    let failed = [
        vec![format!("Try run: failed with {} errors:", run.errors.len())],
        bullets(&run.errors),
    ]
    .concat();
    if run.warnings.is_empty() {
        return failed;
    }
    [
        failed,
        vec![String::new(), "Warnings:".to_owned()],
        bullets(&run.warnings),
    ]
    .concat()
}

fn green_try_run_lines(warnings: &[String]) -> Vec<String> {
    if warnings.is_empty() {
        return vec!["Try run: green.".to_owned()];
    }
    let counted = if warnings.len() == 1 {
        "1 warning".to_owned()
    } else {
        format!("{} warnings", warnings.len())
    };
    [
        vec![format!("Try run: green, with {counted}:")],
        bullets(warnings),
    ]
    .concat()
}

fn code(text: &str) -> String {
    format!("`{text}`")
}
