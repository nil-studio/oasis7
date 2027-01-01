//! Derived non-secret metadata only. No authority, mutation, or transport.
use super::config::{Config, bounded};
use serde::{Deserialize, Serialize};

mod directory_view;
pub(super) use directory_view::DirectoryLocale;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirectoryEntry {
    account_ref: String,
    account_id: String,
    alias: String,
    provider: String,
    environment: String,
    credential_version: u64,
    disabled: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DirectorySnapshot {
    policy_generation: u64,
    accounts: Vec<DirectoryEntry>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum AliasProposalError {
    VersionConflict,
    UnknownAccount,
    InvalidAlias,
    Unchanged,
}

/// A proposal, not a mutation or authorization receipt. A future adapter must
/// revalidate against the authoritative current state within its transaction.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct AliasProposal {
    pub(super) expected_generation: u64,
    pub(super) account_ref: String,
    pub(super) previous_alias: String,
    pub(super) alias: String,
}

impl DirectoryEntry {
    pub(super) fn new(
        account_ref: String,
        account_id: String,
        alias: String,
        provider: String,
        environment: String,
        credential_version: u64,
        disabled: bool,
    ) -> Self {
        Self {
            account_ref,
            account_id,
            alias,
            provider,
            environment,
            credential_version,
            disabled,
        }
    }
}

impl DirectorySnapshot {
    pub(super) fn valid_projection(&self) -> bool {
        let mut refs = std::collections::BTreeSet::new();
        self.policy_generation > 0
            && self.accounts.len() <= 32
            && self.accounts.iter().all(|a| {
                refs.insert(&a.account_ref)
                    && a.credential_version > 0
                    && [
                        &a.account_ref,
                        &a.account_id,
                        &a.alias,
                        &a.provider,
                        &a.environment,
                    ]
                    .iter()
                    .all(|value| bounded(value, 128))
            })
    }

    pub(super) fn from_entries(policy_generation: u64, accounts: Vec<DirectoryEntry>) -> Self {
        Self {
            policy_generation,
            accounts,
        }
    }

    pub(super) fn policy_generation(&self) -> u64 {
        self.policy_generation
    }

    pub(super) fn accounts(&self) -> &[DirectoryEntry] {
        &self.accounts
    }

    // Reject a misrouted directory before rendering any row.
    pub(super) fn belongs_to(&self, environment: &str) -> bool {
        self.accounts
            .iter()
            .all(|entry| entry.environment == environment)
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.accounts.len()
    }

    /// Render only non-secret metadata; the caller owns access control.
    pub(super) fn render_readonly_html(&self, locale: DirectoryLocale) -> String {
        directory_view::render(self, locale)
    }

    /// Project an already validated configuration without copying internal
    /// credential references, grants, or caller metadata.
    pub(super) fn from_config(config: &Config) -> Self {
        Self::from_entries(
            config.generation,
            config
                .accounts
                .iter()
                .map(|(reference, account)| {
                    DirectoryEntry::new(
                        reference.clone(),
                        account.account_id.clone(),
                        account.alias.clone(),
                        account.provider.clone(),
                        account.environment.clone(),
                        account.credential_version,
                        account.disabled,
                    )
                })
                .collect(),
        )
    }

    pub(super) fn propose_alias(
        &self,
        expected_generation: u64,
        account_ref: &str,
        alias: &str,
    ) -> Result<AliasProposal, AliasProposalError> {
        if expected_generation != self.policy_generation {
            return Err(AliasProposalError::VersionConflict);
        }
        let account = self
            .accounts
            .iter()
            .find(|entry| entry.account_ref == account_ref)
            .ok_or(AliasProposalError::UnknownAccount)?;
        if !bounded(alias, 128) {
            return Err(AliasProposalError::InvalidAlias);
        }
        if alias == account.alias {
            return Err(AliasProposalError::Unchanged);
        }
        Ok(AliasProposal {
            expected_generation,
            account_ref: account.account_ref.clone(),
            previous_alias: account.alias.clone(),
            alias: alias.into(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture() -> Config {
        Config::parse(
            r#"{
                "version":1,"generation":7,"service_id":"synthetic-service",
                "origin":"https://example.invalid","expires_at_unix":100,
                "max_calls":5,
                "credentials":[{
                    "caller_id":"synthetic-caller","token_secret":"ACCOUNT_SERVICE_TEST_TOKEN",
                    "expires_at_unix":100,"revoked":false
                }],
                "accounts":{
                    "b":{
                        "account_id":"synthetic-b","alias":"B","provider":"test",
                        "environment":"test","credential_secret":"ACCOUNT_SERVICE_TEST_B",
                        "credential_version":2,"disabled":true
                    },
                    "a":{
                        "account_id":"synthetic-a","alias":"A","provider":"test",
                        "environment":"test","credential_secret":"ACCOUNT_SERVICE_TEST_A",
                        "credential_version":1,"disabled":false
                    }
                },
                "grants":[]
            }"#,
        )
        .expect("valid synthetic config")
    }

    #[test]
    fn directory_is_exact_allowlist_in_stable_order() {
        let snapshot = DirectorySnapshot::from_config(&fixture());
        assert_eq!(
            serde_json::to_value(snapshot).unwrap(),
            json!({
                "policy_generation":7,
                "accounts":[
                    {"account_ref":"a","account_id":"synthetic-a","alias":"A",
                     "provider":"test","environment":"test","credential_version":1,
                     "disabled":false},
                    {"account_ref":"b","account_id":"synthetic-b","alias":"B",
                     "provider":"test","environment":"test","credential_version":2,
                     "disabled":true}
                ]
            })
        );
    }

    #[test]
    fn proposal_is_version_bound_and_does_not_mutate_snapshot_or_config() {
        let config = fixture();
        let snapshot = DirectorySnapshot::from_config(&config);
        let before = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(
            snapshot.propose_alias(7, "a", "Renamed"),
            Ok(AliasProposal {
                expected_generation: 7,
                account_ref: "a".into(),
                previous_alias: "A".into(),
                alias: "Renamed".into(),
            })
        );
        assert_eq!(serde_json::to_value(&snapshot).unwrap(), before);
        assert_eq!(config.accounts["a"].alias, "A");
        assert_eq!(config.generation, 7);
        assert_eq!(config.max_calls, 5);
    }

    #[test]
    fn rejects_stale_unknown_invalid_and_unchanged_proposals() {
        let snapshot = DirectorySnapshot::from_config(&fixture());
        for version in [0, 6, 8] {
            assert_eq!(
                snapshot.propose_alias(version, "a", "Renamed"),
                Err(AliasProposalError::VersionConflict)
            );
        }
        assert_eq!(
            snapshot.propose_alias(7, "missing", "Renamed"),
            Err(AliasProposalError::UnknownAccount)
        );
        for alias in ["", "a\n", "a\u{7f}", &"界".repeat(43)] {
            assert_eq!(
                snapshot.propose_alias(7, "a", alias),
                Err(AliasProposalError::InvalidAlias)
            );
        }
        assert_eq!(
            snapshot.propose_alias(7, "a", "A"),
            Err(AliasProposalError::Unchanged)
        );
        assert!(snapshot.propose_alias(7, "a", &"x".repeat(128)).is_ok());
    }
}
