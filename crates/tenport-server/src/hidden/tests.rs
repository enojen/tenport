use super::hidden_debug;
use crate::agents::AgentLogin;
use crate::projects::SecretValue;
use crate::run_credentials::{InjectorToken, RunCredentialKey};

const SECRET: &str = "s3cret-value";

#[test]
fn macro_writes_the_type_name_and_hidden() {
    struct Vault;
    hidden_debug!(Vault);

    assert_eq!(format!("{:?}", Vault), "Vault(hidden)");
}

#[test]
fn agent_login_debug_hides_the_secret() {
    let value = AgentLogin::parse(&format!(r#"{{"token":"{SECRET}"}}"#)).unwrap();

    assert_eq!(format!("{value:?}"), "AgentLogin(hidden)");
}

#[test]
fn secret_value_debug_hides_the_secret() {
    let value = SecretValue::parse(SECRET).unwrap();

    assert_eq!(format!("{value:?}"), "SecretValue(hidden)");
}

#[test]
fn run_credential_key_debug_hides_the_secret() {
    let value = RunCredentialKey::new(SECRET);

    assert_eq!(format!("{value:?}"), "RunCredentialKey(hidden)");
}

#[test]
fn injector_token_debug_hides_the_secret() {
    let value = InjectorToken::new(SECRET);

    assert_eq!(format!("{value:?}"), "InjectorToken(hidden)");
}
