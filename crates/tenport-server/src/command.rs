use std::collections::HashMap;

use crate::accounts::{Email, GithubLogin, NewUser, Role};
use crate::name::Name;

#[cfg(test)]
mod tests;

pub const USAGE: &str = "usage: tenport
       tenport user add --name <name> --github <login> --organization <organization> [--email <email>] [--role admin|member]
       tenport token add --github <login>
       tenport token delete --github <login>";

const USER_ADD: &str = "user add";
const TOKEN_ADD: &str = "token add";
const TOKEN_DELETE: &str = "token delete";
const TOKEN_NAME: &str = USER_ADD;
pub const ADDED_TOKEN_NAME: &str = TOKEN_ADD;

#[derive(Debug)]
pub enum Command {
    Serve,
    UserAdd(NewUser),
    TokenAdd(GithubLogin),
    TokenDelete(GithubLogin),
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CommandError {
    #[error("unknown command: {0}")]
    Unknown(String),
    #[error("{flag} needs a value")]
    NoValue { flag: String },
    #[error("unknown flag: {0}")]
    UnknownFlag(String),
    #[error("{0} is given twice")]
    Twice(String),
    #[error("{command} needs {flag}")]
    Missing {
        command: &'static str,
        flag: &'static str,
    },
    #[error("{flag}: {reason}")]
    BadValue { flag: &'static str, reason: String },
}

pub fn parse(args: &[String]) -> Result<Command, CommandError> {
    match args {
        [] => Ok(Command::Serve),
        [user, add, flags @ ..] if user == "user" && add == "add" => user_add(flags),
        [token, add, flags @ ..] if token == "token" && add == "add" => {
            github_of(TOKEN_ADD, flags).map(Command::TokenAdd)
        }
        [token, delete, flags @ ..] if token == "token" && delete == "delete" => {
            github_of(TOKEN_DELETE, flags).map(Command::TokenDelete)
        }
        _ => Err(CommandError::Unknown(args.join(" "))),
    }
}

fn user_add(args: &[String]) -> Result<Command, CommandError> {
    let mut flags = Flags::read(
        USER_ADD,
        args,
        &["--name", "--github", "--organization", "--email", "--role"],
    )?;
    let name = flags.required("--name", Name::parse)?;
    let github = flags.required("--github", GithubLogin::parse)?;
    let organization_name = flags.required("--organization", Name::parse)?;
    let email = flags.optional("--email", Email::parse)?;
    let role = flags.optional("--role", role)?.unwrap_or(Role::Member);
    Ok(Command::UserAdd(NewUser {
        organization_name,
        name,
        email,
        github,
        role,
        token_name: Name::parse(TOKEN_NAME).expect("the token name is a name"),
    }))
}

fn github_of(command: &'static str, args: &[String]) -> Result<GithubLogin, CommandError> {
    Flags::read(command, args, &["--github"])?.required("--github", GithubLogin::parse)
}

fn role(raw: &str) -> Result<Role, &'static str> {
    match raw {
        "admin" => Ok(Role::Admin),
        "member" => Ok(Role::Member),
        _ => Err("admin or member"),
    }
}

struct Flags<'a> {
    command: &'static str,
    values: HashMap<&'static str, &'a str>,
}

impl<'a> Flags<'a> {
    fn read(
        command: &'static str,
        args: &'a [String],
        known: &[&'static str],
    ) -> Result<Self, CommandError> {
        let mut values = HashMap::new();
        let mut rest = args.iter();
        while let Some(flag) = rest.next() {
            let known = known
                .iter()
                .find(|name| **name == flag)
                .ok_or_else(|| CommandError::UnknownFlag(flag.clone()))?;
            let value = rest
                .next()
                .ok_or_else(|| CommandError::NoValue { flag: flag.clone() })?;
            if values.insert(*known, value.as_str()).is_some() {
                return Err(CommandError::Twice(flag.clone()));
            }
        }
        Ok(Self { command, values })
    }

    fn optional<T, E: ToString>(
        &mut self,
        flag: &'static str,
        parse: impl Fn(&str) -> Result<T, E>,
    ) -> Result<Option<T>, CommandError> {
        self.values
            .remove(flag)
            .map(|raw| {
                parse(raw).map_err(|error| CommandError::BadValue {
                    flag,
                    reason: error.to_string(),
                })
            })
            .transpose()
    }

    fn required<T, E: ToString>(
        &mut self,
        flag: &'static str,
        parse: impl Fn(&str) -> Result<T, E>,
    ) -> Result<T, CommandError> {
        let command = self.command;
        self.optional(flag, parse)?
            .ok_or(CommandError::Missing { command, flag })
    }
}
