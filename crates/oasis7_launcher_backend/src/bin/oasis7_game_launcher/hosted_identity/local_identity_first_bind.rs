//! First protection authorizes a single registration on the current local account.
//! No generic reauthentication, world grant or account creation occurs here.
use super::super::{
    service::{active_keys, ceremony_storage_expiry, session_key, valid_session},
    webauthn::WebAuthnAdapter,
};
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

const LOCAL: &str = "local_first_bind";
const REGISTER: &str = "register_first_bind";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FirstOptions {
    action_id: String,
    intent: Intent,
    public_key: String,
}

struct Device {
    account: Versioned<AccountRecord>,
    session: AccountSession,
    key: [u8; 32],
    target: String,
}

fn required() -> StoreError {
    reject("reauth_required")
}

fn device(
    tx: &IdentityTransaction<'_>,
    config: &IdentityConfig,
    ctx: &RequestContext<'_>,
) -> Result<Device, StoreError> {
    check_origin(config, ctx.origin)?;
    let key = session_key(&config.session_key, ctx.sid.ok_or_else(required)?);
    let (a, s) = valid_session(tx, &key, config.rp.identity_instance_epoch, ctx.now)?;
    if s.auth_method != "browser_local" {
        return Err(required());
    }
    let cred = tx
        .get::<CredentialRecord>(&credential_key(&s.origin_credential_id))?
        .ok_or(StoreError::Corrupt)?;
    let CredentialMaterial::BrowserLocalEd25519 { public_key, .. } = cred.value.public_material
    else {
        return Err(required());
    };
    let (account, local) = load_local(tx, &public_key, ctx.origin, &browser_namespace(config))?
        .ok_or_else(required)?;
    if account.value.account_id != a.account_id
        || local.value.credential_record_id != s.origin_credential_id
        || !active_keys(tx, &a.account_id)?.is_empty()
    {
        return Err(required());
    }
    let target = digest(
        &config.session_key,
        "first-passkey-v1",
        &serde_json::to_string(&(
            &config.namespace,
            config.rp.version,
            config.rp.identity_instance_epoch,
            ctx.owner_digest,
            ctx.origin,
            &a.account_id,
            &a.user_handle,
            a.security_epoch,
            a.policy_version,
            &s.session_id,
            &s.origin_credential_id,
            s.origin_credential_version,
            public_key,
        ))
        .map_err(|_| StoreError::Corrupt)?,
    );
    Ok(Device {
        account,
        session: s,
        key: public_key,
        target,
    })
}

impl Device {
    fn action(
        &self,
        tx: &IdentityTransaction<'_>,
        id: &str,
        stage: &str,
        now: u64,
    ) -> Result<Versioned<SensitiveAction>, StoreError> {
        let action = tx
            .get::<SensitiveAction>(&format!("action:{id}"))?
            .ok_or_else(required)?;
        let v = &action.value;
        if v.action_id != id
            || v.action_type != "first_bind"
            || v.state != stage
            || v.target_digest != self.target
            || v.account_id != self.account.value.account_id
            || v.account_policy_version != self.account.value.policy_version
            || v.session_id != self.session.session_id
            || v.expires_at <= now
        {
            return Err(required());
        }
        if (stage == "local_proved" || stage.starts_with("local_registration:"))
            && (v.proof_credential_id.as_ref() != Some(&self.session.origin_credential_id)
                || v.proof_time
                    .is_none_or(|t| t > now || t.saturating_add(120_000) <= now))
        {
            return Err(required());
        }
        Ok(action)
    }
}

fn transition(
    tx: &mut IdentityTransaction<'_>,
    mut row: Versioned<SensitiveAction>,
    stage: String,
) -> Result<(), StoreError> {
    let action = &mut row.value;
    action.state = stage;
    tx.replace(
        &format!("action:{}", action.action_id),
        row.row_version,
        "action",
        Some(&action.account_id),
        Some(action.expires_at),
        action,
    )
}

fn stage_ceremony(
    tx: &mut IdentityTransaction<'_>,
    config: &IdentityConfig,
    ctx: &RequestContext<'_>,
    action: Versioned<SensitiveAction>,
    id: &str,
    kind: &str,
    state: Value,
) -> Result<u64, StoreError> {
    consume_quota(
        tx,
        "local-bind-source",
        &digest(&config.session_key, "source", ctx.source),
        ctx.now,
        60_000,
        60,
    )?;
    consume_quota(tx, "local-bind-total", "deployment", ctx.now, 60_000, 300)?;
    let v = &action.value;
    let mut expires_at = v.expires_at.min(ctx.now + 120_000);
    if let Some(t) = v.proof_time {
        expires_at = expires_at.min(t + 120_000)
    }
    let ceremony = CeremonyRecord {
        ceremony_id: id.into(),
        kind: kind.into(),
        namespace: config.namespace.clone(),
        rp_config_version: config.rp.version,
        owner_context_digest: ctx.owner_digest.into(),
        target_account_id: Some(v.account_id.clone()),
        target_digest: Some(v.action_id.clone()),
        expires_at,
        failed_attempts: 0,
        status: "pending".into(),
        server_state: Some(state),
        result_ref: None,
    };
    tx.create(
        &format!("ceremony:{id}"),
        "ceremony",
        Some(&v.account_id),
        Some(ceremony_storage_expiry(&ceremony)),
        &ceremony,
    )?;
    let next = if kind == LOCAL {
        "local_challenge"
    } else {
        "local_registration"
    };
    transition(tx, action, format!("{next}:{id}"))?;
    Ok(expires_at)
}

type PendingBind = (
    Device,
    Versioned<SensitiveAction>,
    Versioned<CeremonyRecord>,
);

fn pending(
    tx: &IdentityTransaction<'_>,
    config: &IdentityConfig,
    ctx: &RequestContext<'_>,
    id: &str,
    kind: &str,
) -> Result<PendingBind, StoreError> {
    let c = tx
        .get::<CeremonyRecord>(&format!("ceremony:{id}"))?
        .ok_or_else(required)?;
    check_ceremony(&c.value, ctx.owner_digest, ctx.now)?;
    let d = device(tx, config, ctx)?;
    if c.value.ceremony_id != id
        || c.value.kind != kind
        || c.value.namespace != config.namespace
        || c.value.rp_config_version != config.rp.version
        || c.value.target_account_id.as_ref() != Some(&d.account.value.account_id)
    {
        return Err(required());
    }
    let stage = if kind == LOCAL {
        "local_challenge"
    } else {
        "local_registration"
    };
    let a = d.action(
        tx,
        c.value.target_digest.as_deref().ok_or_else(required)?,
        &format!("{stage}:{id}"),
        ctx.now,
    )?;
    Ok((d, a, c))
}

fn consume(
    tx: &mut IdentityTransaction<'_>,
    mut row: Versioned<CeremonyRecord>,
    request_digest: &str,
    now: u64,
) -> Result<(), StoreError> {
    let c = &mut row.value;
    let id = &c.ceremony_id;
    let account = c.target_account_id.as_deref().ok_or(StoreError::Corrupt)?;
    c.status = "consumed".into();
    c.server_state = None;
    c.result_ref = Some(account.into());
    tx.replace(
        &format!("ceremony:{id}"),
        row.row_version,
        "ceremony",
        Some(account),
        Some(ceremony_storage_expiry(c)),
        c,
    )?;
    tx.create(
        &format!("receipt:{id}"),
        "receipt",
        Some(account),
        Some(now + 7 * DAY),
        &OperationReceipt {
            operation_id: id.clone(),
            kind: c.kind.clone(),
            owner_context_digest: c.owner_context_digest.clone(),
            request_digest: request_digest.into(),
            state: "committed".into(),
            result_ids: vec![account.into()],
            committed_at: now,
        },
    )
}

impl IdentityService {
    pub(in super::super) fn browser_session(
        &mut self,
        sid: Option<&str>,
        now: u64,
        csrf: &str,
    ) -> Result<Value, StoreError> {
        let config = &self.config;
        let key = session_key(
            &config.session_key,
            sid.ok_or_else(|| reject("session_expired"))?,
        );
        self.store.transaction(|tx| {
            let now = now.max(super::super::now_ms());
            let (a, s) = valid_session(tx, &key, config.rp.identity_instance_epoch, now)?;
            let marker = tx.get::<LocalOnly>(&format!("local-only:{}", a.account_id))?;
            // Read protection and pending state in the same transaction. After GC
            // the original request cannot become eligible again.
            let first_bind_pending = marker.is_some()
                && tx
                    .all::<CeremonyRecord>("ceremony", Some(&a.account_id))?
                    .into_iter()
                    .any(|(_, c)| {
                        matches!(c.value.kind.as_str(), LOCAL | REGISTER)
                            && c.value.status == "pending"
                            && c.value.expires_at > now
                    });
            let protection = if marker.is_some() {
                "local_only"
            } else {
                "protected"
            };
            let result = json!({
                "api_version":2,"ok":true,"csrf_token":csrf,
                "account":{
                    "account_id":a.account_id,"display_name":a.display_name,
                    "protection":protection,"first_bind_pending":first_bind_pending
                },
                "authentication":{"state":"authenticated","method":s.auth_method},
                "world":{"state":"not_requested"}
            });
            Ok(result)
        })
    }

    pub(in super::super) fn first_bind_action(
        &mut self,
        ctx: &RequestContext<'_>,
        p: &Value,
    ) -> Result<Value, StoreError> {
        if p != &json!({"action_type":"first_bind"}) {
            return Err(reject("invalid_request"));
        }
        let config = &self.config;
        self.store.transaction(|tx| {
            let d = device(tx, config, ctx)?;
            let account = &d.account.value;
            consume_quota(
                tx,
                "actions-account",
                &account.account_id,
                ctx.now,
                60_000,
                30,
            )?;
            let id = random_token();
            let action = SensitiveAction {
                action_id: id.clone(),
                account_id: account.account_id.clone(),
                session_id: d.session.session_id,
                action_type: "first_bind".into(),
                target_digest: d.target,
                account_policy_version: account.policy_version,
                proof_credential_id: None,
                proof_time: None,
                expires_at: ctx.now + 300_000,
                state: "local_pending".into(),
            };
            tx.create(
                &format!("action:{id}"),
                "action",
                Some(&account.account_id),
                Some(action.expires_at),
                &action,
            )?;
            Ok(json!({"api_version":2,"ok":true,"action_id":id,"expires_at":action.expires_at}))
        })
    }

    pub(super) fn first_bind_options(
        &mut self,
        ctx: &RequestContext<'_>,
        p: Value,
    ) -> Result<Value, StoreError> {
        let req: FirstOptions = serde_json::from_value(p).map_err(|_| reject("invalid_request"))?;
        let config = &self.config;
        let key = public_key(&req.public_key)?.to_bytes();
        let mut nonce = [0; 32];
        getrandom::fill(&mut nonce)
            .map_err(|_| StoreError::Unavailable("random source unavailable".into()))?;
        self.store.transaction(|tx| {
            let d = device(tx, config, ctx)?;
            if key != d.key || req.intent != Intent::FirstBind {
                return Err(required());
            }
            let action = d.action(tx, &req.action_id, "local_pending", ctx.now)?;
            let challenge = Challenge {
                intent: req.intent,
                origin: ctx.origin.into(),
                namespace: browser_namespace(config),
                public_key: req.public_key,
                operation_id: random_token(),
                nonce: hex::encode(nonce),
            };
            let expires_at = stage_ceremony(
                tx,
                config,
                ctx,
                action,
                &challenge.operation_id,
                LOCAL,
                json!(challenge),
            )?;
            Ok(json!({"api_version":2,"ok":true,"challenge":challenge,"expires_at":expires_at}))
        })
    }

    pub(super) fn complete_first_proof(
        &mut self,
        ctx: &RequestContext<'_>,
        p: &Complete,
        request_digest: &str,
    ) -> Result<(Value, Option<String>), StoreError> {
        let id = &p.operation_id;
        let config = &self.config;
        let result = self.store.transaction(|tx| {
            if let Some(response) = replay(tx, id, ctx.owner_digest, request_digest, ctx.now)? {
                return Ok((response, None));
            }
            let ctx = &RequestContext {
                now: ctx.now.max(super::super::now_ms()),
                ..*ctx
            };
            let (d, mut action, c) = pending(tx, config, ctx, id, LOCAL)?;
            let challenge: Challenge =
                serde_json::from_value(c.value.server_state.clone().ok_or(StoreError::Corrupt)?)
                    .map_err(|_| StoreError::Corrupt)?;
            if challenge.intent != Intent::FirstBind
                || challenge.operation_id != *id
                || challenge.origin != ctx.origin
                || challenge.namespace != browser_namespace(config)
                || challenge.verify(&p.signature)? != d.key
            {
                return Err(reject("authentication_failed"));
            }
            action.value.proof_credential_id = Some(d.session.origin_credential_id);
            action.value.proof_time = Some(ctx.now);
            let aid = action.value.action_id.clone();
            transition(tx, action, "local_proved".into())?;
            consume(tx, c, request_digest, ctx.now)?;
            audit(tx, &d.account.value, "first_bind_authorized", ctx.now)?;
            Ok((
                json!({"api_version":2,"ok":true,"phase":"first_bind_authorized","action_id":aid}),
                None,
            ))
        });
        if matches!(&result,Err(StoreError::Rejected(code)) if code=="authentication_failed" || code=="invalid_request")
        {
            self.record_ceremony_failure(&format!("ceremony:{id}"), ctx.owner_digest, ctx.now)?;
        }
        result
    }

    pub(in super::super) fn first_bind_registration(
        &mut self,
        ctx: &RequestContext<'_>,
        p: &Value,
    ) -> Result<Value, StoreError> {
        let aid = p["action_id"].as_str().ok_or_else(required)?;
        if p != &json!({"intent":"first_bind","action_id":aid}) {
            return Err(reject("invalid_request"));
        }
        let config = &self.config;
        self.store.transaction(|tx| {
            let d = device(tx, config, ctx)?;
            let action = d.action(tx, aid, "local_proved", ctx.now)?;
            let a = &d.account.value;
            let handle = uuid::Uuid::from_slice(&a.user_handle).map_err(|_| StoreError::Corrupt)?;
            let (options, state) = self
                .webauthn
                .registration_options(&handle.to_string(), &a.display_name, &[])
                .map_err(|_| reject("authentication_failed"))?;
            let id = random_token();
            let expires_at = stage_ceremony(
                tx,
                config,
                ctx,
                action,
                &id,
                REGISTER,
                json!({"webauthn":state,"handle":handle.to_string(),"origin":ctx.origin}),
            )?;
            let reply = json!({
                "api_version":2,"ok":true,"ceremony_id":id,"operation_id":id,
                "options":options,"expires_at":expires_at
            });
            Ok(reply)
        })
    }

    pub(in super::super) fn finish_first_bind(
        &mut self,
        ctx: &RequestContext<'_>,
        original: CeremonyRecord,
        response: &Value,
        request_digest: &str,
    ) -> Result<(Value, Option<String>), StoreError> {
        let id = &original.ceremony_id;
        let state = original.server_state.as_ref().ok_or(StoreError::Corrupt)?;
        if state["origin"] != ctx.origin {
            return Err(required());
        }
        check_origin(&self.config, ctx.origin)?;
        // Restrict the verifier to this device's origin even if the RP has several.
        let verifier = WebAuthnAdapter::new(&self.config.rp.rp_id, &[ctx.origin.into()])
            .map_err(|_| reject("authentication_failed"))?;
        let record = verifier
            .finish_registration(response, &state["webauthn"])
            .map_err(|_| reject("authentication_failed"));
        let record = match record {
            Ok(r) => r,
            Err(e) => {
                self.record_ceremony_failure(&format!("ceremony:{id}"), ctx.owner_digest, ctx.now)?;
                return Err(e);
            }
        };
        let raw_id = verifier
            .credential_id(&record)
            .map_err(|_| StoreError::Corrupt)?;
        let config = &self.config;
        self.store.transaction(|tx| {
            let ctx = &RequestContext {
                now: ctx.now.max(super::super::now_ms()),
                ..*ctx
            };
            let (mut d, action, c) = pending(tx, config, ctx, id, REGISTER)?;
            let account = &mut d.account.value;
            let handle =
                uuid::Uuid::from_slice(&account.user_handle).map_err(|_| StoreError::Corrupt)?;
            if c.value.server_state != original.server_state
                || state["handle"] != handle.to_string()
                || c.value.target_digest != original.target_digest
                || c.value.target_account_id != original.target_account_id
            {
                return Err(required());
            }
            let lookup = format!("lookup:passkey:{raw_id}");
            if tx.get::<CredentialLookup>(&lookup)?.is_some() {
                return Err(reject("credential_conflict"));
            }
            let raw = URL_SAFE_NO_PAD
                .decode(&raw_id)
                .map_err(|_| StoreError::Corrupt)?;
            let aid = &account.account_id;
            let cred_id = random_token();
            let credential = CredentialRecord {
                credential_record_id: cred_id.clone(),
                account_id: aid.clone(),
                state: "active".into(),
                version: 1,
                label: "通行密钥".into(),
                created_at: ctx.now,
                last_used_at: Some(ctx.now),
                registered_via: "first_bind".into(),
                public_material: CredentialMaterial::WebAuthn {
                    rp_id: config.rp.rp_id.clone(),
                    credential_id: raw.clone(),
                    user_handle: account.user_handle.clone(),
                    library_record: record,
                    library_record_version: 1,
                },
            };
            tx.create(
                &lookup,
                "lookup",
                Some(aid),
                None,
                &CredentialLookup {
                    scope: config.rp.rp_id.clone(),
                    key_digest: blake3::hash(&raw).to_hex().to_string(),
                    canonical_key: raw,
                    credential_record_id: cred_id.clone(),
                    account_id: aid.clone(),
                    state: "active".into(),
                },
            )?;
            tx.create(
                &credential_key(&cred_id),
                "credential",
                Some(aid),
                None,
                &credential,
            )?;
            let marker_key = format!("local-only:{aid}");
            let marker = tx.get::<LocalOnly>(&marker_key)?.ok_or_else(required)?;
            tx.delete(&marker_key, marker.row_version)?;
            account.policy_version = account
                .policy_version
                .checked_add(1)
                .ok_or(StoreError::Corrupt)?;
            tx.replace(
                &format!("account:{aid}"),
                d.account.row_version,
                "account",
                Some(aid),
                None,
                account,
            )?;
            let (token, ttl) = rotate(tx, config, ctx, d.session)?;
            transition(tx, action, "consumed".into())?;
            consume(tx, c, request_digest, ctx.now)?;
            audit(tx, account, "first_passkey_bound", ctx.now)?;
            let result = json!({
                "api_version":2,"ok":true,"phase":"account_protected",
                "account":{
                    "account_id":aid,"display_name":account.display_name,"protection":"protected"
                },
                "session_max_age":ttl,"world":{"state":"not_requested"}
            });
            Ok((result, Some(token)))
        })
    }
}

// Removing the marker blocks new logins. Retain the active source/version only so that
// the current world lease and its ordinary revocation checks keep working.
fn rotate(
    tx: &mut IdentityTransaction<'_>,
    config: &IdentityConfig,
    ctx: &RequestContext<'_>,
    mut session: AccountSession,
) -> Result<(String, u64), StoreError> {
    let account = &session.account_id;
    let old = session_key(&config.session_key, ctx.sid.ok_or_else(required)?);
    let row = tx.get::<AccountSession>(&old)?.ok_or_else(required)?;
    for (key, mut peer) in tx.all::<AccountSession>("session", Some(account))? {
        if key != old
            && peer.value.origin_credential_id == session.origin_credential_id
            && peer.value.revoked_at.is_none()
        {
            peer.value.revoked_at = Some(ctx.now);
            tx.replace(
                &key,
                peer.row_version,
                "session",
                Some(account),
                Some(peer.value.expires_at),
                &peer.value,
            )?;
        }
    }
    tx.delete(&old, row.row_version)?;
    let token = random_token();
    session.token_digest = digest(&config.session_key, "session", &token);
    session.csrf_digest = digest(&config.session_key, "csrf", &token);
    tx.create(
        &session_key(&config.session_key, &token),
        "session",
        Some(account),
        Some(session.expires_at),
        &session,
    )?;
    let ttl = (session.expires_at.min(session.idle_expires_at) - ctx.now) / 1000;
    Ok((token, ttl))
}
