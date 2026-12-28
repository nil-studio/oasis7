//! WebAuthn registration/authentication ceremony handlers and session/quota helpers.

use super::*;

impl IdentityService {
    fn guard_new_account_session(
        &mut self,
        sid: Option<&str>,
        has_sid_cookie: bool,
        now: u64,
    ) -> Result<(), StoreError> {
        if !self.config.registration_enabled {
            return Err(reject("registration_closed"));
        }
        // Validate any residual __Host-oasis7_sid against authoritative session
        // records rather than rejecting on cookie presence alone or silently clearing it.
        if has_sid_cookie || sid.is_some() {
            return match self.session(sid, now) {
                Ok(_) => Err(reject("already_authenticated")),
                Err(error) => Err(error),
            };
        }
        Ok(())
    }
    pub(super) fn registration_options(
        &mut self,
        browser: &super::super::local_identity::RequestContext<'_>,
        has_sid_cookie: bool,
        p: &Value,
    ) -> Result<Value, StoreError> {
        let (owner, sid, source, now) = (
            browser.owner_digest,
            browser.sid,
            browser.source,
            browser.now,
        );
        let intent = p["intent"].as_str().unwrap_or("new_account");
        let (account_id, handle, name, action, existing) = if intent == "new_account" {
            self.guard_new_account_session(sid, has_sid_cookie, now)?;
            let id = format!("account-{}", random_token());
            let handle = uuid::Uuid::new_v4();
            let name = format!("玩家 {}", &id[id.len() - 6..]);
            (id, handle, name, None, vec![])
        } else if intent == "bind" {
            let (a, s) = self.session(sid, now)?;
            let action_id = p["action_id"]
                .as_str()
                .ok_or_else(|| reject("reauth_required"))?
                .to_owned();
            let existing = self.store.transaction(|tx| {
                let action = authorized_action(tx, &action_id, &a, &s, "bind", None, now)?;
                let keys = active_keys(tx, &a.account_id)?;
                if keys.len() >= 10 {
                    return Err(reject("credential_limit"));
                }
                let _ = action;
                Ok(keys
                    .into_iter()
                    .filter_map(|c| {
                        if let CredentialMaterial::WebAuthn { library_record, .. } =
                            c.public_material
                        {
                            Some(library_record)
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>())
            })?;
            (
                a.account_id,
                uuid::Uuid::from_slice(&a.user_handle).map_err(|_| StoreError::Corrupt)?,
                a.display_name,
                Some(action_id),
                existing,
            )
        } else {
            return Err(reject("unsupported_intent"));
        };
        let (options, state) = self
            .webauthn
            .registration_options(&handle.to_string(), &name, &existing)
            .map_err(|_| reject("authentication_failed"))?;
        let id = random_token();
        let mut ceremony = CeremonyRecord {
            ceremony_id: id.clone(),
            kind: format!("register_{intent}"),
            namespace: self.config.namespace.clone(),
            rp_config_version: self.config.rp.version,
            owner_context_digest: owner.into(),
            target_account_id: Some(account_id),
            target_digest: action,
            expires_at: now + 120_000,
            failed_attempts: 0,
            status: "pending".into(),
            server_state: Some(state),
            result_ref: None,
        };
        // Immutable registration identity lives alongside server verifier state, never client supplied.
        ceremony.server_state =
            Some(json!({"webauthn":ceremony.server_state,"handle":handle.to_string(),"name":name}));
        let secret = self.config.session_key;
        self.store.transaction(|tx| {
            consume_quota(
                tx,
                "register-source",
                &digest(&secret, "source", source),
                now,
                60_000,
                60,
            )?;
            consume_quota(tx, "register-total", "deployment", now, 60_000, 300)?;
            tx.create(
                &format!("ceremony:{id}"),
                "ceremony",
                ceremony.target_account_id.as_deref(),
                Some(ceremony.expires_at),
                &ceremony,
            )
        })?;
        Ok(
            json!({"api_version":2,"ok":true,"ceremony_id":id,"operation_id":id,"options":options,"expires_at":ceremony.expires_at}),
        )
    }
    pub(super) fn authentication_options(
        &mut self,
        owner: &str,
        p: &Value,
        source: &str,
        now: u64,
    ) -> Result<Value, StoreError> {
        if p["intent"]
            .as_str()
            .is_some_and(|v| v != "login" && v != "switch_account")
        {
            return Err(reject("invalid_request"));
        }
        let (options, state) = self
            .webauthn
            .authentication_options(&[])
            .map_err(|_| reject("authentication_failed"))?;
        let id = random_token();
        let ceremony = CeremonyRecord {
            ceremony_id: id.clone(),
            kind: "authenticate".into(),
            namespace: self.config.namespace.clone(),
            rp_config_version: self.config.rp.version,
            owner_context_digest: owner.into(),
            target_account_id: None,
            target_digest: None,
            expires_at: now + 120_000,
            failed_attempts: 0,
            status: "pending".into(),
            server_state: Some(state),
            result_ref: None,
        };
        let secret = self.config.session_key;
        self.store.transaction(|tx| {
            consume_quota(
                tx,
                "login-source",
                &digest(&secret, "source", source),
                now,
                60_000,
                60,
            )?;
            consume_quota(tx, "login-total", "deployment", now, 60_000, 300)?;
            tx.create(
                &format!("ceremony:{id}"),
                "ceremony",
                None,
                Some(ceremony.expires_at),
                &ceremony,
            )
        })?;
        Ok(
            json!({"api_version":2,"ok":true,"ceremony_id":id,"operation_id":id,"options":options,"expires_at":ceremony.expires_at}),
        )
    }
    pub(super) fn complete(
        &mut self,
        browser: &super::super::local_identity::RequestContext<'_>,
        has_sid_cookie: bool,
        p: &Value,
        registering: bool,
    ) -> Result<(Value, Option<String>), StoreError> {
        let (owner, sid, source, now) = (
            browser.owner_digest,
            browser.sid,
            browser.source,
            browser.now,
        );
        let id = p["ceremony_id"]
            .as_str()
            .filter(|v| v.len() == 43)
            .ok_or_else(|| reject("invalid_request"))?;
        if p["operation_id"].as_str() != Some(id) {
            return Err(reject("invalid_request"));
        }
        let key = format!("ceremony:{id}");
        let response_digest = digest(
            &self.config.session_key,
            "response",
            &p["response"].to_string(),
        );
        if let Some(receipt) = self
            .store
            .transaction(|tx| tx.get::<OperationReceipt>(&format!("receipt:{id}")))?
        {
            if receipt.value.owner_context_digest != owner
                || receipt.value.request_digest != response_digest
            {
                return Err(reject("idempotency_conflict"));
            }
            return Ok((
                json!({"api_version":2,"ok":true,"phase":"operation_committed","account_retained":true,"next_action":"fresh_authentication"}),
                None,
            ));
        }
        let ceremony = self
            .store
            .transaction(|tx| {
                tx.get::<CeremonyRecord>(&key)?
                    .ok_or_else(|| reject("authentication_failed"))
            })?
            .value;
        check_ceremony(&ceremony, owner, now)?;
        if registering != ceremony.kind.starts_with("register_") {
            return Err(reject("authentication_failed"));
        }
        if ceremony.kind == "register_first_bind" {
            return self.finish_first_bind(browser, ceremony, &p["response"], &response_digest);
        }
        if ceremony.kind == "register_new_account" {
            self.guard_new_account_session(sid, has_sid_cookie, now)?;
        }
        let response = &p["response"];
        let mut verified_credential_version = None;
        let verification = (|| -> Result<Value, StoreError> {
            if registering {
                self.webauthn
                    .finish_registration(
                        response,
                        &ceremony.server_state.as_ref().ok_or(StoreError::Corrupt)?["webauthn"],
                    )
                    .map_err(|_| reject("authentication_failed"))
            } else {
                let (handle, raw_id) = self
                    .webauthn
                    .identify_authentication(response)
                    .map_err(|_| reject("authentication_failed"))?;
                let lookup_key = format!("lookup:passkey:{raw_id}");
                let stored = self.store.transaction(|tx| {
                    let l = tx
                        .get::<CredentialLookup>(&lookup_key)?
                        .ok_or_else(|| reject("authentication_failed"))?
                        .value;
                    tx.get::<CredentialRecord>(&credential_key(&l.credential_record_id))?
                        .ok_or_else(|| reject("authentication_failed"))
                })?;
                verified_credential_version = Some(stored.row_version);
                let c = stored.value;
                match &c.public_material {
                    CredentialMaterial::WebAuthn {
                        library_record,
                        user_handle,
                        ..
                    } if uuid::Uuid::from_slice(user_handle)
                        .is_ok_and(|u| u.to_string() == handle) =>
                    {
                        self.webauthn
                            .finish_authentication(
                                response,
                                ceremony.server_state.as_ref().ok_or(StoreError::Corrupt)?,
                                library_record,
                            )
                            .map_err(|_| reject("authentication_failed"))
                    }
                    _ => Err(reject("authentication_failed")),
                }
            }
        })();
        let record = match verification {
            Ok(record) => record,
            Err(error) => {
                if matches!(&error,StoreError::Rejected(code) if code=="authentication_failed") {
                    self.record_ceremony_failure(&key, owner, now)?;
                }
                return Err(error);
            }
        };
        let raw_id = self
            .webauthn
            .credential_id(&record)
            .map_err(|_| reject("authentication_failed"))?;
        let raw_bytes = URL_SAFE_NO_PAD
            .decode(&raw_id)
            .map_err(|_| reject("authentication_failed"))?;
        let token = random_token();
        let secret = self.config.session_key;
        let bound_session = if ceremony.kind == "register_bind" {
            Some(self.session(sid, now)?)
        } else {
            None
        };
        let config = &self.config;
        self.store.transaction(|tx|{
            let mut c=tx.get::<CeremonyRecord>(&key)?.ok_or_else(||reject("authentication_failed"))?;check_ceremony(&c.value,owner,now)?;
            let lookup_key=format!("lookup:passkey:{raw_id}");
            let (mut account,mut credential,account_version,credential_version)=if registering {
                if tx.get::<CredentialLookup>(&lookup_key)?.is_some(){return Err(reject("credential_conflict"));}
                let state=c.value.server_state.as_ref().ok_or(StoreError::Corrupt)?;
                let handle=uuid::Uuid::parse_str(state["handle"].as_str().ok_or(StoreError::Corrupt)?).map_err(|_|StoreError::Corrupt)?.as_bytes().to_vec();
                let account_id=c.value.target_account_id.as_ref().ok_or(StoreError::Corrupt)?.clone();
                let (a,av)=if let Some((a,_s))=&bound_session {let current=valid_session(tx,&session_key(&secret,sid.ok_or_else(||reject("session_expired"))?),config.rp.identity_instance_epoch,now)?;if current.0.account_id!=a.account_id{return Err(reject("state_changed"));}let aid=c.value.target_digest.as_ref().ok_or(StoreError::Corrupt)?;let mut action=authorized_action(tx,aid,&current.0,&current.1,"bind",None,now)?;if active_keys(tx,&a.account_id)?.len()>=10{return Err(reject("credential_limit"));}action.value.state="consumed".into();tx.replace(&format!("action:{aid}"),action.row_version,"action",Some(&a.account_id),Some(action.value.expires_at),&action.value)?;let a=tx.get::<AccountRecord>(&account_key(&account_id))?.ok_or(StoreError::Corrupt)?;(a.value,Some(a.row_version))}else{
                    if !config.registration_enabled{return Err(reject("registration_closed"));}
                    consume_quota(tx,"accounts-source",&digest(&secret,"source",source),now,3_600_000,10)?;consume_quota(tx,"accounts-total","deployment",now,DAY,100)?;
                    (AccountRecord {account_id:account_id.clone(),user_handle:handle.clone(),display_name:state["name"].as_str().ok_or(StoreError::Corrupt)?.into(),status:"active".into(),policy_version:1,security_epoch:1,has_ever_public_key:true,created_at:now,last_authenticated_at:Some(now),last_recovery_id:None},None)
                };
                let cred_id=random_token();let credential=CredentialRecord {credential_record_id:cred_id.clone(),account_id:account_id.clone(),state:"active".into(),version:1,label:"通行密钥".into(),created_at:now,last_used_at:Some(now),public_material:CredentialMaterial::WebAuthn{rp_id:config.rp.rp_id.clone(),credential_id:raw_bytes.clone(),user_handle:handle,library_record:record.clone(),library_record_version:1},registered_via:if av.is_some(){"public_key"}else{"new_account"}.into()};
                tx.create(&lookup_key,"lookup",Some(&account_id),None,&CredentialLookup{scope:config.rp.rp_id.clone(),key_digest:blake3::hash(&raw_bytes).to_hex().to_string(),canonical_key:raw_bytes.clone(),credential_record_id:cred_id,account_id:account_id.clone(),state:"active".into()})?;
                (a,credential,av,None)
            }else{
                let l=tx.get::<CredentialLookup>(&lookup_key)?.ok_or_else(||reject("authentication_failed"))?.value;
                if l.state!="active"||l.canonical_key!=raw_bytes{return Err(reject("authentication_failed"));}
                let c=tx.get::<CredentialRecord>(&credential_key(&l.credential_record_id))?.ok_or(StoreError::Corrupt)?;
                if Some(c.row_version)!=verified_credential_version{return Err(reject("state_changed"));}
                let a=tx.get::<AccountRecord>(&account_key(&l.account_id))?.ok_or(StoreError::Corrupt)?;
                (a.value,c.value,Some(a.row_version),Some(c.row_version))
            };
            if account.status!="active"||credential.state!="active"{return Err(reject("authentication_failed"));}
            if let CredentialMaterial::WebAuthn{library_record,..}=&mut credential.public_material{*library_record=record.clone();}
            account.last_authenticated_at=Some(now);account.has_ever_public_key=true;if bound_session.is_some(){account.policy_version+=1;}
            credential.last_used_at=Some(now);
            if let Some(v)=account_version{tx.replace(&account_key(&account.account_id),v,"account",Some(&account.account_id),None,&account)?;}else{tx.create(&account_key(&account.account_id),"account",Some(&account.account_id),None,&account)?;}
            if let Some(v)=credential_version{tx.replace(&credential_key(&credential.credential_record_id),v,"credential",Some(&account.account_id),None,&credential)?;}else{tx.create(&credential_key(&credential.credential_record_id),"credential",Some(&account.account_id),None,&credential)?;}
            let session_id=if bound_session.is_some(){None}else{revoke_superseded_session(tx,&config.session_key,sid,&token,now)?;Some(create_session(tx,config,&account,&credential,&token,now)?)};
            c.value.status="consumed".into();c.value.server_state=None;c.value.result_ref=Some(account.account_id.clone());tx.replace(&key,c.row_version,"ceremony",Some(&account.account_id),Some(ceremony_storage_expiry(&c.value)),&c.value)?;
            tx.create(&format!("receipt:{id}"),"receipt",Some(&account.account_id),Some(now+7*DAY),&OperationReceipt{operation_id:id.into(),kind:ceremony.kind.clone(),owner_context_digest:owner.into(),request_digest:response_digest.clone(),state:"committed".into(),result_ids:vec![account.account_id.clone()],committed_at:now})?;
            audit(tx,&account,"credential_authenticated",now)?;
            Ok((json!({"api_version":2,"ok":true,"phase":if registering{"account_registered"}else{"authenticated"},"account":{"account_id":account.account_id,"display_name":account.display_name},"world":{"state":"not_requested"}}),session_id.map(|_|token.clone())))
        })
    }
}

pub(in super::super) fn valid_session(
    tx: &IdentityTransaction<'_>,
    key: &str,
    epoch: u64,
    now: u64,
) -> Result<(AccountRecord, AccountSession), StoreError> {
    let s = tx
        .get::<AccountSession>(key)?
        .ok_or_else(|| reject("session_expired"))?
        .value;
    let a = tx
        .get::<AccountRecord>(&account_key(&s.account_id))?
        .ok_or(StoreError::Corrupt)?
        .value;
    let c = tx
        .get::<CredentialRecord>(&credential_key(&s.origin_credential_id))?
        .ok_or(StoreError::Corrupt)?
        .value;
    if s.revoked_at.is_some()
        || s.expires_at <= now
        || s.idle_expires_at <= now
        || s.identity_instance_epoch != epoch
        || a.account_id != s.account_id
        || a.status != "active"
        || a.security_epoch != s.issued_security_epoch
        || c.account_id != a.account_id
        || c.state != "active"
        || c.version != s.origin_credential_version
    {
        return Err(reject("session_expired"));
    }
    Ok((a, s))
}
pub(in super::super) fn active_keys(
    tx: &IdentityTransaction<'_>,
    account: &str,
) -> Result<Vec<CredentialRecord>, StoreError> {
    Ok(tx
        .all::<CredentialRecord>("credential", Some(account))?
        .into_iter()
        .map(|(_, v)| v.value)
        .filter(|v| v.state == "active" && v.public_material.is_public_key())
        .collect())
}
pub(in super::super) fn check_ceremony(
    c: &CeremonyRecord,
    owner: &str,
    now: u64,
) -> Result<(), StoreError> {
    if c.owner_context_digest != owner || c.status != "pending" || c.failed_attempts >= 5 {
        return Err(reject("authentication_failed"));
    }
    if c.expires_at <= now {
        return Err(reject("ceremony_expired"));
    }
    Ok(())
}
pub(in super::super) fn authorized_action(
    tx: &IdentityTransaction<'_>,
    id: &str,
    a: &AccountRecord,
    s: &AccountSession,
    kind: &str,
    target: Option<&str>,
    now: u64,
) -> Result<super::super::store::Versioned<SensitiveAction>, StoreError> {
    let action = tx
        .get::<SensitiveAction>(&format!("action:{id}"))?
        .ok_or_else(|| reject("reauth_required"))?;
    let v = &action.value;
    if v.account_id != a.account_id
        || v.session_id != s.session_id
        || v.action_type != kind
        || target.is_some_and(|t| v.target_digest != t)
        || v.account_policy_version != a.policy_version
        || v.expires_at <= now
        || v.state != "authorized"
    {
        return Err(reject("reauth_required"));
    }
    let proof = tx
        .get::<CredentialRecord>(&credential_key(
            v.proof_credential_id
                .as_deref()
                .ok_or_else(|| reject("reauth_required"))?,
        ))?
        .ok_or(StoreError::Corrupt)?
        .value;
    if proof.state != "active"
        || proof.account_id != a.account_id
        || !(proof.public_material.is_public_key()
            || (!a.has_ever_public_key
                && kind != "freeze"
                && matches!(proof.public_material, CredentialMaterial::Email { .. })))
    {
        return Err(reject("reauth_required"));
    }
    Ok(action)
}
pub(in super::super) fn create_session(
    tx: &mut IdentityTransaction<'_>,
    config: &IdentityConfig,
    a: &AccountRecord,
    c: &CredentialRecord,
    token: &str,
    now: u64,
) -> Result<String, StoreError> {
    let id = random_token();
    let token_digest = digest(&config.session_key, "session", token);
    let s = AccountSession {
        session_id: id.clone(),
        token_digest,
        account_id: a.account_id.clone(),
        origin_credential_id: c.credential_record_id.clone(),
        origin_credential_version: c.version,
        issued_security_epoch: a.security_epoch,
        identity_instance_epoch: config.rp.identity_instance_epoch,
        auth_method: match c.public_material {
            CredentialMaterial::WebAuthn { .. } => "webauthn",
            CredentialMaterial::NativeKey { .. } => "native_key",
            CredentialMaterial::BrowserLocalEd25519 { .. } => "browser_local",
            CredentialMaterial::Email { .. } => "email",
        }
        .into(),
        auth_time: now,
        expires_at: now + 30 * DAY,
        idle_expires_at: now + 7 * DAY,
        revoked_at: None,
        recovery_context: None,
        csrf_digest: digest(&config.session_key, "csrf", token),
    };
    tx.create(
        &session_key(&config.session_key, token),
        "session",
        Some(&a.account_id),
        Some(s.expires_at),
        &s,
    )?;
    Ok(id)
}
pub(in super::super) fn audit(
    tx: &mut IdentityTransaction<'_>,
    a: &AccountRecord,
    kind: &str,
    now: u64,
) -> Result<(), StoreError> {
    let id = random_token();
    tx.create(
        &format!("outbox:{id}"),
        "outbox",
        Some(&a.account_id),
        Some(now + 90 * DAY),
        &OutboxEvent {
            event_id: id,
            account_id: a.account_id.clone(),
            event_type: kind.into(),
            state_version: a.policy_version,
            safe_payload: json!({"at":now}),
            attempts: 0,
            delivery_state: "pending".into(),
        },
    )
}
pub(in super::super) fn consume_quota(
    tx: &mut IdentityTransaction<'_>,
    kind: &str,
    subject: &str,
    now: u64,
    window: u64,
    limit: u64,
) -> Result<(), StoreError> {
    let start = now / window * window;
    let key = format!("quota:{kind}:{subject}:{start}");
    let old = tx.get::<QuotaRecord>(&key)?;
    let mut q = old
        .as_ref()
        .map(|v| v.value.clone())
        .unwrap_or(QuotaRecord {
            bucket: key.clone(),
            window_start: start,
            count: 0,
        });
    if q.count >= limit {
        return Err(reject("rate_limited"));
    }
    q.count += 1;
    if let Some(v) = old {
        tx.replace(&key, v.row_version, "quota", None, Some(start + window), &q)
    } else {
        tx.create(&key, "quota", None, Some(start + window), &q)
    }
}

pub(in super::super) fn revoke_superseded_session(
    tx: &mut IdentityTransaction<'_>,
    secret: &[u8; 32],
    old_sid: Option<&str>,
    new_token: &str,
    now: u64,
) -> Result<(), StoreError> {
    let Some(old) = old_sid.filter(|s| *s != new_token) else {
        return Ok(());
    };
    let key = session_key(secret, old);
    if let Some(mut s) = tx.get::<AccountSession>(&key)?
        && s.value.revoked_at.is_none()
    {
        s.value.revoked_at = Some(now);
        tx.replace(
            &key,
            s.row_version,
            "session",
            Some(&s.value.account_id),
            Some(s.value.expires_at),
            &s.value,
        )?;
    }
    Ok(())
}
