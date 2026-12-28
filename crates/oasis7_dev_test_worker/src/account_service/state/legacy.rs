//! Read-only compatibility check for an independently checkpointed v1/v2
//! account ledger. No reconcile, initialization, credential opening or rewrite.
use super::{Config, State};
use crate::account_service::{
    admin::environments::lifecycle::Checkpoint,
    dynamic::{AdminCommand, AuditAction, AuditReceipt, MAX_AUDIT_RECEIPTS, ReceiptLookup},
    metadata::DirectorySnapshot,
};

#[cfg(test)]
mod tests;

const UNKNOWN: &str = "account_state_unknown";

pub(in crate::account_service) struct Legacy {
    state: State,
    directory: DirectorySnapshot,
}

impl Legacy {
    /// The caller has independently checked the Worker/namespace, deployment
    /// configuration and current checkpoint. An old valid snapshot alone is
    /// insufficient evidence that no more recent writes exist.
    pub(in crate::account_service) fn inspect(
        raw: &str,
        marker: Option<&str>,
        head: &Checkpoint,
        policy: &str,
        environment: &str,
        origin: &str,
    ) -> Result<Self, &'static str> {
        if marker != Some("1")
            || raw.is_empty()
            || raw.len() > 65536
            || blake3::hash(raw.as_bytes()).as_bytes() != &head.0
        {
            return Err(UNKNOWN);
        }
        let config = Config::parse(policy)?;
        let state = State::load(raw)?;
        if config.origin != origin
            || State::resolve_environment(&config, Some(environment))? != Some(environment)
            || !super::bounded(environment, 64)
            || config.service_id != state.service_id
            || config.generation != state.platform_generation()
            || config.max_calls != state.max_calls
            || config.expires_at_unix != state.expires
            || state.policy_digest != blake3::hash(policy.as_bytes()).to_hex().as_str()
        {
            return Err(UNKNOWN);
        }
        verify_usage(&state)?;
        verify_grants(&state, &config)?;
        let directory = state.directory_snapshot(&config);
        if !directory.valid_projection() || !directory.belongs_to(environment) {
            return Err(UNKNOWN);
        }
        if let Some(dir) = &state.dynamic {
            let first = dir.migration_receipt.as_ref().ok_or(UNKNOWN)?;
            // Migration is permanently retained, even after it rolls out of
            // the bounded audit window. A new binding never uses this action.
            if first.request_digest != AdminCommand::Migrate.request_digest()?
                || first.target_ref != "directory"
                || first.from_generation.checked_add(1) != Some(first.to_generation)
                || first.to_generation > state.generation
                || first.from_generation > dir.platform_generation
                || dir.audit.len() as u64 != (dir.next_audit_seq - 1).min(MAX_AUDIT_RECEIPTS as u64)
            {
                return Err(UNKNOWN);
            }
            let start = dir.next_audit_seq - dir.audit.len() as u64;
            let mut generation = first.from_generation;
            for (next, receipt) in (start..).zip(&dir.audit) {
                let minimum = first.from_generation.checked_add(next).ok_or(UNKNOWN)?;
                if receipt.seq != next
                    || receipt.to_generation < minimum
                    || (dir.platform_generation == first.from_generation
                        && receipt.to_generation != minimum)
                    || receipt.from_generation < generation
                    || receipt.from_generation.checked_add(1) != Some(receipt.to_generation)
                    || (next == 1 && receipt != first)
                    || (next > 1
                        && (receipt.action == AuditAction::MigrateFromStatic
                            || receipt.operation_id == first.operation_id
                            || receipt.from_generation < first.to_generation))
                {
                    return Err(UNKNOWN);
                }
                generation = receipt.to_generation;
            }
            if dir.platform_generation == first.from_generation && generation != state.generation {
                return Err(UNKNOWN);
            }
        }
        Ok(Self { state, directory })
    }

    pub(in crate::account_service) fn migration(&self) -> Option<AuditReceipt> {
        self.state
            .dynamic
            .as_ref()
            .and_then(|d| d.migration_receipt.as_ref())
            .map(|r| r.public())
    }

    pub(in crate::account_service) fn directory(&self) -> &DirectorySnapshot {
        &self.directory
    }

    pub(in crate::account_service) fn lookup(
        &self,
        operation_id: &str,
    ) -> Result<ReceiptLookup, &'static str> {
        self.state.lookup_receipt(operation_id)
    }
}

// A retained session (including one that has been closed) proves at least one
// successful charge. Other calls and evicted sessions may have cost more.
pub(super) fn verify_usage(state: &State) -> Result<(), &'static str> {
    if state.usage.values().any(|used| *used == 0) {
        return Err(UNKNOWN);
    }
    let mut remaining = state.usage.clone();
    for session in state.sessions.values() {
        if !super::bounded(&session.caller, 128)
            || (session.service_id != state.service_id
                && !state.retired.contains(&session.service_id))
        {
            return Err(UNKNOWN);
        }
        let key = State::usage_key_for(&session.service_id, &session.caller);
        let count = remaining.get_mut(&key).ok_or(UNKNOWN)?;
        *count = count.checked_sub(1).ok_or(UNKNOWN)?;
    }
    Ok(())
}

pub(super) fn verify_grants(state: &State, config: &Config) -> Result<(), &'static str> {
    let active = state.grants.values().filter(|h| h.active).count();
    let Some(dir) = &state.dynamic else {
        // Before migration 'active' means present in the static policy.
        if active != config.grants.len() {
            return Err(UNKNOWN);
        }
        for grant in &config.grants {
            let high = state.grants.get(&grant.grant_ref).ok_or(UNKNOWN)?;
            if !high.active
                || high.version != grant.authorization_version
                || high.digest != config.contract(grant)?
            {
                return Err(UNKNOWN);
            }
        }
        return Ok(());
    };
    let callers: Vec<_> = config
        .credentials
        .iter()
        .map(|c| c.token_secret.as_str())
        .collect();
    let kek = config
        .admin
        .as_ref()
        .and_then(|a| a.credential_kek_secret.as_deref());
    if dir
        .accounts
        .values()
        .any(|a| !a.credential.valid(&callers, kek))
        || active != dir.grants.iter().filter(|g| g.enabled).count()
    {
        return Err(UNKNOWN);
    }
    // State::load checks every dynamic reference, enabled flag and version.
    // Retired records may retain the digest of an older credential.
    for grant in dir.grants.iter().filter(|g| g.enabled) {
        let account = dir.accounts.get(&grant.account_ref).ok_or(UNKNOWN)?;
        let high = state.grants.get(&grant.grant_ref).ok_or(UNKNOWN)?;
        if high.digest != State::dynamic_contract_for(config, account, grant)? {
            return Err(UNKNOWN);
        }
    }
    Ok(())
}
