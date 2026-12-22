use super::*;

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn parsed_new_user(text: &str) -> NewUser {
    match parse(&args(text)) {
        Ok(Command::UserAdd(new_user)) => new_user,
        other => panic!("not a user add: {other:?}"),
    }
}

#[test]
fn no_arguments_serve() {
    assert!(matches!(parse(&[]), Ok(Command::Serve)));
}

#[test]
fn user_add_reads_every_flag() {
    let new_user = parsed_new_user(
        "user add --name Ayse --github Ayse-K --organization demo --email a@x.dev --role admin",
    );
    assert_eq!(new_user.organization_name.as_str(), "demo");
    assert_eq!(new_user.name.as_str(), "Ayse");
    assert_eq!(new_user.github.as_str(), "ayse-k");
    assert_eq!(
        new_user
            .email
            .map(|email| email.as_str().to_owned())
            .as_deref(),
        Some("a@x.dev")
    );
    assert_eq!(new_user.role, Role::Admin);
    assert_eq!(new_user.token_name.as_str(), "user add");
}

#[test]
fn a_user_is_a_member_with_no_email_by_default() {
    let new_user = parsed_new_user("user add --name Can --github can --organization demo");
    assert_eq!(new_user.role, Role::Member);
    assert_eq!(new_user.email, None);
}

#[test]
fn user_add_needs_a_name_a_login_and_an_org() {
    let missing = |text: &str| parse(&args(text)).err();
    assert_eq!(
        missing("user add --github can --organization demo"),
        Some(CommandError::Missing {
            command: "user add",
            flag: "--name"
        })
    );
    assert_eq!(
        missing("user add --name Can --organization demo"),
        Some(CommandError::Missing {
            command: "user add",
            flag: "--github"
        })
    );
    assert_eq!(
        missing("user add --name Can --github can"),
        Some(CommandError::Missing {
            command: "user add",
            flag: "--organization"
        })
    );
}

#[test]
fn a_wrong_flag_or_value_is_refused() {
    let error = |text: &str| parse(&args(text)).err().map(|error| error.to_string());
    let base = "user add --name Can --github can --organization demo";
    assert_eq!(
        error(&format!("{base} --role owner")).as_deref(),
        Some("--role: admin or member")
    );
    assert_eq!(
        error(&format!("{base} --type admin")).as_deref(),
        Some("unknown flag: --type")
    );
    assert_eq!(
        error(&format!("{base} --organization other")).as_deref(),
        Some("--organization is given twice")
    );
    assert_eq!(
        error(&format!("{base} --email")).as_deref(),
        Some("--email needs a value")
    );
    assert_eq!(
        error("user add --name Can --github -can --organization demo").as_deref(),
        Some("--github: a GitHub login has 1 to 39 letters, digits and single hyphens inside")
    );
    assert_eq!(
        error("user remove").as_deref(),
        Some("unknown command: user remove")
    );
}

#[test]
fn token_add_and_token_delete_read_the_github_login() {
    let added = parse(&args("token add --github Ayse-K"));
    let deleted = parse(&args("token delete --github Ayse-K"));
    let without = parse(&args("token delete"));

    assert!(matches!(added, Ok(Command::TokenAdd(github)) if github.as_str() == "ayse-k"));
    assert!(matches!(deleted, Ok(Command::TokenDelete(github)) if github.as_str() == "ayse-k"));
    let missing = CommandError::Missing {
        command: "token delete",
        flag: "--github",
    };
    assert_eq!(without.err(), Some(missing));
}
