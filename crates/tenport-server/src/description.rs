use serde::{Deserialize, Serialize};

use crate::name::parsed_text;

#[cfg(test)]
mod tests;

const MAX_LENGTH: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, sqlx::Type)]
#[serde(try_from = "String", into = "String")]
#[sqlx(transparent)]
pub struct Description(String);

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DescriptionError {
    #[error("a description cannot be empty")]
    Empty,
    #[error("a description has at most {MAX_LENGTH} characters")]
    TooLong,
}

impl Description {
    pub fn parse(raw: &str) -> Result<Self, DescriptionError> {
        let description = raw.trim();
        if description.is_empty() {
            return Err(DescriptionError::Empty);
        }
        if description.chars().count() > MAX_LENGTH {
            return Err(DescriptionError::TooLong);
        }
        Ok(Self(description.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

parsed_text!(Description, DescriptionError);
