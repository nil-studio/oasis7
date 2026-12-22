//! Browser-local account proofs. There is no world admission or public route in this module.
use super::{
    config::IdentityConfig,
    digest,
    model::*,
    native_key::lookup_key,
    random_token, reject,
    service::{
        IdentityService, audit, check_ceremony, consume_quota, create_session, credential_key,
    },
    store::{IdentityTransaction, StoreError, Versioned},
};
use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

#[cfg(test)]
#[path = "local_identity_tests.rs"]
mod tests;

#[path = "local_identity_first_bind.rs"]
mod first_bind;

#[path = "local_identity_recovery.rs"]
pub(super) mod recovery;

const SCOPE: &str = "browser-local:ed25519:v1";
const DAY: u64 = 86_400_000;

// Values originate in the HTTP adapter after origin, cookie and CSRF checks.
// No client-provided object is deserialized into the server context.
pub(super) struct RequestContext<'a> {
    pub owner_digest: &'a str,
    pub origin: &'a str,
    pub source: &'a str,
    pub sid: Option<&'a str>,
    pub enrollment_enabled: bool,
    pub now: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Intent {
    Enroll,
    Resume,
    FirstBind,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    enrollment_operation_id: Option<String>,
    intent: Intent,
    public_key: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Complete {
    operation_id: String,
    signature: String,
}

// Account-scoped extension in the same IdentityStore transaction. Absence is
// always protected, including every pre-existing account. First binding must
// atomically retire this marker and advance the account policy version.
#[derive(Serialize, Deserialize)]
struct LocalOnly {
    credential_id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Challenge {
    intent: Intent,
    origin: String,
    namespace: String,
    public_key: String,
    operation_id: String,
    nonce: String,
}

#[derive(Serialize, Deserialize)]
struct Pending {
    enrollment_operation_id: Option<String>,
    generation: Option<recovery::Generation>,
    challenge: Challenge,
    source_digest: String,
    identity_epoch: u64,
    resume: Option<ResumeFence>,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
struct ResumeFence {
    account_id: String,
    credential_id: String,
    credential_version: u64,
    policy_version: u64,
    security_epoch: u64,
}

// Derived from the same unambiguous encoding that partitions IdentityStore.
pub(super) fn browser_namespace(config: &IdentityConfig) -> String {
    blake3::hash(config.namespace.key().as_bytes())
        .to_hex()
        .to_string()
}

fn lower_hex<const N: usize>(s: &str) -> Result<[u8; N], StoreError> {
    if s.len() != 2 * N || s.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(reject("invalid_request"));
    }
    let mut bytes = [0; N];
    hex::decode_to_slice(s, &mut bytes).map_err(|_| reject("invalid_request"))?;
    Ok(bytes)
}

fn public_key(s: &str) -> Result<VerifyingKey, StoreError> {
    let key =
        VerifyingKey::from_bytes(&lower_hex::<32>(s)?).map_err(|_| reject("invalid_request"))?;
    if key.is_weak() {
        return Err(reject("invalid_request"));
    }
    Ok(key)
}

fn check_origin(config: &IdentityConfig, origin: &str) -> Result<(), StoreError> {
    if !origin.starts_with("https://")
        || !config.rp.allowed_origins.iter().any(|x| x == origin)
        || !url::Url::parse(origin).is_ok_and(|url| url.origin().ascii_serialization() == origin)
    {
        return Err(reject("authentication_failed"));
    }
    Ok(())
}

impl Challenge {
    fn message(&self) -> Result<Vec<u8>, StoreError> {
        serde_json::to_vec(&(
            "oasis7.local-identity.v1",
            self.intent,
            &self.origin,
            &self.namespace,
            &self.public_key,
            &self.operation_id,
            &self.nonce,
        ))
        .map_err(|_| StoreError::Corrupt)
    }

    fn verify(&self, signature: &str) -> Result<[u8; 32], StoreError> {
        let key = public_key(&self.public_key)?;
        let sig = Signature::from_bytes(&lower_hex::<64>(signature)?);
        key.verify_strict(&self.message()?, &sig)
            .map_err(|_| reject("authentication_failed"))?;
        Ok(key.to_bytes())
    }
}

type LocalAccount = (Versioned<AccountRecord>, Versioned<CredentialRecord>);

fn load_local(
    tx: &IdentityTransaction<'_>,
    key: &[u8; 32],
    origin: &str,
    namespace: &str,
) -> Result<Option<LocalAccount>, StoreError> {
    let Some(index) = tx.get::<CredentialLookup>(&lookup_key(key))? else {
        return Ok(None);
    };
    let lookup = index.value;
    if lookup.scope != SCOPE
        || lookup.state != "active"
        || lookup.canonical_key.as_slice() != key.as_slice()
        || lookup.key_digest != blake3::hash(key).to_hex().as_str()
    {
        return Ok(None);
    }
    let account_id = &lookup.account_id;
    let Some(marker) = tx.get::<LocalOnly>(&format!("local-only:{account_id}"))? else {
        return Ok(None);
    };
    if marker.value.credential_id != lookup.credential_record_id {
        return Ok(None);
    }
    let account = tx
        .get::<AccountRecord>(&format!("account:{account_id}"))?
        .ok_or(StoreError::Corrupt)?;
    let cred = tx
        .get::<CredentialRecord>(&credential_key(&lookup.credential_record_id))?
        .ok_or(StoreError::Corrupt)?;
    if account.value.status != "active"
        || account.value.account_id != *account_id
        || !account.value.has_ever_public_key
        || cred.value.account_id != *account_id
        || cred.value.state != "active"
        || cred.value.credential_record_id != lookup.credential_record_id
        || !matches!(
            &cred.value.public_material,
            CredentialMaterial::BrowserLocalEd25519 {
                public_key, origin: audience, namespace: domain, protocol_version: 1
            } if public_key == key && audience == origin && domain == namespace
        )
    {
        return Ok(None);
    }
    Ok(Some((account, cred)))
}

fn fence(account: &AccountRecord, cred: &CredentialRecord) -> ResumeFence {
    ResumeFence {
        account_id: account.account_id.clone(),
        credential_id: cred.credential_record_id.clone(),
        credential_version: cred.version,
        policy_version: account.policy_version,
        security_epoch: account.security_epoch,
    }
}

impl IdentityService {
    pub(super) fn local_options(
        &mut self,
        ctx: &RequestContext<'_>,
        body: Value,
    ) -> Result<Value, StoreError> {
        let config = &self.config;
        check_origin(config, ctx.origin)?;
        if body["intent"] == "first_bind" && ctx.sid.is_some() {
            return self.first_bind_options(ctx, body);
        }
        if ctx.sid.is_some() {
            return Err(reject("already_authenticated"));
        }
        let recovering = body.get("enrollment_operation_id").is_some();
        let request: Options =
            serde_json::from_value(body).map_err(|_| reject("invalid_request"))?;
        if recovering
            && (request.intent != Intent::Resume
                || !request
                    .enrollment_operation_id
                    .as_deref()
                    .is_some_and(recovery::valid_id))
        {
            return Err(reject("invalid_request"));
        }
        if request.intent == Intent::FirstBind {
            // Separate authenticated action. This service never upgrades a session.
            return Err(reject("unsupported_intent"));
        }
        if request.intent == Intent::Enroll
            && !(ctx.enrollment_enabled && config.registration_enabled)
        {
            return Err(reject("registration_closed"));
        }
        let key = public_key(&request.public_key)?.to_bytes();
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce)
            .map_err(|_| StoreError::Unavailable("random source unavailable".into()))?;
        let op = random_token();
        let challenge = Challenge {
            intent: request.intent,
            origin: ctx.origin.into(),
            namespace: browser_namespace(config),
            public_key: request.public_key,
            operation_id: op.clone(),
            nonce: hex::encode(nonce),
        };
        let expires_at = ctx.now + 120_000;
        let source_digest = digest(&config.session_key, "source", ctx.source);
        self.store.transaction(|tx| {
            let enrolling = request.intent == Intent::Enroll;
            let (source, total) = if enrolling {
                ("register-source", "register-total")
            } else {
                ("local-login-source", "local-login-total")
            };
            consume_quota(tx, source, &source_digest, ctx.now, 60_000, 60)?;
            consume_quota(tx, total, "deployment", ctx.now, 60_000, 300)?;
            let resume = if enrolling {
                None
            } else {
                load_local(tx, &key, ctx.origin, &challenge.namespace)?
                    .map(|(a, c)| fence(&a.value, &c.value))
            };
            let account = if enrolling {
                Some(format!("account-{}", random_token()))
            } else {
                resume.as_ref().map(|f| f.account_id.clone())
            };
            let generation = recovery::generation(tx, &challenge, recovering, ctx.now, expires_at)?;
            let target_digest = enrolling.then(|| recovery::enrollment_target(&challenge));
            let state = Pending {
                enrollment_operation_id: request.enrollment_operation_id,
                generation,
                challenge,
                source_digest,
                identity_epoch: config.rp.identity_instance_epoch,
                resume,
            };
            let record = CeremonyRecord {
                ceremony_id: op.clone(),
                kind: if enrolling {
                    "local_enroll"
                } else {
                    "local_resume"
                }
                .into(),
                namespace: config.namespace.clone(),
                rp_config_version: config.rp.version,
                owner_context_digest: ctx.owner_digest.into(),
                target_account_id: account,
                target_digest,
                expires_at,
                failed_attempts: 0,
                status: "pending".into(),
                server_state: Some(serde_json::to_value(&state).map_err(|_| StoreError::Corrupt)?),
                result_ref: None,
            };
            tx.create(
                &format!("ceremony:{op}"),
                "ceremony",
                record.target_account_id.as_deref(),
                Some(super::service::ceremony_storage_expiry(&record)),
                &record,
            )?;
            Ok(json!({
                "api_version": 2, "ok": true, "challenge": state.challenge, "expires_at": expires_at
            }))
        })
    }

    pub(super) fn local_complete(
        &mut self,
        ctx: &RequestContext<'_>,
        body: Value,
    ) -> Result<(Value, Option<String>), StoreError> {
        check_origin(&self.config, ctx.origin)?;
        let proof: Complete =
            serde_json::from_value(body).map_err(|_| reject("invalid_request"))?;
        let op = &proof.operation_id;
        if op.len() != 43
            || !op
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        {
            return Err(reject("invalid_request"));
        }
        let request_digest = digest(
            &self.config.session_key,
            "local-identity-complete-v1",
            &serde_json::to_string(&(ctx.origin, op, &proof.signature))
                .map_err(|_| StoreError::Corrupt)?,
        );
        let ckey = format!("ceremony:{op}");
        if ctx.sid.is_some()
            && self.store.transaction(|tx| {
                Ok(tx
                    .get::<CeremonyRecord>(&ckey)?
                    .is_some_and(|row| row.value.kind == "local_first_bind"))
            })?
        {
            return self.complete_first_proof(ctx, &proof, &request_digest);
        }
        enum Attempt {
            Replay(Value),
            Pending(Box<Versioned<CeremonyRecord>>),
        }
        let original = self.store.transaction(|tx| {
            if let Some(response) = replay(tx, op, ctx.owner_digest, &request_digest, ctx.now)? {
                return Ok(Attempt::Replay(response));
            }
            if ctx.sid.is_some() {
                return Err(reject("already_authenticated"));
            }
            let c = tx
                .get::<CeremonyRecord>(&ckey)?
                .ok_or_else(|| reject("authentication_failed"))?;
            check_ceremony(&c.value, ctx.owner_digest, ctx.now)?;
            Ok(Attempt::Pending(Box::new(c)))
        })?;
        let original = match original {
            Attempt::Replay(response) => return Ok((response, None)),
            Attempt::Pending(c) => c,
        };
        let pending = validate_pending(&original.value, &self.config, ctx, op)?;
        let key = match pending.challenge.verify(&proof.signature) {
            Ok(key) => key,
            Err(error) => {
                self.record_ceremony_failure(&ckey, ctx.owner_digest, ctx.now)?;
                return Err(error);
            }
        };
        let config = &self.config;
        self.store.transaction(|tx| {
            if let Some(response) = replay(tx, op, ctx.owner_digest, &request_digest, ctx.now)? {
                return Ok((response, None));
            }
            let mut current = tx
                .get::<CeremonyRecord>(&ckey)?
                .ok_or(StoreError::Corrupt)?;
            if current.row_version != original.row_version {
                return Err(reject("state_changed"));
            }
            let now = if pending.enrollment_operation_id.is_some() {
                ctx.now.max(super::now_ms())
            } else {
                ctx.now
            };
            check_ceremony(&current.value, ctx.owner_digest, now)?;
            let Some(account_id) = current.value.target_account_id.as_deref() else {
                return recovery::confirm_absence(tx, current, &pending, &key, request_digest, now);
            };
            let (account, credential) = match pending.challenge.intent {
                Intent::Enroll => {
                    if !(config.registration_enabled && ctx.enrollment_enabled) {
                        return Err(reject("registration_closed"));
                    }
                    let registered = enroll(tx, &pending, account_id, &key, now)?;
                    if let Some(entry) = &self.participant_entry {
                        super::participant_entry::registration_journal::start(
                            tx, entry, config, account_id,
                        )?;
                    }
                    registered
                }
                Intent::Resume => resume(tx, &pending, account_id, &key, now)?,
                Intent::FirstBind => return Err(reject("unsupported_intent")),
            };
            let token = random_token();
            create_session(tx, config, &account, &credential, &token, now)?;
            current.value.status = "consumed".into();
            current.value.server_state = None;
            current.value.result_ref = Some(account.account_id.clone());
            tx.replace(
                &ckey,
                current.row_version,
                "ceremony",
                Some(&account.account_id),
                Some(super::service::ceremony_storage_expiry(&current.value)),
                &current.value,
            )?;
            tx.create(
                &format!("receipt:{op}"),
                "receipt",
                Some(&account.account_id),
                Some(now + 7 * DAY),
                &OperationReceipt {
                    operation_id: op.clone(),
                    kind: current.value.kind,
                    owner_context_digest: ctx.owner_digest.into(),
                    request_digest,
                    state: "committed".into(),
                    result_ids: vec![account.account_id.clone()],
                    committed_at: now,
                },
            )?;
            audit(tx, &account, "credential_authenticated", now)?;
            Ok((
                json!({
                    "api_version": 2, "ok": true, "phase": "authenticated",
                    "account": {
                        "account_id": account.account_id,
                        "display_name": account.display_name,
                        "protection": "local_only",
                    },
                    "world": { "state": "not_requested" }
                }),
                Some(token),
            ))
        })
    }
}

fn validate_pending(
    ceremony: &CeremonyRecord,
    config: &IdentityConfig,
    ctx: &RequestContext<'_>,
    op: &str,
) -> Result<Pending, StoreError> {
    if !matches!(ceremony.kind.as_str(), "local_enroll" | "local_resume")
        || ceremony.ceremony_id != op
        || ceremony.namespace != config.namespace
        || ceremony.rp_config_version != config.rp.version
    {
        return Err(reject("authentication_failed"));
    }
    let pending: Pending =
        serde_json::from_value(ceremony.server_state.clone().ok_or(StoreError::Corrupt)?)
            .map_err(|_| StoreError::Corrupt)?;
    let challenge = &pending.challenge;
    if !matches!(
        (ceremony.kind.as_str(), challenge.intent),
        ("local_enroll", Intent::Enroll) | ("local_resume", Intent::Resume)
    ) || challenge.operation_id != op
        || challenge.origin != ctx.origin
        || challenge.namespace != browser_namespace(config)
        || pending.identity_epoch != config.rp.identity_instance_epoch
        || lower_hex::<32>(&challenge.nonce).is_err()
    {
        return Err(reject("authentication_failed"));
    }
    Ok(pending)
}

fn replay(
    tx: &IdentityTransaction<'_>,
    op: &str,
    owner: &str,
    request_digest: &str,
    now: u64,
) -> Result<Option<Value>, StoreError> {
    let Some(receipt) = tx.get::<OperationReceipt>(&format!("receipt:{op}"))? else {
        return Ok(None);
    };
    let r = receipt.value;
    if !matches!(
        r.kind.as_str(),
        "local_enroll" | "local_resume" | "local_first_bind" | recovery::RETRY_KIND
    ) || r.operation_id != op
        || r.state != "committed"
        || r.owner_context_digest != owner
        || r.request_digest != request_digest
    {
        return Err(reject("idempotency_conflict"));
    }
    if r.kind == recovery::RETRY_KIND {
        return recovery::response(&r, now.max(super::now_ms())).map(Some);
    }
    Ok(Some(json!({
        "api_version": 2, "ok": true, "phase": "operation_committed",
        "next_action": "fresh_authentication"
    })))
}

fn enroll(
    tx: &mut IdentityTransaction<'_>,
    state: &Pending,
    account_id: &str,
    key: &[u8; 32],
    now: u64,
) -> Result<(AccountRecord, CredentialRecord), StoreError> {
    let index = lookup_key(key);
    if tx.get::<CredentialLookup>(&index)?.is_some() {
        return Err(reject("credential_conflict"));
    }
    recovery::check_generation(tx, state, now)?;
    consume_quota(
        tx,
        "accounts-source",
        &state.source_digest,
        now,
        3_600_000,
        10,
    )?;
    consume_quota(tx, "accounts-total", "deployment", now, DAY, 100)?;
    let display = account_id
        .get(account_id.len().saturating_sub(6)..)
        .ok_or(StoreError::Corrupt)?;
    let account = AccountRecord {
        account_id: account_id.into(),
        user_handle: uuid::Uuid::new_v4().as_bytes().to_vec(),
        display_name: format!("玩家 {display}"),
        status: "active".into(),
        policy_version: 1,
        security_epoch: 1,
        has_ever_public_key: true,
        created_at: now,
        last_authenticated_at: Some(now),
        last_recovery_id: None,
    };
    let id = random_token();
    let credential = CredentialRecord {
        credential_record_id: id.clone(),
        account_id: account_id.into(),
        state: "active".into(),
        version: 1,
        label: "本机身份".into(),
        created_at: now,
        last_used_at: Some(now),
        public_material: CredentialMaterial::BrowserLocalEd25519 {
            public_key: *key,
            origin: state.challenge.origin.clone(),
            namespace: state.challenge.namespace.clone(),
            protocol_version: 1,
        },
        registered_via: "browser_local".into(),
    };
    tx.create(
        &format!("account:{account_id}"),
        "account",
        Some(account_id),
        None,
        &account,
    )?;
    tx.create(
        &credential_key(&id),
        "credential",
        Some(account_id),
        None,
        &credential,
    )?;
    tx.create(
        &index,
        "lookup",
        Some(account_id),
        None,
        &CredentialLookup {
            scope: SCOPE.into(),
            key_digest: blake3::hash(key).to_hex().to_string(),
            canonical_key: key.to_vec(),
            credential_record_id: id.clone(),
            account_id: account_id.into(),
            state: "active".into(),
        },
    )?;
    tx.create(
        &format!("local-only:{account_id}"),
        "local_only",
        Some(account_id),
        None,
        &LocalOnly { credential_id: id },
    )?;
    Ok((account, credential))
}

fn resume(
    tx: &mut IdentityTransaction<'_>,
    state: &Pending,
    account_id: &str,
    key: &[u8; 32],
    now: u64,
) -> Result<(AccountRecord, CredentialRecord), StoreError> {
    let c = &state.challenge;
    let (mut a, mut cred) = load_local(tx, key, &c.origin, &c.namespace)?
        .ok_or_else(|| reject("authentication_failed"))?;
    if a.value.account_id != account_id
        || state.resume.as_ref() != Some(&fence(&a.value, &cred.value))
    {
        return Err(reject("state_changed"));
    }
    a.value.last_authenticated_at = Some(now);
    cred.value.last_used_at = Some(now);
    tx.replace(
        &format!("account:{account_id}"),
        a.row_version,
        "account",
        Some(account_id),
        None,
        &a.value,
    )?;
    tx.replace(
        &credential_key(&cred.value.credential_record_id),
        cred.row_version,
        "credential",
        Some(account_id),
        None,
        &cred.value,
    )?;
    Ok((a.value, cred.value))
}
