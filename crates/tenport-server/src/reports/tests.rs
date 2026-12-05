use super::*;

const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

fn text(raw: &str) -> ReportText {
    ReportText::parse(raw).unwrap()
}

fn labels(names: &[&str]) -> Vec<Label> {
    names
        .iter()
        .map(|name| Label::parse(name).unwrap())
        .collect()
}

fn filed(task: Option<&str>, commit: Option<&str>, given: &[&str]) -> ReportFiled {
    ReportFiled {
        id: ReportId::random(),
        title: Name::parse("tenbox check loses the output").unwrap(),
        why: text("The agent cannot see why a check failed."),
        what: text("Keep the output of a failed check."),
        done: text("tenbox check shows the output."),
        evidence: text("$ tenbox check\nfailed"),
        labels: labels(given),
        repository: ReportRepository::Tenbox,
        project: Some(ProjectId::parse("k3x9qa").unwrap()),
        task: task.map(|task| TaskId::parse(task).unwrap()),
        tenbox_sha: commit.map(|commit| CommitSha::parse(commit).unwrap()),
        from_agent: true,
    }
}

#[test]
fn the_issue_body_has_the_house_sections_the_evidence_and_the_footer() {
    let body = filed(Some("TEN-301"), Some(COMMIT), &[]).issue_body();
    assert_eq!(
        body,
        format!(
            "**Why**\n\nThe agent cannot see why a check failed.\n\n\
             **What**\n\nKeep the output of a failed check.\n\n\
             **Done when**\n\ntenbox check shows the output.\n\n\
             **Evidence**\n\n$ tenbox check\nfailed\n\n\
             Found by task TEN-301 on tenbox {COMMIT}."
        )
    );
}

#[test]
fn the_footer_without_a_task_names_only_the_commit() {
    let body = filed(None, Some(COMMIT), &[]).issue_body();
    assert!(
        body.ends_with(&format!("\n\nFound on tenbox {COMMIT}.")),
        "{body}"
    );
}

#[test]
fn the_issue_body_names_nothing_of_the_project() {
    let body = filed(Some("TEN-301"), Some(COMMIT), &[]).issue_body();
    assert!(!body.contains("k3x9qa"), "{body}");
}

#[test]
fn a_report_without_a_kind_label_is_a_bug() {
    let issue = filed(None, None, &["cli"]).issue_labels();
    assert_eq!(issue, labels(&["bug", "cli"]));
}

#[test]
fn a_label_that_names_a_kind_takes_the_place_of_bug() {
    let issue = filed(None, None, &["feature"]).issue_labels();
    assert_eq!(issue, labels(&["feature"]));
}

#[test]
fn report_text_cannot_be_empty() {
    assert_eq!(ReportText::parse("  \n "), Err(ReportTextError));
    assert_eq!(text(" output \n").as_str(), "output");
}

#[test]
fn a_repository_names_its_github_repository() {
    assert_eq!(ReportRepository::Tenbox.repo().as_str(), "enojen/tenbox");
    assert_eq!(ReportRepository::Tenyard.repo().as_str(), "enojen/tenyard");
}

#[test]
fn a_stored_report_filed_with_tenbox_commit_still_reads() {
    let stored = serde_json::json!({
        "type": "report.filed",
        "id": ReportId::random(),
        "title": "tenbox check loses the output",
        "why": "The agent cannot see why a check failed.",
        "what": "Keep the output of a failed check.",
        "done": "tenbox check shows the output.",
        "evidence": "$ tenbox check\nfailed",
        "labels": [],
        "repository": "tenbox",
        "project": null,
        "task": null,
        "tenbox_commit": COMMIT,
        "from_agent": true,
    });
    let ReportsEvent::ReportFiled(filed) = serde_json::from_value(stored).unwrap() else {
        panic!("not a report.filed");
    };
    assert_eq!(filed.tenbox_sha, Some(CommitSha::parse(COMMIT).unwrap()));
}
