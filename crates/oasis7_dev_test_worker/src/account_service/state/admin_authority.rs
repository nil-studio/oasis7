//! Authoritative administrator migration, online directory/grant mutations,
//! receipt lookup, and secret-free manifest export on the single DO `State`.
use super::{
    super::{
        config::{Config, Grant, bounded},
        dynamic::{
            AdminCommand, AdminMutationOutcome, AdminMutationRequest, AuditAction,
            CredentialSource, DynamicAccount, DynamicDirectory, MAX_ACCOUNTS, MAX_ACTIVE_GRANTS,
            NonSecretGrantEntry, NonSecretManifestExport, ReceiptLookup, StoredAuditReceipt,
            valid_operation_id,
        },
        metadata::{AliasProposalError, DirectorySnapshot},
    },
    High, State,
};
use std::collections::{BTreeMap, BTreeSet};

impl State {
    fn bump_enabled_account_grants(
        c: &Config,
        high_water: &mut BTreeMap<String, High>,
        grants: &mut [Grant],
        account_ref: &str,
        account: &DynamicAccount,
    ) -> Result<(), &'static str> {
        for g in grants {
            if g.account_ref == account_ref && g.enabled {
                let high = high_water
                    .get_mut(&g.grant_ref)
                    .ok_or("account_state_unknown")?;
                let bumped = high
                    .version
                    .checked_add(1)
                    .ok_or("grant_capacity_exhausted")?;
                g.authorization_version = bumped;
                high.version = bumped;
                high.digest = Self::dynamic_contract_for(c, account, g)?;
                high.active = true;
            }
        }
        Ok(())
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(in crate::account_service) fn directory_snapshot(&self, c: &Config) -> DirectorySnapshot {
        match &self.dynamic {
            Some(dir) => dir.snapshot(self.generation),
            None => DirectorySnapshot::from_config(c),
        }
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(in crate::account_service) fn non_secret_grants(
        &self,
        c: &Config,
    ) -> Vec<NonSecretGrantEntry> {
        let grants = match &self.dynamic {
            Some(dir) => &dir.grants,
            None => &c.grants,
        };
        grants.iter().map(NonSecretGrantEntry::from).collect()
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(in crate::account_service) fn public_audit_receipts(
        &self,
    ) -> Vec<crate::account_service::dynamic::AuditReceipt> {
        match &self.dynamic {
            Some(dir) => dir.audit.iter().map(StoredAuditReceipt::public).collect(),
            None => Vec::new(),
        }
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(in crate::account_service) fn export_non_secret_manifest(
        &self,
        c: &Config,
        worker_env: Option<&str>,
    ) -> Result<NonSecretManifestExport, &'static str> {
        let env_label = Self::resolve_environment(c, worker_env)?
            .unwrap_or("unspecified")
            .to_owned();
        let (mode, platform_gen, migration_receipt, audit) = match &self.dynamic {
            Some(dir) => (
                "dynamic",
                dir.platform_generation,
                Some(dir.migration_receipt.public()),
                dir.audit.iter().map(StoredAuditReceipt::public).collect(),
            ),
            None => ("static", c.generation, None, Vec::new()),
        };
        let policy_generation = if self.generation == 0 {
            c.generation
        } else {
            self.generation
        };
        Ok(NonSecretManifestExport {
            schema_version: 1,
            contains_secrets: false,
            recovery_backup: false,
            environment: env_label,
            service_id: if self.service_id.is_empty() {
                c.service_id.clone()
            } else {
                self.service_id.clone()
            },
            directory_mode: mode,
            policy_generation,
            platform_generation: platform_gen,
            expires_at_unix: if self.expires == 0 {
                c.expires_at_unix
            } else {
                self.expires
            },
            max_calls: if self.max_calls == 0 {
                c.max_calls
            } else {
                self.max_calls
            },
            directory: self.directory_snapshot(c),
            grants: self.non_secret_grants(c),
            migration_receipt,
            audit,
        })
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn lookup_receipt(&self, operation_id: &str) -> Result<ReceiptLookup, &'static str> {
        if !valid_operation_id(operation_id) {
            return Err("invalid_arguments");
        }
        if let Some(dir) = &self.dynamic
            && let Some(found) = dir.find_receipt(operation_id)
        {
            return Ok(ReceiptLookup::Committed {
                receipt: found.public(),
            });
        }
        Ok(ReceiptLookup::NotCommitted {
            policy_generation: self.generation,
            dynamic_active: self.dynamic.is_some(),
        })
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(in crate::account_service) fn resolve_environment<'a>(
        c: &'a Config,
        worker_env: Option<&'a str>,
    ) -> Result<Option<&'a str>, &'static str> {
        match (c.environment.as_deref(), worker_env) {
            (Some(cfg_env), Some(rt_env)) if cfg_env != rt_env => {
                Err("account_configuration_unavailable")
            }
            (Some(cfg_env), _) => Ok(Some(cfg_env)),
            (None, Some(rt_env)) => {
                if !bounded(rt_env, 64) {
                    return Err("account_configuration_unavailable");
                }
                Ok(Some(rt_env))
            }
            (None, None) => Ok(None),
        }
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn apply_admin(
        &mut self,
        c: &Config,
        worker_env: Option<&str>,
        actor: &str,
        req: &AdminMutationRequest,
        now: u64,
        credential_ready: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<AdminMutationOutcome, &'static str> {
        if !valid_operation_id(&req.operation_id) || !bounded(actor, 136) || now == 0 {
            return Err("invalid_arguments");
        }
        let expected_env = Self::resolve_environment(c, worker_env)?;
        if now >= c.expires_at_unix || (self.expires != 0 && now >= self.expires) {
            return Err("unauthorized");
        }
        let req_digest = req.command.request_digest()?;
        if let Some(dir) = &self.dynamic
            && let Some(existing) = dir.find_receipt(&req.operation_id)
        {
            if existing.action == req.command.action() && existing.request_digest == req_digest {
                return Ok(AdminMutationOutcome::AlreadyCommitted(existing.public()));
            }
            return Err("operation_conflict");
        }

        let caller_tokens: Vec<&str> = c
            .credentials
            .iter()
            .map(|cred| cred.token_secret.as_str())
            .collect();
        let kek_secret = c
            .admin
            .as_ref()
            .and_then(|a| a.credential_kek_secret.as_deref());

        let mut next = self.clone();
        let from_generation = next.generation;
        let to_generation = from_generation
            .checked_add(1)
            .ok_or("state_capacity_exhausted")?;

        match &req.command {
            AdminCommand::Migrate => {
                if next.dynamic.is_some() {
                    return Err("migration_already_completed");
                }
                if next.version != 1
                    || next.generation == 0
                    || next.service_id != c.service_id
                    || next.generation != c.generation
                    || next.max_calls != c.max_calls
                    || next.expires != c.expires_at_unix
                    || next.grants.values().filter(|h| h.active).count() != c.grants.len()
                {
                    return Err("migration_source_state_missing");
                }
                if req.expected_generation != next.generation {
                    return Err("version_conflict");
                }
                for g in &c.grants {
                    let expected_digest = c.contract(g)?;
                    let high = next
                        .grants
                        .get_mut(&g.grant_ref)
                        .ok_or("migration_source_state_missing")?;
                    if !high.active
                        || high.version != g.authorization_version
                        || high.digest != expected_digest
                    {
                        return Err("migration_source_state_missing");
                    }
                    high.active = g.enabled;
                }
                let mut accounts = BTreeMap::new();
                let mut identities = BTreeSet::new();
                for (reference, account) in &c.accounts {
                    if expected_env.is_some_and(|env| account.environment != env) {
                        return Err("environment_mismatch");
                    }
                    if !identities.insert((
                        account.provider.as_str(),
                        account.environment.as_str(),
                        account.account_id.as_str(),
                    )) {
                        return Err("duplicate_account");
                    }
                    let cred = CredentialSource::WorkerSecret {
                        secret_name: account.credential_secret.clone(),
                    };
                    if !cred.valid(&caller_tokens, kek_secret) {
                        return Err("credential_unavailable");
                    }
                    if !account.disabled
                        && !credential_ready(&cred, account.credential_version, reference)
                    {
                        return Err("credential_unavailable");
                    }
                    accounts.insert(
                        reference.clone(),
                        DynamicAccount {
                            alias: account.alias.clone(),
                            account_id: account.account_id.clone(),
                            provider: account.provider.clone(),
                            environment: account.environment.clone(),
                            credential: cred,
                            credential_version: account.credential_version,
                            disabled: account.disabled,
                        },
                    );
                }
                let receipt = StoredAuditReceipt {
                    seq: 1,
                    operation_id: req.operation_id.clone(),
                    request_digest: req_digest,
                    actor: actor.to_owned(),
                    action: AuditAction::MigrateFromStatic,
                    target_ref: "directory".into(),
                    from_generation,
                    to_generation,
                    at_unix: now,
                };
                let public = receipt.public();
                next.version = 2;
                next.generation = to_generation;
                next.dynamic = Some(DynamicDirectory {
                    platform_generation: from_generation,
                    migration_receipt: receipt.clone(),
                    next_audit_seq: 2,
                    accounts,
                    grants: c.grants.clone(),
                    audit: vec![receipt],
                });
                next.encode_checked("state_capacity_exhausted")?;
                *self = next;
                return Ok(AdminMutationOutcome::Committed(public));
            }
            _ => {
                if next.version != 2 || next.dynamic.is_none() {
                    return Err("migration_required");
                }
                if next.service_id != c.service_id || next.platform_generation() != c.generation {
                    return Err("account_policy_retired");
                }
                if req.expected_generation != next.generation {
                    return Err("version_conflict");
                }
            }
        }

        let seq = next.dynamic.as_ref().expect("dynamic").next_audit_seq;
        match &req.command {
            AdminCommand::Migrate => unreachable!(),
            AdminCommand::CreateAccount {
                account_ref,
                account_id,
                alias,
                provider,
                environment,
                credential,
            } => {
                if !bounded(account_ref, 128)
                    || !bounded(account_id, 128)
                    || !bounded(alias, 128)
                    || !bounded(provider, 128)
                    || !bounded(environment, 128)
                {
                    return Err("invalid_arguments");
                }
                if expected_env.is_some_and(|env| environment != env) {
                    return Err("environment_mismatch");
                }
                if !credential.valid(&caller_tokens, kek_secret) {
                    return Err("credential_unavailable");
                }
                let dir = next.dynamic.as_mut().expect("dynamic");
                if dir.accounts.len() >= MAX_ACCOUNTS {
                    return Err("account_capacity_exhausted");
                }
                if dir.accounts.contains_key(account_ref)
                    || dir.accounts.values().any(|a| {
                        a.provider == *provider
                            && a.environment == *environment
                            && a.account_id == *account_id
                    })
                {
                    return Err("duplicate_account");
                }
                if !credential_ready(credential, 1, account_ref) {
                    return Err("credential_unavailable");
                }
                dir.accounts.insert(
                    account_ref.clone(),
                    DynamicAccount {
                        alias: alias.clone(),
                        account_id: account_id.clone(),
                        provider: provider.clone(),
                        environment: environment.clone(),
                        credential: credential.clone(),
                        credential_version: 1,
                        disabled: false,
                    },
                );
            }
            AdminCommand::UpdateAlias { account_ref, alias } => {
                let snapshot = next
                    .dynamic
                    .as_ref()
                    .expect("dynamic")
                    .snapshot(from_generation);
                let proposal = snapshot
                    .propose_alias(req.expected_generation, account_ref, alias)
                    .map_err(|err| match err {
                        AliasProposalError::VersionConflict => "version_conflict",
                        AliasProposalError::UnknownAccount => "unknown_account",
                        AliasProposalError::InvalidAlias => "invalid_arguments",
                        AliasProposalError::Unchanged => "unchanged",
                    })?;
                let dir = next.dynamic.as_mut().expect("dynamic");
                let target = dir
                    .accounts
                    .get_mut(&proposal.account_ref)
                    .ok_or("unknown_account")?;
                if proposal.expected_generation != from_generation
                    || target.alias != proposal.previous_alias
                {
                    return Err("version_conflict");
                }
                target.alias = proposal.alias;
            }
            AdminCommand::SetAccountDisabled {
                account_ref,
                disabled,
            } => {
                let dir = next.dynamic.as_mut().expect("dynamic");
                let account = dir.accounts.get_mut(account_ref).ok_or("unknown_account")?;
                if account.disabled == *disabled {
                    return Err("unchanged");
                }
                if !*disabled
                    && !credential_ready(
                        &account.credential,
                        account.credential_version,
                        account_ref,
                    )
                {
                    return Err("credential_unavailable");
                }
                account.disabled = *disabled;
                let account_snapshot = account.clone();
                Self::bump_enabled_account_grants(
                    c,
                    &mut next.grants,
                    &mut dir.grants,
                    account_ref,
                    &account_snapshot,
                )?;
            }
            AdminCommand::RotateCredential {
                account_ref,
                credential,
            } => {
                if !credential.valid(&caller_tokens, kek_secret) {
                    return Err("credential_unavailable");
                }
                let dir = next.dynamic.as_mut().expect("dynamic");
                let account = dir.accounts.get_mut(account_ref).ok_or("unknown_account")?;
                let new_cred_version = account
                    .credential_version
                    .checked_add(1)
                    .ok_or("state_capacity_exhausted")?;
                if !credential_ready(credential, new_cred_version, account_ref) {
                    return Err("credential_unavailable");
                }
                account.credential = credential.clone();
                account.credential_version = new_cred_version;
                let account_snapshot = account.clone();
                Self::bump_enabled_account_grants(
                    c,
                    &mut next.grants,
                    &mut dir.grants,
                    account_ref,
                    &account_snapshot,
                )?;
            }
            AdminCommand::UpsertGrant {
                grant_ref,
                caller_id,
                account_ref,
                expires_at_unix,
                enabled,
            } => {
                if !bounded(grant_ref, 128)
                    || !bounded(caller_id, 128)
                    || !bounded(account_ref, 128)
                {
                    return Err("invalid_arguments");
                }
                let caller = c
                    .credentials
                    .iter()
                    .find(|cred| cred.caller_id == *caller_id)
                    .ok_or("unknown_caller")?;
                if caller.revoked || now >= caller.expires_at_unix {
                    return Err("caller_unavailable");
                }
                if *expires_at_unix <= now
                    || *expires_at_unix > next.expires
                    || *expires_at_unix > c.expires_at_unix
                    || *expires_at_unix > caller.expires_at_unix
                {
                    return Err("invalid_expiry");
                }
                let dir = next.dynamic.as_mut().expect("dynamic");
                let account = dir.accounts.get(account_ref).ok_or("unknown_account")?;
                if *enabled && account.disabled {
                    return Err("grant_unavailable");
                }
                if let Some(old_high) = next.grants.get(grant_ref).cloned() {
                    // Historical retired/disabled/expired grants cannot be revived in place.
                    let existing = dir
                        .grants
                        .iter_mut()
                        .find(|g| g.grant_ref == *grant_ref)
                        .ok_or("account_grant_retired")?;
                    if !old_high.active || !existing.enabled || now >= existing.expires_at_unix {
                        return Err("account_grant_retired");
                    }
                    if existing.caller_id != *caller_id || existing.account_ref != *account_ref {
                        return Err("grant_scope_immutable");
                    }
                    if *expires_at_unix > existing.expires_at_unix {
                        return Err("grant_expansion_denied");
                    }
                    if existing.expires_at_unix == *expires_at_unix && existing.enabled == *enabled
                    {
                        return Err("unchanged");
                    }
                    let bumped = old_high
                        .version
                        .checked_add(1)
                        .ok_or("grant_capacity_exhausted")?;
                    existing.expires_at_unix = *expires_at_unix;
                    existing.enabled = *enabled;
                    existing.authorization_version = bumped;
                    let digest = Self::dynamic_contract_for(c, account, existing)?;
                    next.grants.insert(
                        grant_ref.clone(),
                        High {
                            version: bumped,
                            digest,
                            active: *enabled,
                        },
                    );
                } else {
                    if next.grants.len() >= 128 || dir.grants.len() >= MAX_ACTIVE_GRANTS {
                        return Err("grant_capacity_exhausted");
                    }
                    let grant = Grant {
                        grant_ref: grant_ref.clone(),
                        caller_id: caller_id.clone(),
                        account_ref: account_ref.clone(),
                        authorization_version: 1,
                        expires_at_unix: *expires_at_unix,
                        enabled: *enabled,
                    };
                    let digest = Self::dynamic_contract_for(c, account, &grant)?;
                    next.grants.insert(
                        grant_ref.clone(),
                        High {
                            version: 1,
                            digest,
                            active: *enabled,
                        },
                    );
                    dir.grants.push(grant);
                }
            }
            AdminCommand::SetGrantEnabled { grant_ref, enabled } => {
                if !bounded(grant_ref, 128) {
                    return Err("invalid_arguments");
                }
                if *enabled {
                    // Once disabled/revoked, a grant_ref is permanently retired; issue a new grant_ref instead.
                    let dir = next.dynamic.as_ref().expect("dynamic");
                    let existing = dir
                        .grants
                        .iter()
                        .find(|g| g.grant_ref == *grant_ref)
                        .ok_or("unknown_grant")?;
                    if existing.enabled {
                        return Err("unchanged");
                    }
                    return Err("account_grant_retired");
                }
                let dir = next.dynamic.as_mut().expect("dynamic");
                let existing = dir
                    .grants
                    .iter_mut()
                    .find(|g| g.grant_ref == *grant_ref)
                    .ok_or("unknown_grant")?;
                if !existing.enabled {
                    return Err("unchanged");
                }
                let account = &dir.accounts[&existing.account_ref];
                let high = next
                    .grants
                    .get_mut(grant_ref)
                    .ok_or("account_state_unknown")?;
                let bumped = high
                    .version
                    .checked_add(1)
                    .ok_or("grant_capacity_exhausted")?;
                existing.enabled = false;
                existing.authorization_version = bumped;
                high.version = bumped;
                high.active = false;
                high.digest = Self::dynamic_contract_for(c, account, existing)?;
            }
        }

        let receipt = StoredAuditReceipt {
            seq,
            operation_id: req.operation_id.clone(),
            request_digest: req_digest,
            actor: actor.to_owned(),
            action: req.command.action(),
            target_ref: req.command.target_ref().to_owned(),
            from_generation,
            to_generation,
            at_unix: now,
        };
        let public = receipt.public();
        {
            let dir = next.dynamic.as_mut().expect("dynamic");
            dir.next_audit_seq = seq.checked_add(1).ok_or("state_capacity_exhausted")?;
            dir.push_receipt(receipt);
        }
        next.generation = to_generation;
        next.encode_checked("state_capacity_exhausted")?;
        *self = next;
        Ok(AdminMutationOutcome::Committed(public))
    }
}
