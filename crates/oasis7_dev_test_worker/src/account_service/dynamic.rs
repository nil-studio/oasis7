//! Authoritative dynamic directory types, audit receipts, and non-secret export manifest.
//! Owned inside `State` ("policy-meta") so there is never a second source of truth.
use super::{
    config::{Grant, bounded, key, secret_name},
    metadata::{DirectoryEntry, DirectorySnapshot},
};
use serde::{Deserialize, Serialize};
use std::{borrow::Cow, collections::BTreeMap};

pub(super) const MAX_ACCOUNTS: usize = 32;
pub(super) const MAX_ACTIVE_GRANTS: usize = 64;
pub(super) const MAX_AUDIT_RECEIPTS: usize = 64;
pub(super) const MAX_CREDENTIAL_MATERIAL_BYTES: usize = 5120;

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum CredentialSource {
    WorkerSecret { secret_name: String },
    SealedVault { record_id: String },
}

impl CredentialSource {
    pub fn sealed_for_operation(
        service_id: &str,
        operation_id: &str,
        raw_material: &[u8],
    ) -> Result<Self, &'static str> {
        if !bounded(service_id, 128) || !valid_operation_id(operation_id) {
            return Err("invalid_arguments");
        }
        if raw_material.is_empty() || raw_material.len() > MAX_CREDENTIAL_MATERIAL_BYTES {
            return Err("credential_unavailable");
        }
        let material_digest = blake3::hash(raw_material).to_hex();
        let slot_input = format!(
            "oasis7-account-cred-slot-v1:{}:{}:{}:{}:{material_digest}",
            service_id.len(),
            service_id,
            operation_id.len(),
            operation_id
        );
        Ok(Self::SealedVault {
            record_id: blake3::hash(slot_input.as_bytes()).to_hex().to_string(),
        })
    }

    pub(super) fn valid(&self, caller_tokens: &[&str], kek_secret: Option<&str>) -> bool {
        match self {
            Self::WorkerSecret { secret_name: name } => {
                secret_name(name)
                    && !caller_tokens.contains(&name.as_str())
                    && kek_secret != Some(name.as_str())
            }
            Self::SealedVault { record_id } => key(record_id),
        }
    }

    pub(super) fn contract_token(&self) -> Cow<'_, str> {
        match self {
            // Identical JSON string representation to static v1 `Account.credential_secret`,
            // preserving existing session digests and grant high-water marks across migration.
            Self::WorkerSecret { secret_name } => Cow::Borrowed(secret_name.as_str()),
            Self::SealedVault { record_id } => Cow::Owned(format!("sealed:{record_id}")),
        }
    }

    pub fn sealed_record_key(record_id: &str) -> String {
        format!("acct-cred:{record_id}")
    }

    pub fn sealed_aad(
        service_id: &str,
        account_ref: &str,
        credential_version: u64,
        record_id: &str,
    ) -> String {
        format!(
            "oasis7/account-service-credential/v1:{}:{}:{}:{}:{credential_version}:{record_id}",
            service_id.len(),
            service_id,
            account_ref.len(),
            account_ref
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DynamicAccount {
    pub alias: String,
    pub account_id: String,
    pub provider: String,
    pub environment: String,
    pub credential: CredentialSource,
    pub credential_version: u64,
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AuditAction {
    MigrateFromStatic,
    CreateAccount,
    UpdateAlias,
    SetAccountDisabled,
    RotateCredential,
    UpsertGrant,
    SetGrantEnabled,
}

impl AuditAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MigrateFromStatic => "migrate_from_static",
            Self::CreateAccount => "create_account",
            Self::UpdateAlias => "update_alias",
            Self::SetAccountDisabled => "set_account_disabled",
            Self::RotateCredential => "rotate_credential",
            Self::UpsertGrant => "upsert_grant",
            Self::SetGrantEnabled => "set_grant_enabled",
        }
    }
}

/// Internal persisted receipt with `request_digest` for exact idempotency vs conflict checks.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct StoredAuditReceipt {
    pub seq: u64,
    pub operation_id: String,
    pub request_digest: String,
    pub actor: String,
    pub action: AuditAction,
    pub target_ref: String,
    pub from_generation: u64,
    pub to_generation: u64,
    pub at_unix: u64,
}

/// Public non-secret audit receipt exposed in admin UI, lookups, and manifest exports.
/// Excludes `request_digest` so no hash oracle over internal secret bindings leaves DO storage.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AuditReceipt {
    pub seq: u64,
    pub operation_id: String,
    pub actor: String,
    pub action: AuditAction,
    pub target_ref: String,
    pub from_generation: u64,
    pub to_generation: u64,
    pub at_unix: u64,
}

impl StoredAuditReceipt {
    pub(super) fn valid(&self) -> bool {
        self.seq > 0
            && valid_operation_id(&self.operation_id)
            && key(&self.request_digest)
            && bounded(&self.actor, 136)
            && bounded(&self.target_ref, 128)
            && self.from_generation > 0
            && self.to_generation > self.from_generation
            && self.at_unix > 0
    }

    pub(super) fn public(&self) -> AuditReceipt {
        AuditReceipt {
            seq: self.seq,
            operation_id: self.operation_id.clone(),
            actor: self.actor.clone(),
            action: self.action,
            target_ref: self.target_ref.clone(),
            from_generation: self.from_generation,
            to_generation: self.to_generation,
            at_unix: self.at_unix,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct DynamicDirectory {
    pub platform_generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub migration_receipt: Option<StoredAuditReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub initialization_receipt: Option<super::admin::environments::lifecycle::site::FirstReceipt>,
    pub next_audit_seq: u64,
    pub accounts: BTreeMap<String, DynamicAccount>,
    pub grants: Vec<Grant>,
    pub audit: Vec<StoredAuditReceipt>,
}

impl DynamicDirectory {
    pub(super) fn snapshot(&self, generation: u64) -> DirectorySnapshot {
        DirectorySnapshot::from_entries(
            generation,
            self.accounts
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

    pub(super) fn find_receipt(&self, operation_id: &str) -> Option<&StoredAuditReceipt> {
        if let Some(first) = &self.migration_receipt
            && first.operation_id == operation_id
        {
            return Some(first);
        }
        self.audit.iter().find(|r| r.operation_id == operation_id)
    }

    pub(super) fn push_receipt(&mut self, receipt: StoredAuditReceipt) {
        if self.audit.len() >= MAX_AUDIT_RECEIPTS {
            self.audit.remove(0);
        }
        self.audit.push(receipt);
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminCommand {
    Migrate,
    CreateAccount {
        account_ref: String,
        account_id: String,
        alias: String,
        provider: String,
        environment: String,
        credential: CredentialSource,
    },
    UpdateAlias {
        account_ref: String,
        alias: String,
    },
    SetAccountDisabled {
        account_ref: String,
        disabled: bool,
    },
    RotateCredential {
        account_ref: String,
        credential: CredentialSource,
    },
    UpsertGrant {
        grant_ref: String,
        caller_id: String,
        account_ref: String,
        expires_at_unix: u64,
        enabled: bool,
    },
    SetGrantEnabled {
        grant_ref: String,
        enabled: bool,
    },
}

impl AdminCommand {
    pub(super) fn action(&self) -> AuditAction {
        match self {
            Self::Migrate => AuditAction::MigrateFromStatic,
            Self::CreateAccount { .. } => AuditAction::CreateAccount,
            Self::UpdateAlias { .. } => AuditAction::UpdateAlias,
            Self::SetAccountDisabled { .. } => AuditAction::SetAccountDisabled,
            Self::RotateCredential { .. } => AuditAction::RotateCredential,
            Self::UpsertGrant { .. } => AuditAction::UpsertGrant,
            Self::SetGrantEnabled { .. } => AuditAction::SetGrantEnabled,
        }
    }

    pub(super) fn target_ref(&self) -> &str {
        match self {
            Self::Migrate => "directory",
            Self::CreateAccount { account_ref, .. }
            | Self::UpdateAlias { account_ref, .. }
            | Self::SetAccountDisabled { account_ref, .. }
            | Self::RotateCredential { account_ref, .. } => account_ref,
            Self::UpsertGrant { grant_ref, .. } | Self::SetGrantEnabled { grant_ref, .. } => {
                grant_ref
            }
        }
    }

    pub(super) fn request_digest(&self) -> Result<String, &'static str> {
        let canonical = match self {
            Self::Migrate => serde_json::json!(["migrate"]),
            Self::CreateAccount {
                account_ref,
                account_id,
                alias,
                provider,
                environment,
                credential,
            } => serde_json::json!([
                "create_account",
                account_ref,
                account_id,
                alias,
                provider,
                environment,
                credential.contract_token()
            ]),
            Self::UpdateAlias { account_ref, alias } => {
                serde_json::json!(["update_alias", account_ref, alias])
            }
            Self::SetAccountDisabled {
                account_ref,
                disabled,
            } => serde_json::json!(["set_account_disabled", account_ref, disabled]),
            Self::RotateCredential {
                account_ref,
                credential,
            } => serde_json::json!([
                "rotate_credential",
                account_ref,
                credential.contract_token()
            ]),
            Self::UpsertGrant {
                grant_ref,
                caller_id,
                account_ref,
                expires_at_unix,
                enabled,
            } => serde_json::json!([
                "upsert_grant",
                grant_ref,
                caller_id,
                account_ref,
                expires_at_unix,
                enabled
            ]),
            Self::SetGrantEnabled { grant_ref, enabled } => {
                serde_json::json!(["set_grant_enabled", grant_ref, enabled])
            }
        };
        let bytes = serde_json::to_vec(&canonical).map_err(|_| "account_state_unknown")?;
        Ok(blake3::hash(&bytes).to_hex().to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminMutationRequest {
    pub operation_id: String,
    pub expected_generation: u64,
    pub command: AdminCommand,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AdminMutationOutcome {
    Committed(AuditReceipt),
    AlreadyCommitted(AuditReceipt),
}

impl AdminMutationOutcome {
    pub fn receipt(&self) -> &AuditReceipt {
        match self {
            Self::Committed(r) | Self::AlreadyCommitted(r) => r,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ReceiptLookup {
    Committed {
        receipt: AuditReceipt,
    },
    NotCommitted {
        policy_generation: u64,
        dynamic_active: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NonSecretGrantEntry {
    pub grant_ref: String,
    pub caller_id: String,
    pub account_ref: String,
    pub authorization_version: u64,
    pub expires_at_unix: u64,
    pub enabled: bool,
}

impl From<&Grant> for NonSecretGrantEntry {
    fn from(g: &Grant) -> Self {
        Self {
            grant_ref: g.grant_ref.clone(),
            caller_id: g.caller_id.clone(),
            account_ref: g.account_ref.clone(),
            authorization_version: g.authorization_version,
            expires_at_unix: g.expires_at_unix,
            enabled: g.enabled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct NonSecretManifestExport {
    pub schema_version: u32,
    pub contains_secrets: bool,
    pub recovery_backup: bool,
    pub environment: String,
    pub service_id: String,
    pub directory_mode: String,
    pub policy_generation: u64,
    pub platform_generation: u64,
    pub expires_at_unix: u64,
    pub max_calls: u64,
    pub directory: DirectorySnapshot,
    pub grants: Vec<NonSecretGrantEntry>,
    pub migration_receipt: Option<AuditReceipt>,
    pub audit: Vec<AuditReceipt>,
}

pub(super) fn valid_operation_id(id: &str) -> bool {
    (4..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}
