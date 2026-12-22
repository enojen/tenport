mod model;
mod store;

#[cfg(test)]
mod tests;

use sqlx::SqliteConnection;

use crate::db::Db;
use crate::events::{self, Actor, ApplyError, Event, EventsError, Stamp};
use crate::name::Name;

pub use model::{
    AccountsEvent, Email, EmailError, GithubLogin, GithubLoginError, MemberAdded, Membership,
    OrganizationAdded, OrganizationId, Role, Token, TokenAdded, TokenDeleted, TokenError,
    TokenHash, TokenId, User, UserAdded, UserId,
};

const UNIQUE_GITHUB: &str = "users.github";

#[derive(Debug, thiserror::Error)]
pub enum AccountsError {
    #[error("a user with the GitHub login {github} exists")]
    UserExists { github: GithubLogin },
    #[error("{}", organization_not_chosen(organizations))]
    OrganizationNotChosen { organizations: Vec<Membership> },
    #[error("no user has the GitHub login {github}")]
    NoUser { github: GithubLogin },
    #[error(transparent)]
    Events(#[from] EventsError),
    #[error("cannot read accounts: {0}")]
    Database(#[from] sqlx::Error),
}

#[derive(Debug)]
pub struct NewUser {
    pub organization_name: Name,
    pub name: Name,
    pub email: Option<Email>,
    pub github: GithubLogin,
    pub role: Role,
    pub token_name: Name,
}

#[derive(Debug, serde::Serialize)]
pub struct AddedUser {
    pub user: UserId,
    pub organization: OrganizationId,
    pub role: Role,
    #[serde(serialize_with = "expose_token")]
    pub token: Token,
}

pub async fn add_user(db: &Db, actor: Actor, new: NewUser) -> Result<AddedUser, AccountsError> {
    add_user_with_token(db, actor, new, Token::random()).await
}

pub async fn add_user_with_token(
    db: &Db,
    actor: Actor,
    new: NewUser,
    token: Token,
) -> Result<AddedUser, AccountsError> {
    let NewUser {
        organization_name,
        name,
        email,
        github,
        role,
        token_name,
    } = new;
    let mut events = Vec::new();
    let organization = match find_organization_id(db, &organization_name).await? {
        Some(id) => id,
        None => add_organization(&mut events, organization_name),
    };
    let user = UserId::random();
    events.push(Event::Accounts(AccountsEvent::UserAdded(UserAdded {
        id: user.clone(),
        name,
        email,
        github: github.clone(),
    })));
    events.push(Event::Accounts(AccountsEvent::MemberAdded(MemberAdded {
        organization: organization.clone(),
        user: user.clone(),
        role,
    })));
    events.push(Event::Accounts(AccountsEvent::TokenAdded(TokenAdded {
        id: TokenId::random(),
        user: user.clone(),
        name: token_name,
        hash: token.hash(),
    })));
    events::append_all(db, actor, events)
        .await
        .map_err(|error| add_user_error(error, github))?;
    Ok(AddedUser {
        user,
        organization,
        role,
        token,
    })
}

#[derive(Debug, serde::Serialize)]
pub struct AddedToken {
    pub user: UserId,
    #[serde(serialize_with = "expose_token")]
    pub token: Token,
}

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
pub struct DeletedTokens {
    pub user: UserId,
    pub deleted: usize,
}

pub async fn add_token(
    db: &Db,
    actor: Actor,
    github: &GithubLogin,
    name: Name,
) -> Result<AddedToken, AccountsError> {
    let user = require_user_with_github(db, github).await?;
    let token = Token::random();
    let added = TokenAdded {
        id: TokenId::random(),
        user: user.clone(),
        name,
        hash: token.hash(),
    };
    let event = Event::Accounts(AccountsEvent::TokenAdded(added));
    events::append(db, actor, event).await?;
    Ok(AddedToken { user, token })
}

pub async fn delete_tokens(
    db: &Db,
    actor: Actor,
    github: &GithubLogin,
) -> Result<DeletedTokens, AccountsError> {
    let user = require_user_with_github(db, github).await?;
    let ids = store::list_token_ids_of_user(db, &user).await?;
    let events: Vec<Event> = ids
        .into_iter()
        .map(|id| TokenDeleted {
            id,
            user: user.clone(),
        })
        .map(|deleted| Event::Accounts(AccountsEvent::TokenDeleted(deleted)))
        .collect();
    let deleted = events.len();
    events::append_all(db, actor, events).await?;
    Ok(DeletedTokens { user, deleted })
}

async fn require_user_with_github(db: &Db, github: &GithubLogin) -> Result<UserId, AccountsError> {
    store::find_user_id_by_github(db, github)
        .await?
        .ok_or_else(|| AccountsError::NoUser {
            github: github.clone(),
        })
}

pub async fn authenticate(db: &Db, token: &Token) -> Result<Option<User>, AccountsError> {
    Ok(store::find_user_by_token_hash(db, &token.hash()).await?)
}

pub async fn find_user(db: &Db, id: &UserId) -> Result<Option<User>, AccountsError> {
    Ok(store::find_user_by_id(db, id).await?)
}

pub async fn memberships(db: &Db, user: &UserId) -> Result<Vec<Membership>, AccountsError> {
    Ok(store::list_memberships_of_user(db, user).await?)
}

pub async fn resolve_organization(
    db: &Db,
    user: &UserId,
    named: Option<OrganizationId>,
) -> Result<OrganizationId, AccountsError> {
    if let Some(organization) = named {
        return Ok(organization);
    }
    let mut organizations = memberships(db, user).await?;
    if organizations.len() == 1 {
        return Ok(organizations.remove(0).organization);
    }
    Err(AccountsError::OrganizationNotChosen { organizations })
}

pub async fn find_role(
    db: &Db,
    organization: &OrganizationId,
    user: &UserId,
) -> Result<Option<Role>, AccountsError> {
    Ok(store::find_role_of_user(db, organization, user).await?)
}

pub(crate) async fn apply(
    conn: &mut SqliteConnection,
    event: &AccountsEvent,
    stamp: &Stamp<'_>,
) -> Result<(), ApplyError> {
    match event {
        AccountsEvent::OrganizationAdded(added) => {
            store::insert_organization(conn, added, stamp).await?
        }
        AccountsEvent::UserAdded(added) => store::insert_user(conn, added, stamp).await?,
        AccountsEvent::MemberAdded(added) => store::insert_membership(conn, added, stamp).await?,
        AccountsEvent::TokenAdded(added) => store::insert_token(conn, added, stamp).await?,
        AccountsEvent::TokenDeleted(deleted) => store::delete_token(conn, deleted).await?,
    }
    Ok(())
}

pub(crate) async fn find_organization_id(
    db: &Db,
    name: &Name,
) -> Result<Option<OrganizationId>, AccountsError> {
    Ok(store::find_organization_id_by_name(db, name).await?)
}

fn organization_not_chosen(organizations: &[Membership]) -> String {
    if organizations.is_empty() {
        return "the request names no organization and the user is in none".to_owned();
    }
    "the request names no organization and the user is in more than one; name one".to_owned()
}

fn add_organization(events: &mut Vec<Event>, name: Name) -> OrganizationId {
    let id = OrganizationId::random();
    events.push(Event::Accounts(AccountsEvent::OrganizationAdded(
        OrganizationAdded {
            id: id.clone(),
            name,
        },
    )));
    id
}

fn add_user_error(error: EventsError, github: GithubLogin) -> AccountsError {
    if error.violates_unique(UNIQUE_GITHUB) {
        AccountsError::UserExists { github }
    } else {
        AccountsError::Events(error)
    }
}

fn expose_token<S: serde::Serializer>(token: &Token, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(token.expose())
}
