use super::{
    config::{Config, Grant, bounded, key},
    dynamic::{
        AdminCommand, AdminMutationOutcome, AdminMutationRequest, AuditAction, CredentialSource,
        DynamicAccount, DynamicDirectory, MAX_ACCOUNTS, MAX_ACTIVE_GRANTS, MAX_AUDIT_RECEIPTS,
        NonSecretGrantEntry, NonSecretManifestExport, ReceiptLookup, StoredAuditReceipt,
        valid_operation_id,
    },
    metadata::{AliasProposalError, DirectorySnapshot},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub method: String,
    pub grant_ref: Option<String>,
    pub session_ref: Option<String>,
    pub expires_at_unix: Option<u64>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct High {
    version: u64,
    digest: String,
    active: bool,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Session {
    caller: String,
    service_id: String,
    grant_ref: String,
    digest: String,
    issued: u64,
    expires: u64,
    closed: bool,
}

#[derive(Clone, Deserialize, Serialize, Default)]
#[serde(deny_unknown_fields)]
pub struct State {
    version: u32,
    generation: u64,
    policy_digest: String,
    service_id: String,
    max_calls: u64,
    expires: u64,
    retired: BTreeSet<String>,
    grants: BTreeMap<String, High>,
    usage: BTreeMap<String, u64>,
    initialized: BTreeSet<String>,
    sessions: BTreeMap<String, Session>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    admin_csrf_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    dynamic: Option<DynamicDirectory>,
}

impl State {
    pub fn load(raw: &str) -> Result<Self, &'static str> {
        if raw.is_empty() {
            return Ok(Self::default());
        }
        let s: Self = oasis7_agent_api::game::parse_bounded_json(raw.as_bytes(), 65536)
            .map_err(|_| "account_state_unknown")?;
        if !matches!(s.version, 1 | 2)
            || (s.version == 1 && s.dynamic.is_some())
            || (s.version == 2 && s.dynamic.is_none())
            || s.generation == 0
            || !bounded(&s.service_id, 128)
            || !key(&s.policy_digest)
            || s.max_calls == 0
            || s.max_calls > 10000
            || s.expires == 0
            || s.retired.len() > 32
            || s.retired.iter().any(|id| !bounded(id, 128))
            || s.grants.len() > 128
            || s.usage.len() > 128
            || s.sessions.len() > 64
            || s.initialized != s.usage.keys().cloned().collect()
            || s.admin_csrf_key.as_deref().is_some_and(|k| !key(k))
            || s.grants
                .iter()
                .any(|(k, h)| !bounded(k, 128) || h.version == 0 || !key(&h.digest))
            || s.usage.keys().any(|k| !key(k))
            || s.usage.values().any(|n| *n > 10000)
            || s.sessions.iter().any(|(id, v)| {
                !key(id)
                    || v.caller.is_empty()
                    || !bounded(&v.service_id, 128)
                    || !bounded(&v.grant_ref, 128)
                    || v.expires <= v.issued
                    || !key(&v.digest)
            })
        {
            return Err("account_state_unknown");
        }
        if let Some(dir) = &s.dynamic {
            if dir.platform_generation == 0
                || dir.platform_generation >= s.generation
                || !dir.migration_receipt.valid()
                || dir.migration_receipt.action != AuditAction::MigrateFromStatic
                || dir.migration_receipt.seq != 1
                || dir.accounts.len() > MAX_ACCOUNTS
                || dir.grants.len() > MAX_ACTIVE_GRANTS
                || dir.audit.is_empty()
                || dir.audit.len() > MAX_AUDIT_RECEIPTS
            {
                return Err("account_state_unknown");
            }
            let mut identities = BTreeSet::new();
            for (reference, account) in &dir.accounts {
                if !bounded(reference, 128)
                    || !bounded(&account.alias, 128)
                    || !bounded(&account.account_id, 128)
                    || !bounded(&account.provider, 128)
                    || !bounded(&account.environment, 128)
                    || !account.credential.valid(&[], None)
                    || account.credential_version == 0
                    || !identities.insert((
                        account.provider.as_str(),
                        account.environment.as_str(),
                        account.account_id.as_str(),
                    ))
                {
                    return Err("account_state_unknown");
                }
            }
            let mut grant_refs = BTreeSet::new();
            for g in &dir.grants {
                let Some(high) = s.grants.get(&g.grant_ref) else {
                    return Err("account_state_unknown");
                };
                if !bounded(&g.grant_ref, 128)
                    || !bounded(&g.caller_id, 128)
                    || !dir.accounts.contains_key(&g.account_ref)
                    || !grant_refs.insert(&g.grant_ref)
                    || g.authorization_version == 0
                    || g.expires_at_unix == 0
                    || g.expires_at_unix > s.expires
                    || high.version != g.authorization_version
                    || high.active != g.enabled
                {
                    return Err("account_state_unknown");
                }
            }
            let mut prev_seq = 0;
            let mut op_ids = BTreeSet::new();
            for entry in &dir.audit {
                if !entry.valid()
                    || entry.seq <= prev_seq
                    || entry.to_generation > s.generation
                    || !op_ids.insert(entry.operation_id.as_str())
                {
                    return Err("account_state_unknown");
                }
                prev_seq = entry.seq;
            }
            if dir.next_audit_seq <= prev_seq {
                return Err("account_state_unknown");
            }
        }
        Ok(s)
    }

    pub fn encode(&self) -> Result<String, &'static str> {
        self.encode_checked("account_state_unknown")
    }

    fn encode_checked(&self, capacity_err: &'static str) -> Result<String, &'static str> {
        let raw = serde_json::to_string(self).map_err(|_| "account_state_unknown")?;
        if raw.len() > 65536 {
            return Err(capacity_err);
        }
        Self::load(&raw)?;
        Ok(raw)
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn is_dynamic(&self) -> bool {
        self.dynamic.is_some()
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn platform_generation(&self) -> u64 {
        self.dynamic
            .as_ref()
            .map_or(self.generation, |dir| dir.platform_generation)
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn ensure_csrf_key(&mut self, nonce: &str) -> Result<&str, &'static str> {
        if self.admin_csrf_key.is_none() {
            if !key(nonce) {
                return Err("entropy_unavailable");
            }
            let mut next = self.clone();
            next.admin_csrf_key = Some(nonce.to_owned());
            if next.version != 0 {
                next.encode_checked("state_capacity_exhausted")?;
            }
            *self = next;
        }
        Ok(self.admin_csrf_key.as_deref().expect("csrf key set"))
    }

    // dark: #10857
    #[allow(dead_code)]
    pub fn csrf_key(&self) -> Option<&str> {
        self.admin_csrf_key.as_deref()
    }

    pub fn reconcile(&mut self, c: &Config, digest: &str) -> Result<(), &'static str> {
        if self.dynamic.is_some() {
            return self.reconcile_dynamic_platform(c, digest);
        }
        if c.generation < self.generation
            || (c.generation == self.generation && digest != self.policy_digest)
        {
            return Err("account_policy_retired");
        }
        if c.generation == self.generation {
            return Ok(());
        }
        if self.service_id == c.service_id {
            if c.max_calls > self.max_calls || c.expires_at_unix > self.expires {
                return Err("account_budget_expansion_denied");
            }
        } else {
            if self.retired.contains(&c.service_id) {
                return Err("account_service_retired");
            }
            if !self.service_id.is_empty() {
                if self.retired.len() >= 32 {
                    return Err("retired_capacity_exhausted");
                }
                self.retired.insert(self.service_id.clone());
            }
        }
        let mut active = BTreeSet::new();
        for g in &c.grants {
            let digest = c.contract(g)?;
            if self.grants.get(&g.grant_ref).is_some_and(|old| {
                g.authorization_version < old.version
                    || (g.authorization_version == old.version
                        && (!old.active || digest != old.digest))
            }) {
                return Err("account_grant_retired");
            }
            if !self.grants.contains_key(&g.grant_ref) && self.grants.len() >= 128 {
                return Err("grant_capacity_exhausted");
            }
            self.grants.insert(
                g.grant_ref.clone(),
                High {
                    version: g.authorization_version,
                    digest,
                    active: true,
                },
            );
            active.insert(g.grant_ref.clone());
        }
        for (reference, h) in &mut self.grants {
            if !active.contains(reference) {
                h.active = false;
            }
        }
        self.version = 1;
        self.generation = c.generation;
        self.policy_digest = digest.into();
        self.service_id = c.service_id.clone();
        self.max_calls = c.max_calls;
        self.expires = c.expires_at_unix;
        self.encode()?;
        Ok(())
    }

    fn reconcile_dynamic_platform(&mut self, c: &Config, digest: &str) -> Result<(), &'static str> {
        let mut next = self.clone();
        let platform_gen = next.dynamic.as_ref().expect("dynamic").platform_generation;
        if c.generation < platform_gen
            || (c.generation == platform_gen && digest != next.policy_digest)
        {
            return Err("account_policy_retired");
        }
        if c.generation == platform_gen {
            return Ok(());
        }
        if !c.accounts.is_empty() || !c.grants.is_empty() {
            return Err("legacy_static_directory_retired");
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
        if next
            .dynamic
            .as_ref()
            .expect("dynamic")
            .accounts
            .values()
            .any(|a| !a.credential.valid(&caller_tokens, kek_secret))
        {
            return Err("account_configuration_unavailable");
        }
        let same_service = next.service_id == c.service_id;
        if same_service {
            if c.max_calls > next.max_calls || c.expires_at_unix > next.expires {
                return Err("account_budget_expansion_denied");
            }
        } else {
            if next.retired.contains(&c.service_id) {
                return Err("account_service_retired");
            }
            if !next.service_id.is_empty() {
                if next.retired.len() >= 32 {
                    return Err("retired_capacity_exhausted");
                }
                next.retired.insert(next.service_id.clone());
            }
        }
        {
            let dir = next.dynamic.as_mut().expect("dynamic");
            for g in &mut dir.grants {
                let high = next
                    .grants
                    .get_mut(&g.grant_ref)
                    .ok_or("account_state_unknown")?;
                let orig_expires = g.expires_at_unix;
                if g.expires_at_unix > c.expires_at_unix {
                    g.expires_at_unix = c.expires_at_unix;
                }
                if !same_service || !g.enabled {
                    g.enabled = false;
                    high.active = false;
                    continue;
                }
                let caller = c
                    .credentials
                    .iter()
                    .find(|cred| cred.caller_id == g.caller_id);
                match caller {
                    None => {
                        let bumped = high
                            .version
                            .checked_add(1)
                            .ok_or("grant_capacity_exhausted")?;
                        g.enabled = false;
                        g.authorization_version = bumped;
                        high.version = bumped;
                        high.active = false;
                    }
                    Some(cred) => {
                        let account = &dir.accounts[&g.account_ref];
                        if cred.revoked
                            || orig_expires > c.expires_at_unix
                            || orig_expires > cred.expires_at_unix
                        {
                            let bumped = high
                                .version
                                .checked_add(1)
                                .ok_or("grant_capacity_exhausted")?;
                            g.enabled = false;
                            g.authorization_version = bumped;
                            high.version = bumped;
                            high.active = false;
                            high.digest = Self::dynamic_contract_for(c, account, g)?;
                        } else {
                            let candidate_digest = Self::dynamic_contract_for(c, account, g)?;
                            if candidate_digest != high.digest {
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
                    }
                }
            }
            dir.platform_generation = c.generation;
        }
        next.generation = next
            .generation
            .max(c.generation)
            .checked_add(1)
            .ok_or("state_capacity_exhausted")?;
        next.policy_digest = digest.into();
        next.service_id = c.service_id.clone();
        next.max_calls = c.max_calls;
        next.expires = c.expires_at_unix;
        next.encode_checked("state_capacity_exhausted")?;
        *self = next;
        Ok(())
    }

    fn dynamic_contract_for(
        c: &Config,
        a: &DynamicAccount,
        g: &Grant,
    ) -> Result<String, &'static str> {
        let token = a.credential.contract_token();
        c.contract_for(
            g,
            (
                &a.account_id,
                &a.provider,
                &a.environment,
                token.as_ref(),
                a.credential_version,
                a.disabled,
            ),
        )
    }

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
    pub(super) fn directory_snapshot(&self, c: &Config) -> DirectorySnapshot {
        match &self.dynamic {
            Some(dir) => dir.snapshot(self.generation),
            None => DirectorySnapshot::from_config(c),
        }
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(super) fn non_secret_grants(&self, c: &Config) -> Vec<NonSecretGrantEntry> {
        let grants = match &self.dynamic {
            Some(dir) => &dir.grants,
            None => &c.grants,
        };
        grants.iter().map(NonSecretGrantEntry::from).collect()
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(super) fn public_audit_receipts(&self) -> Vec<super::dynamic::AuditReceipt> {
        match &self.dynamic {
            Some(dir) => dir.audit.iter().map(StoredAuditReceipt::public).collect(),
            None => Vec::new(),
        }
    }

    // dark: #10857
    #[allow(dead_code)]
    pub(super) fn export_non_secret_manifest(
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

    fn resolve_environment<'a>(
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
                dir.accounts
                    .get_mut(&proposal.account_ref)
                    .ok_or("unknown_account")?
                    .alias = proposal.alias;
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

    fn effective_service_id<'a>(&'a self, c: &'a Config) -> &'a str {
        if self.service_id.is_empty() {
            &c.service_id
        } else {
            &self.service_id
        }
    }

    fn effective_max_calls(&self, c: &Config) -> u64 {
        if self.max_calls == 0 {
            c.max_calls
        } else {
            self.max_calls
        }
    }

    fn effective_expires(&self, c: &Config) -> u64 {
        if self.expires == 0 {
            c.expires_at_unix
        } else {
            self.expires.min(c.expires_at_unix)
        }
    }

    fn usage_key_for(service_id: &str, caller: &str) -> String {
        blake3::hash(format!("{}:{}:{}", service_id.len(), service_id, caller).as_bytes())
            .to_hex()
            .to_string()
    }

    fn charge(&mut self, c: &Config, caller: &str) -> Result<(), &'static str> {
        let limit = self.effective_max_calls(c);
        let key = Self::usage_key_for(self.effective_service_id(c), caller);
        if self.initialized.contains(&key) && !self.usage.contains_key(&key) {
            return Err("account_state_unknown");
        }
        if !self.initialized.contains(&key) && self.usage.len() >= 128 {
            return Err("usage_capacity_exhausted");
        }
        self.initialized.insert(key.clone());
        let count = self.usage.entry(key).or_default();
        if *count >= limit {
            return Err("call_limit_exhausted");
        }
        *count += 1;
        Ok(())
    }

    fn resolve_grant<'a>(
        &'a self,
        c: &'a Config,
        caller: &str,
        reference: &str,
        now: u64,
    ) -> Result<ResolvedGrant<'a>, &'static str> {
        if let Some(dir) = &self.dynamic {
            let g = dir
                .grants
                .iter()
                .find(|g| {
                    g.grant_ref == reference
                        && g.caller_id == caller
                        && g.enabled
                        && now < g.expires_at_unix
                        && dir
                            .accounts
                            .get(&g.account_ref)
                            .is_some_and(|a| !a.disabled)
                })
                .ok_or("grant_unavailable")?;
            let a = &dir.accounts[&g.account_ref];
            let digest = Self::dynamic_contract_for(c, a, g)?;
            Ok(ResolvedGrant {
                grant: g,
                account_json: json!({
                    "grant_ref": g.grant_ref,
                    "account_ref": g.account_ref,
                    "account_id": a.account_id,
                    "alias": a.alias,
                    "provider": a.provider,
                    "environment": a.environment,
                    "credential_version": a.credential_version,
                }),
                credential: a.credential.clone(),
                credential_version: a.credential_version,
                contract_digest: digest,
            })
        } else {
            let g = c
                .grants
                .iter()
                .find(|g| {
                    g.grant_ref == reference
                        && g.caller_id == caller
                        && g.enabled
                        && now < g.expires_at_unix
                        && !c.accounts[&g.account_ref].disabled
                })
                .ok_or("grant_unavailable")?;
            let a = &c.accounts[&g.account_ref];
            Ok(ResolvedGrant {
                grant: g,
                account_json: json!({
                    "grant_ref": g.grant_ref,
                    "account_ref": g.account_ref,
                    "account_id": a.account_id,
                    "alias": a.alias,
                    "provider": a.provider,
                    "environment": a.environment,
                    "credential_version": a.credential_version,
                }),
                credential: CredentialSource::WorkerSecret {
                    secret_name: a.credential_secret.clone(),
                },
                credential_version: a.credential_version,
                contract_digest: c.contract(g)?,
            })
        }
    }

    pub fn dispatch(
        &mut self,
        c: &Config,
        caller: &str,
        r: &Request,
        now: u64,
        nonce: &str,
        material: impl Fn(&str) -> bool,
    ) -> Result<Value, &'static str> {
        self.dispatch_with_credential(c, caller, r, now, nonce, |cred, _, _| match cred {
            CredentialSource::WorkerSecret { secret_name } => material(secret_name),
            CredentialSource::SealedVault { .. } => false,
        })
    }

    pub fn dispatch_with_credential(
        &mut self,
        c: &Config,
        caller: &str,
        r: &Request,
        now: u64,
        nonce: &str,
        material: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<Value, &'static str> {
        let mut next = self.clone();
        let value = next.apply(c, caller, r, now, nonce, material)?;
        next.encode_checked("state_capacity_exhausted")?;
        *self = next;
        let policy_generation = if self.dynamic.is_some() {
            self.generation
        } else {
            c.generation
        };
        let service_id = self.effective_service_id(c);
        let limit = self.effective_max_calls(c);
        let used = self
            .usage
            .get(&Self::usage_key_for(service_id, caller))
            .copied()
            .unwrap_or(0);
        Ok(json!({
            "policy_generation": policy_generation,
            "result": value,
            "usage": { "used": used, "limit": limit }
        }))
    }

    fn apply(
        &mut self,
        c: &Config,
        caller: &str,
        r: &Request,
        now: u64,
        nonce: &str,
        material: impl Fn(&CredentialSource, u64, &str) -> bool,
    ) -> Result<Value, &'static str> {
        if now >= self.effective_expires(c) {
            return Err("unauthorized");
        }
        let service_id = self.effective_service_id(c).to_owned();
        match r.method.as_str() {
            "accounts" => {
                if r.grant_ref.is_some() || r.session_ref.is_some() || r.expires_at_unix.is_some() {
                    return Err("invalid_arguments");
                }
                let grant_list = match &self.dynamic {
                    Some(dir) => &dir.grants,
                    None => &c.grants,
                };
                let accounts: Vec<_> = grant_list
                    .iter()
                    .filter_map(|g| {
                        self.resolve_grant(c, caller, &g.grant_ref, now)
                            .ok()
                            .map(|res| res.account_json)
                    })
                    .collect();
                self.charge(c, caller)?;
                Ok(json!({ "accounts": accounts }))
            }
            "open" => {
                if r.session_ref.is_some() {
                    return Err("invalid_arguments");
                }
                let resolved = self.resolve_grant(
                    c,
                    caller,
                    r.grant_ref.as_deref().ok_or("grant_unavailable")?,
                    now,
                )?;
                let expires = r.expires_at_unix.ok_or("invalid_expiry")?;
                let credential = c
                    .credentials
                    .iter()
                    .find(|v| v.caller_id == caller && !v.revoked && now < v.expires_at_unix)
                    .ok_or("unauthorized")?;
                if expires <= now
                    || expires > resolved.grant.expires_at_unix
                    || expires > credential.expires_at_unix
                    || expires > self.effective_expires(c)
                {
                    return Err("invalid_expiry");
                }
                if !material(
                    &resolved.credential,
                    resolved.credential_version,
                    &resolved.grant.account_ref,
                ) {
                    return Err("credential_unavailable");
                }
                if self.sessions.len() >= 64 {
                    return Err("session_capacity_exhausted");
                }
                if !key(nonce) || self.sessions.contains_key(nonce) {
                    return Err("session_unavailable");
                }
                let account_json = resolved.account_json.clone();
                let grant_ref = resolved.grant.grant_ref.clone();
                let digest = resolved.contract_digest;
                self.charge(c, caller)?;
                self.sessions.insert(
                    nonce.into(),
                    Session {
                        caller: caller.into(),
                        service_id,
                        grant_ref,
                        digest,
                        issued: now,
                        expires,
                        closed: false,
                    },
                );
                Ok(json!({
                    "session_ref": nonce,
                    "account": account_json,
                    "expires_at_unix": expires
                }))
            }
            "describe" | "close" => {
                if r.grant_ref.is_some() || r.expires_at_unix.is_some() {
                    return Err("invalid_arguments");
                }
                let reference = r.session_ref.as_deref().ok_or("session_unavailable")?;
                let s = self
                    .sessions
                    .get(reference)
                    .ok_or("session_unavailable")?
                    .clone();
                if s.caller != caller
                    || s.service_id != service_id
                    || s.closed
                    || now < s.issued
                    || now >= s.expires
                {
                    return Err("session_unavailable");
                }
                let resolved = self.resolve_grant(c, caller, &s.grant_ref, now)?;
                if s.digest != resolved.contract_digest {
                    return Err("session_scope_denied");
                }
                if r.method == "close" {
                    self.sessions
                        .get_mut(reference)
                        .ok_or("session_unavailable")?
                        .closed = true;
                    Ok(json!({ "closed": true }))
                } else {
                    let value = resolved.account_json;
                    self.charge(c, caller)?;
                    Ok(value)
                }
            }
            _ => Err("method_unavailable"),
        }
    }
}

struct ResolvedGrant<'a> {
    grant: &'a Grant,
    account_json: Value,
    credential: CredentialSource,
    credential_version: u64,
    contract_digest: String,
}
