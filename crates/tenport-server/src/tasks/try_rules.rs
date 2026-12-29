use serde::Deserialize;

use super::model::CommitSha;
use super::state::{ScenarioReport, TaskState, TryRecord};

const PANIC_MARK: &str = "panicked at";
const ERROR_LEVEL: &str = "ERROR";

#[derive(Default)]
pub(super) struct ScenarioOutcome {
    pub unreported: Vec<i64>,
    pub errors: Vec<String>,
}

#[derive(Deserialize)]
struct LogLine {
    level: String,
    #[serde(default)]
    fields: LogFields,
}

#[derive(Deserialize, Default)]
struct LogFields {
    message: Option<String>,
    error: Option<String>,
}

pub(super) struct CallOfLines<'a> {
    pub method: Option<&'a str>,
    pub path: Option<&'a str>,
}

pub(super) fn log_errors(lines: &[String], call: &CallOfLines<'_>) -> Vec<String> {
    let place = call.place();
    lines
        .iter()
        .filter_map(|line| log_error(line, &place))
        .collect()
}

fn log_error(line: &str, place: &str) -> Option<String> {
    if line.contains(PANIC_MARK) {
        return Some(format!("panic: {line}"));
    }
    let logged: LogLine = serde_json::from_str(line).ok()?;
    if logged.level != ERROR_LEVEL {
        return None;
    }
    let message = logged.fields.text().unwrap_or_else(|| line.to_owned());
    Some(format!("log {ERROR_LEVEL}{place}: {message}"))
}

impl CallOfLines<'_> {
    fn place(&self) -> String {
        match (self.method, self.path) {
            (Some(method), Some(path)) => format!(" in {method} {path}"),
            _ => String::new(),
        }
    }
}

impl LogFields {
    fn text(self) -> Option<String> {
        match (self.message, self.error) {
            (Some(message), Some(error)) => Some(format!("{message}: {error}")),
            (message, _) => message,
        }
    }
}

pub(super) fn merged(mut first: Vec<String>, more: Vec<String>) -> Vec<String> {
    for line in more {
        if !first.contains(&line) {
            first.push(line);
        }
    }
    first
}

impl TaskState {
    pub(super) fn scenario_outcome(&self, sha: &CommitSha) -> ScenarioOutcome {
        let mut outcome = ScenarioOutcome::default();
        for (scenario, text) in (1_i64..).zip(self.written_scenarios()) {
            match self.last_report(sha, scenario) {
                None => outcome.unreported.push(scenario),
                Some(report) => outcome.errors.extend(
                    report
                        .errors
                        .iter()
                        .map(|error| format!("scenario {scenario} ({text}): {error}")),
                ),
            }
        }
        outcome
    }

    fn written_scenarios(&self) -> &[String] {
        match &self.try_record {
            Some(TryRecord::Scenarios { scenarios }) => scenarios,
            _ => &[],
        }
    }

    fn last_report(&self, sha: &CommitSha, scenario: i64) -> Option<&ScenarioReport> {
        self.since_gate
            .scenario_reports_since_gate
            .iter()
            .rev()
            .find(|report| report.sha == *sha && report.scenario == scenario)
    }
}
