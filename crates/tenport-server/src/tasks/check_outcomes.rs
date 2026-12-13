use super::model::{CheckFinished, CheckOutcome};

const OUTPUT_LINES_PER_CHECK: usize = 200;
const OUTPUT_BYTES: usize = 32 * 1024;

pub fn judged(mut check: CheckFinished) -> CheckFinished {
    let Some(outcomes) = check.checks.as_deref() else {
        return check;
    };
    if check.ok.is_some() {
        return check;
    }
    let ok = !outcomes.iter().any(has_failed);
    let summary = summary(outcomes);
    let output = failed_output(outcomes);
    check.ok = Some(ok);
    check.summary = Some(summary);
    check.output = output;
    check
}

fn has_failed(outcome: &CheckOutcome) -> bool {
    outcome.exit_code != 0 && last_exit_code(outcome) != 0
}

fn is_flaky(outcome: &CheckOutcome) -> bool {
    outcome.exit_code != 0 && outcome.rerun_exit_code == Some(0)
}

fn last_exit_code(outcome: &CheckOutcome) -> i64 {
    outcome.rerun_exit_code.unwrap_or(outcome.exit_code)
}

fn summary(outcomes: &[CheckOutcome]) -> String {
    let failed: Vec<String> = outcomes
        .iter()
        .filter(|outcome| has_failed(outcome))
        .map(failed_line)
        .collect();
    let head = if failed.is_empty() {
        vec![format!("all {} check(s) pass", outcomes.len())]
    } else {
        failed
    };
    let flaky = outcomes
        .iter()
        .filter(|outcome| is_flaky(outcome))
        .map(flaky_line);
    head.into_iter().chain(flaky).collect::<Vec<_>>().join("\n")
}

fn failed_line(outcome: &CheckOutcome) -> String {
    let reason = if outcome.timed_out {
        "timed out".to_owned()
    } else {
        format!("failed with exit {}", last_exit_code(outcome))
    };
    format!("{}: {reason}, log {}", outcome.name, outcome.log)
}

fn flaky_line(outcome: &CheckOutcome) -> String {
    format!(
        "{}: flaky, failed and then passed on the rerun, log {}",
        outcome.name, outcome.log
    )
}

fn failed_output(outcomes: &[CheckOutcome]) -> Option<String> {
    let parts: Vec<String> = outcomes
        .iter()
        .filter(|outcome| has_failed(outcome))
        .map(|outcome| {
            format!(
                "check {}: exit {}\n{}",
                outcome.name,
                last_exit_code(outcome),
                last_lines(&outcome.output)
            )
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    Some(last_bytes(&parts.join("\n\n")).to_owned())
}

fn last_lines(text: &str) -> String {
    let lines: Vec<&str> = text.trim_end().split('\n').collect();
    let start = lines.len().saturating_sub(OUTPUT_LINES_PER_CHECK);
    lines[start..].join("\n")
}

fn last_bytes(text: &str) -> &str {
    let mut start = text.len().saturating_sub(OUTPUT_BYTES);
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}
