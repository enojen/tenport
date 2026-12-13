use std::fmt;

use serde::de::{IgnoredAny, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};

use crate::tasks::CommitSha;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Check {
    pub name: String,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    pub setup: String,
    pub full_checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("there is no tenbox.yaml at the commit {sha}")]
    Missing { sha: CommitSha },
    #[error("tenbox.yaml is not valid: {0}")]
    Invalid(String),
    #[error("tenbox.yaml has no full tier of checks")]
    NoFullTier,
    #[error("the check {name} of the full tier has a command on more than one line")]
    Multiline { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TryDatabase {
    pub service: String,
    pub path: String,
}

#[derive(Deserialize)]
struct TryFile {
    #[serde(rename = "try")]
    try_section: Option<TrySection>,
}

#[derive(Deserialize)]
struct TrySection {
    database: Option<TryDatabase>,
}

impl TryDatabase {
    pub fn parse(manifest: &str) -> Result<Option<Self>, ManifestError> {
        let file: TryFile = serde_saphyr::from_str(manifest)
            .map_err(|error| ManifestError::Invalid(error.to_string()))?;
        Ok(file.try_section.and_then(|section| section.database))
    }
}

#[derive(Deserialize)]
struct File {
    #[serde(default)]
    setup: String,
    checks: Option<Checks>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Checks {
    Tiers(Tiers),
    OneTier(IgnoredAny),
}

#[derive(Deserialize)]
struct Tiers {
    full: Option<OrderedChecks>,
}

struct OrderedChecks(Vec<Check>);

impl<'de> Deserialize<'de> for OrderedChecks {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        deserializer.deserialize_map(OrderedChecksVisitor)
    }
}

struct OrderedChecksVisitor;

impl<'de> Visitor<'de> for OrderedChecksVisitor {
    type Value = OrderedChecks;

    fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("checks as name: command")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut checks = Vec::new();
        while let Some((name, command)) = map.next_entry::<String, String>()? {
            checks.push(Check {
                name,
                command: command.trim().to_owned(),
            });
        }
        Ok(OrderedChecks(checks))
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self, ManifestError> {
        let file: File = serde_saphyr::from_str(text)
            .map_err(|error| ManifestError::Invalid(error.to_string()))?;
        let full_checks = match file.checks {
            Some(Checks::Tiers(Tiers {
                full: Some(OrderedChecks(checks)),
            })) => checks,
            _ => Vec::new(),
        };
        if full_checks.is_empty() {
            return Err(ManifestError::NoFullTier);
        }
        if let Some(check) = full_checks
            .iter()
            .find(|check| check.command.contains('\n'))
        {
            return Err(ManifestError::Multiline {
                name: check.name.clone(),
            });
        }
        Ok(Self {
            setup: file.setup,
            full_checks,
        })
    }

    pub fn full_checks_text(&self) -> String {
        let lines: Vec<String> = self
            .full_checks
            .iter()
            .map(|check| format!("{}={}", check.name, check.command))
            .collect();
        lines.join("\n")
    }
}
