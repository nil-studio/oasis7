use serde::{Deserialize, Serialize};
use std::fmt;
/// Material ledger identifier used by M4 economy state.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize, Hash, Default)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(try_from = "String", into = "String")]
pub enum MaterialLedgerId {
    #[default]
    World,
    Agent(String),
    Site(String),
    Factory(String),
}

impl Serialize for MaterialLedgerId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        // Preserve the string wire while allowing streaming serializers to
        // format the borrowed ID without cloning it or building a full String.
        serializer.collect_str(self)
    }
}

impl MaterialLedgerId {
    pub fn world() -> Self {
        Self::World
    }

    pub fn agent(agent_id: impl Into<String>) -> Self {
        Self::Agent(agent_id.into())
    }

    pub fn site(site_id: impl Into<String>) -> Self {
        Self::Site(site_id.into())
    }

    pub fn factory(factory_id: impl Into<String>) -> Self {
        Self::Factory(factory_id.into())
    }
}

impl fmt::Display for MaterialLedgerId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MaterialLedgerId::World => write!(f, "world"),
            MaterialLedgerId::Agent(agent_id) => write!(f, "agent:{agent_id}"),
            MaterialLedgerId::Site(site_id) => write!(f, "site:{site_id}"),
            MaterialLedgerId::Factory(factory_id) => write!(f, "factory:{factory_id}"),
        }
    }
}

impl From<MaterialLedgerId> for String {
    fn from(value: MaterialLedgerId) -> Self {
        value.to_string()
    }
}

impl TryFrom<String> for MaterialLedgerId {
    type Error = String;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value == "world" {
            return Ok(MaterialLedgerId::World);
        }
        if let Some(rest) = value.strip_prefix("agent:") {
            if rest.trim().is_empty() {
                return Err("agent ledger id cannot be empty".to_string());
            }
            return Ok(MaterialLedgerId::Agent(rest.to_string()));
        }
        if let Some(rest) = value.strip_prefix("site:") {
            if rest.trim().is_empty() {
                return Err("site ledger id cannot be empty".to_string());
            }
            return Ok(MaterialLedgerId::Site(rest.to_string()));
        }
        if let Some(rest) = value.strip_prefix("factory:") {
            if rest.trim().is_empty() {
                return Err("factory ledger id cannot be empty".to_string());
            }
            return Ok(MaterialLedgerId::Factory(rest.to_string()));
        }
        Err(format!("invalid material ledger id: {value}"))
    }
}

/// Borrowed classification only; callers admit suffix allocation separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BorrowedMaterialLedgerId<'a> {
    World,
    Agent(&'a str),
    Site(&'a str),
    Factory(&'a str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LedgerClassificationError {
    Empty,
    Unknown,
}

/// Preserve the exact suffix, including nonempty surrounding whitespace.
// Shared seed and old reader migration: #8335, #8336.
pub fn classify_material_ledger(
    value: &str,
) -> Result<BorrowedMaterialLedgerId<'_>, LedgerClassificationError> {
    if value == "world" {
        return Ok(BorrowedMaterialLedgerId::World);
    }
    for (prefix, kind) in [("agent:", 0), ("site:", 1), ("factory:", 2)] {
        if let Some(rest) = value.strip_prefix(prefix) {
            if rest.trim().is_empty() {
                return Err(LedgerClassificationError::Empty);
            }
            return Ok(match kind {
                0 => BorrowedMaterialLedgerId::Agent(rest),
                1 => BorrowedMaterialLedgerId::Site(rest),
                _ => BorrowedMaterialLedgerId::Factory(rest),
            });
        }
    }
    Err(LedgerClassificationError::Unknown)
}

#[cfg(test)]
mod classification_tests {
    use super::*;

    #[test]
    fn borrowed_classification_matches_historical_owned_conversion() {
        let large = format!("agent:{}", "x".repeat(1 << 20));
        for input in [
            "world",
            "agent:a",
            "site:s",
            "factory:f",
            "agent: a ",
            "site: é ",
            "",
            "World",
            "world ",
            "agent:",
            "site: ",
            "factory:\u{2003}",
            "unknown:a",
            large.as_str(),
        ] {
            let owned = MaterialLedgerId::try_from(input.to_owned());
            let borrowed = classify_material_ledger(input).map(|id| match id {
                BorrowedMaterialLedgerId::World => MaterialLedgerId::World,
                BorrowedMaterialLedgerId::Agent(s) => MaterialLedgerId::Agent(s.to_owned()),
                BorrowedMaterialLedgerId::Site(s) => MaterialLedgerId::Site(s.to_owned()),
                BorrowedMaterialLedgerId::Factory(s) => MaterialLedgerId::Factory(s.to_owned()),
            });
            match (owned, borrowed) {
                (Ok(a), Ok(b)) => {
                    assert_eq!(a, b);
                    assert_eq!(b.to_string(), input);
                }
                (Err(_), Err(_)) => {}
                _ => panic!("classification differs from historical conversion"),
            }
        }
    }
}
