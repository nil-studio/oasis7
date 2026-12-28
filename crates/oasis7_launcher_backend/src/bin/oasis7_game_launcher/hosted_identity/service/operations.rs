//! Identity ceremony failures, result lookup and cancellation.
use super::super::local_identity::recovery;
use super::*;

impl IdentityService {
    pub(in super::super) fn record_ceremony_failure(
        &mut self,
        key: &str,
        owner: &str,
        now: u64,
    ) -> Result<(), StoreError> {
        self.store.transaction(|tx| {
            let mut c = tx
                .get::<CeremonyRecord>(key)?
                .ok_or_else(|| reject("authentication_failed"))?;
            check_ceremony(&c.value, owner, now)?;
            c.value.failed_attempts += 1;
            if c.value.failed_attempts >= 5 {
                c.value.status = "exhausted".into();
                c.value.server_state = None;
            }
            tx.replace(
                key,
                c.row_version,
                "ceremony",
                c.value.target_account_id.as_deref(),
                ceremony_storage_deadline(&c.value),
                &c.value,
            )
        })
    }

    pub(super) fn operation_status(
        &mut self,
        owner: &str,
        id: &str,
        sid: Option<&str>,
        now: u64,
    ) -> Result<Value, StoreError> {
        let config = &self.config;
        let key = sid.map(|token| session_key(&config.session_key, token));
        self.store.transaction(|tx| {
            let now = now.max(now_ms());
            let current = || {
                let Some(key) = key.as_deref() else {
                    return Ok(None);
                };
                match valid_session(tx, key, config.rp.identity_instance_epoch, now) {
                    Ok(session) => Ok(Some(session)),
                    Err(StoreError::Rejected(code)) if code == "session_expired" => Ok(None),
                    Err(error) => Err(error),
                }
            };
            if let Some(receipt) = tx.get::<OperationReceipt>(&format!("receipt:{id}"))? {
                let first_bind = matches!(
                    receipt.value.kind.as_str(),
                    "local_first_bind" | "register_first_bind"
                );
                let local = matches!(receipt.value.kind.as_str(), "local_enroll" | "local_resume");
                if !first_bind && receipt.value.owner_context_digest != owner {
                    return Err(reject("authentication_failed"));
                }
                if receipt.value.kind == recovery::RETRY_KIND {
                    if receipt.value.operation_id != id {
                        return Err(StoreError::Corrupt);
                    }
                    return recovery::response(&receipt.value, now);
                }
                let mut result = json!({
                    "api_version": 2, "ok": true, "phase": "consumed",
                    "account_retained": true, "next_action": "fresh_authentication"
                });
                if first_bind || local {
                    let matched = current()?.is_some_and(|(account, _)| {
                        receipt.value.result_ids.first() == Some(&account.account_id)
                    });
                    if !matched && receipt.value.owner_context_digest != owner {
                        return Err(reject("authentication_failed"));
                    }
                    result["session_matches"] = json!(matched);
                }
                return Ok(result);
            }
            let c = tx
                .get::<CeremonyRecord>(&format!("ceremony:{id}"))?
                .ok_or_else(|| reject("authentication_failed"))?;
            if c.value.owner_context_digest != owner {
                let matched = current()?.is_some_and(|(account, session)| {
                    (matches!(
                        c.value.kind.as_str(),
                        "local_first_bind" | "register_first_bind"
                    ) && c.value.target_account_id.as_ref() == Some(&account.account_id))
                        || digest(&config.session_key, "action-owner", &session.session_id)
                            == c.value.owner_context_digest
                });
                if !matched {
                    return Err(reject("authentication_failed"));
                }
            }
            let phase = if c.value.status == "pending" && c.value.expires_at <= now {
                "expired"
            } else {
                &c.value.status
            };
            let next_action = match phase {
                "pending" => "retry_original_ceremony",
                "consumed" => "fresh_authentication",
                _ => "start_new_ceremony",
            };
            Ok(json!({
                "api_version": 2, "ok": true, "phase": phase,
                "next_action": next_action
            }))
        })
    }

    pub(super) fn cancel_ceremony(
        &mut self,
        owner: &str,
        id: &str,
        sid: Option<&str>,
        now: u64,
    ) -> Result<Value, StoreError> {
        let action_owner = self
            .session(sid, now)
            .ok()
            .map(|(_, s)| digest(&self.config.session_key, "action-owner", &s.session_id));
        self.store.transaction(|tx| {
            let key = format!("ceremony:{id}");
            let mut c = tx
                .get::<CeremonyRecord>(&key)?
                .ok_or_else(|| reject("authentication_failed"))?;
            if c.value.owner_context_digest != owner
                && action_owner.as_deref() != Some(c.value.owner_context_digest.as_str())
            {
                return Err(reject("authentication_failed"));
            }
            if c.value.status == "pending" {
                c.value.status = "cancelled".into();
                c.value.server_state = None;
                tx.replace(
                    &key,
                    c.row_version,
                    "ceremony",
                    c.value.target_account_id.as_deref(),
                    ceremony_storage_deadline(&c.value),
                    &c.value,
                )?;
            }
            Ok(json!({"api_version":2,"ok":true,"phase":c.value.status}))
        })
    }
}
