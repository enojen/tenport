use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use utoipa::ToSchema;

use crate::events::event_enum;
use crate::id::short_id;
use crate::name::{Name, parsed_text};

const TOKEN_PREFIX: &str = "tbx_";
const RUN_TOKEN_PREFIX: &str = "tbxr_";
const TOKEN_BYTES: usize = 32;
const GITHUB_LOGIN_MAX: usize = 39;

short_id!(OrganizationId, "o-", "an organization id");
short_id!(UserId, "u-", "a user id");
short_id!(TokenId, "t-", "a token id");

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct GithubLogin(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a GitHub login has 1 to {GITHUB_LOGIN_MAX} letters, digits and single hyphens inside")]
pub struct GithubLoginError;

impl GithubLogin {
    pub fn parse(raw: &str) -> Result<Self, GithubLoginError> {
        let login = raw.trim().to_ascii_lowercase();
        if is_github_login(&login) {
            Ok(Self(login))
        } else {
            Err(GithubLoginError)
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn noreply_email(&self) -> Email {
        Email(format!("{}@users.noreply.github.com", self.0))
    }
}

fn is_github_login(login: &str) -> bool {
    (1..=GITHUB_LOGIN_MAX).contains(&login.len())
        && login.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !login.starts_with('-')
        && !login.ends_with('-')
        && !login.contains("--")
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct Email(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("an email has one @ with text on both sides")]
pub struct EmailError;

impl Email {
    pub fn parse(raw: &str) -> Result<Self, EmailError> {
        let email = raw.trim();
        match email.split_once('@') {
            Some((local, domain))
                if !local.is_empty() && !domain.is_empty() && !domain.contains('@') =>
            {
                Ok(Self(email.to_owned()))
            }
            _ => Err(EmailError),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(GithubLogin, GithubLoginError);
parsed_text!(Email, EmailError);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, sqlx::Type, ToSchema)]
#[serde(rename_all = "lowercase")]
#[sqlx(rename_all = "lowercase")]
pub enum Role {
    Admin,
    Member,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("a token is {TOKEN_PREFIX} or {RUN_TOKEN_PREFIX} and {} lowercase hex characters", TOKEN_BYTES * 2)]
pub struct TokenError;

impl Token {
    pub fn random() -> Self {
        Self::random_with_prefix(TOKEN_PREFIX)
    }

    pub fn random_for_run() -> Self {
        Self::random_with_prefix(RUN_TOKEN_PREFIX)
    }

    fn random_with_prefix(prefix: &str) -> Self {
        let bytes: [u8; TOKEN_BYTES] = rand::random();
        Self(format!("{prefix}{}", hex::encode(bytes)))
    }

    pub fn is_for_run(&self) -> bool {
        self.0.starts_with(RUN_TOKEN_PREFIX)
    }

    pub fn parse(raw: &str) -> Result<Self, TokenError> {
        let hex_part = raw
            .strip_prefix(RUN_TOKEN_PREFIX)
            .or_else(|| raw.strip_prefix(TOKEN_PREFIX))
            .ok_or(TokenError)?;
        let well_formed = hex_part.len() == TOKEN_BYTES * 2
            && hex_part
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
        if well_formed {
            Ok(Self(raw.to_owned()))
        } else {
            Err(TokenError)
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn hash(&self) -> TokenHash {
        TokenHash(hex::encode(Sha256::digest(self.0.as_bytes())))
    }
}

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Token(..)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(transparent)]
#[sqlx(transparent)]
pub struct TokenHash(String);

impl TokenHash {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub name: Name,
    pub email: Option<Email>,
    pub github: GithubLogin,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Membership {
    pub organization: OrganizationId,
    pub organization_name: Name,
    pub role: Role,
}

event_enum! {
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(tag = "type")]
    pub enum AccountsEvent {
        "organization.added" => OrganizationAdded(OrganizationAdded),
        "user.added" => UserAdded(UserAdded),
        "member.added" => MemberAdded(MemberAdded),
        "token.added" => TokenAdded(TokenAdded),
        "token.deleted" => TokenDeleted(TokenDeleted),
    }
}

impl AccountsEvent {
    pub fn subject(&self) -> String {
        match self {
            Self::OrganizationAdded(added) => format!("organization:{}", added.id),
            Self::UserAdded(added) => format!("user:{}", added.id),
            Self::MemberAdded(added) => format!("user:{}", added.user),
            Self::TokenAdded(added) => format!("user:{}", added.user),
            Self::TokenDeleted(deleted) => format!("user:{}", deleted.user),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrganizationAdded {
    pub id: OrganizationId,
    pub name: Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserAdded {
    pub id: UserId,
    pub name: Name,
    pub email: Option<Email>,
    pub github: GithubLogin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemberAdded {
    pub organization: OrganizationId,
    pub user: UserId,
    pub role: Role,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenAdded {
    pub id: TokenId,
    pub user: UserId,
    pub name: Name,
    pub hash: TokenHash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TokenDeleted {
    pub id: TokenId,
    pub user: UserId,
}
