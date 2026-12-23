use super::*;
use crate::name::Name;
use crate::{db, fixtures};

fn new_user(organization: &str, github: &str) -> NewUser {
    NewUser {
        organization_name: Name::parse(organization).unwrap(),
        name: Name::parse("Enes").unwrap(),
        email: None,
        github: GithubLogin::parse(github).unwrap(),
        role: Role::Admin,
        token_name: Name::parse("laptop").unwrap(),
    }
}

#[tokio::test]
async fn adds_a_user_with_an_organization_and_a_token() {
    let (db, _dir) = db::temp().await;
    let added = add_user(&db, Actor::Server, new_user(" Wegobi ", "enojen"))
        .await
        .unwrap();
    assert!(added.user.as_str().starts_with("u-"));
    assert!(added.organization.as_str().starts_with("o-"));
    let user = authenticate(&db, &added.token).await.unwrap().unwrap();
    assert_eq!(user.id, added.user);
    assert_eq!(user.github.as_str(), "enojen");
    let memberships = memberships(&db, &user.id).await.unwrap();
    assert_eq!(
        memberships,
        vec![Membership {
            organization: added.organization,
            organization_name: Name::parse("Wegobi").unwrap(),
            role: Role::Admin,
        }]
    );
}

#[tokio::test]
async fn a_second_user_joins_the_organization_that_exists() {
    let (db, _dir) = db::temp().await;
    let first = add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let second = add_user(&db, Actor::Server, new_user("Wegobi", "ali"))
        .await
        .unwrap();
    assert_eq!(first.organization, second.organization);
}

#[tokio::test]
async fn refuses_a_github_login_that_exists_and_writes_nothing() {
    let (db, _dir) = db::temp().await;
    add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let error = add_user(&db, Actor::Server, new_user("Other", "enojen"))
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AccountsError::UserExists { github } if github.as_str() == "enojen"),
        "{error}"
    );
    assert!(!fixtures::organization_exists(&db, "Other").await);
}

#[tokio::test]
async fn an_unknown_token_finds_nobody() {
    let (db, _dir) = db::temp().await;
    add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let user = authenticate(&db, &Token::random()).await.unwrap();
    assert!(user.is_none());
}

#[test]
fn a_token_has_the_tenbox_shape_and_hides_itself() {
    let token = Token::random();
    let plain = token.expose();
    assert!(
        plain.starts_with("tbx_") && plain.len() == 4 + 64,
        "{plain}"
    );
    assert_eq!(format!("{token:?}"), "Token(..)");
    assert_eq!(token.hash().as_str().len(), 64);
    assert_ne!(token.hash().as_str(), plain);
}

#[test]
fn a_token_of_another_shape_does_not_parse() {
    let hex = "ab".repeat(32);
    for bad in [
        String::new(),
        hex.clone(),
        format!("tbx_{}", &hex[1..]),
        format!("tbx_{}", hex.to_uppercase()),
        format!("tbx_{}g", &hex[1..]),
    ] {
        assert_eq!(Token::parse(&bad).unwrap_err(), TokenError, "{bad:?}");
    }
}

#[test]
fn the_hash_is_the_sha256_that_tenbox_stores() {
    let token = Token::parse(&format!("tbx_{}", "ab".repeat(32))).unwrap();
    assert_eq!(
        token.hash().as_str(),
        "8ac99102a9d0a6f44c09534998705f918a91a5e12dde9d5814e28f920fd0e03b"
    );
}

#[test]
fn a_github_login_is_lowercase_letters_digits_and_single_hyphens() {
    assert_eq!(GithubLogin::parse(" EnoJen ").unwrap().as_str(), "enojen");
    assert!(GithubLogin::parse("a-b-1").is_ok());
    for bad in ["", "-a", "a-", "a--b", "a_b", "a b", &"a".repeat(40)] {
        assert_eq!(GithubLogin::parse(bad), Err(GithubLoginError), "{bad:?}");
    }
}

#[test]
fn an_email_has_one_at_with_text_on_both_sides() {
    assert_eq!(Email::parse(" a@b.c ").unwrap().as_str(), "a@b.c");
    for bad in ["", "a", "@b", "a@", "a@b@c"] {
        assert_eq!(Email::parse(bad), Err(EmailError), "{bad:?}");
    }
}

#[test]
fn an_event_with_a_bad_github_login_does_not_read() {
    let body = serde_json::json!({
        "type": "user.added",
        "id": "u-abcdef",
        "name": "Enes",
        "email": null,
        "github": "bad login"
    });
    assert!(serde_json::from_value::<AccountsEvent>(body).is_err());
}

#[test]
fn a_token_for_a_run_has_its_own_prefix_and_reads_back() {
    let token = Token::random_for_run();
    assert!(token.expose().starts_with("tbxr_"));
    assert!(token.is_for_run());
    assert!(!Token::random().is_for_run());
    assert_eq!(Token::parse(token.expose()).unwrap().hash(), token.hash());
}

#[tokio::test]
async fn an_organization_that_is_named_is_the_organization() {
    let (db, _dir) = db::temp().await;
    let added = add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let named = OrganizationId::random();
    let resolved = resolve_organization(&db, &added.user, Some(named.clone()))
        .await
        .unwrap();
    assert_eq!(resolved, named);
}

#[tokio::test]
async fn no_organization_named_is_the_only_organization_of_the_user() {
    let (db, _dir) = db::temp().await;
    let added = add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let resolved = resolve_organization(&db, &added.user, None).await.unwrap();
    assert_eq!(resolved, added.organization);
}

#[tokio::test]
async fn no_organization_named_by_a_user_in_none_lists_none() {
    let (db, _dir) = db::temp().await;
    let error = resolve_organization(&db, &UserId::random(), None)
        .await
        .unwrap_err();
    assert!(
        matches!(&error, AccountsError::OrganizationNotChosen { organizations } if organizations.is_empty()),
        "{error:?}"
    );
}

#[tokio::test]
async fn a_user_gets_a_second_token_and_loses_every_token_at_a_delete() {
    let (db, _dir) = db::temp().await;
    let first = add_user(&db, Actor::Server, new_user("Wegobi", "enojen"))
        .await
        .unwrap();
    let github = GithubLogin::parse("enojen").unwrap();
    let name = Name::parse("token add").unwrap();

    let second = add_token(&db, Actor::Server, &github, name).await.unwrap();
    let with_both = authenticate(&db, &second.token).await.unwrap();
    let deleted = delete_tokens(&db, Actor::Server, &github).await.unwrap();

    assert_eq!(with_both.map(|user| user.id), Some(first.user.clone()));
    assert_eq!(
        deleted,
        DeletedTokens {
            user: first.user,
            deleted: 2
        }
    );
    assert!(authenticate(&db, &first.token).await.unwrap().is_none());
    assert!(authenticate(&db, &second.token).await.unwrap().is_none());
}

#[tokio::test]
async fn a_token_of_a_github_login_that_no_user_has_is_refused() {
    let (db, _dir) = db::temp().await;
    let github = GithubLogin::parse("nobody").unwrap();
    let name = Name::parse("token add").unwrap();

    let added = add_token(&db, Actor::Server, &github, name).await;
    let deleted = delete_tokens(&db, Actor::Server, &github).await;

    assert!(matches!(added, Err(AccountsError::NoUser { .. })));
    assert!(matches!(deleted, Err(AccountsError::NoUser { .. })));
}

#[test]
fn the_noreply_email_of_a_github_login_is_an_address_of_github() {
    let login = GithubLogin::parse("Enojen").unwrap();

    assert_eq!(
        login.noreply_email().as_str(),
        "enojen@users.noreply.github.com"
    );
}
