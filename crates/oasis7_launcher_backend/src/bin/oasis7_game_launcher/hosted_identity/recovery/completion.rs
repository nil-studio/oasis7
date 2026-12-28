//! Recovery completion WebAuthn ceremony issuance and atomic credential cutover.
use super::*;

impl IdentityService {
    pub(super) fn recovery_completion_options(
        &mut self,
        id: &str,
        owner: &str,
        p: &Value,
        source: &str,
        now: u64,
    ) -> Result<Value, StoreError> {
        let context_id = p["context_id"]
            .as_str()
            .ok_or_else(|| reject("invalid_request"))?;
        let (r, c, email) = self.store.transaction(|tx| {
            let context = recovery_context(tx, context_id, owner, now)?;
            if context.value.recovery_id.as_deref() != Some(id) {
                return Err(reject("authentication_failed"));
            }
            let r = tx
                .get::<RecoveryRequest>(&format!("recovery:{id}"))?
                .ok_or(StoreError::Corrupt)?
                .value;
            let a = tx
                .get::<AccountRecord>(&format!("account:{}", r.account_id))?
                .ok_or(StoreError::Corrupt)?
                .value;
            let e = tx
                .get::<CredentialRecord>(&credential_key(&r.email_credential_id))?
                .ok_or(StoreError::Corrupt)?
                .value;
            check_recovery_state(&r, &a, &e, now)?;
            check_ready(&r, self.email.clock_healthy, now)?;
            let c = tx
                .get::<CredentialRecord>(&credential_key(&r.candidate_credential_id))?
                .ok_or(StoreError::Corrupt)?
                .value;
            Ok((r, c, e))
        })?;
        let address = if let CredentialMaterial::Email {
            encrypted_address, ..
        } = email.public_material
        {
            self.email.decrypt(&encrypted_address)?
        } else {
            return Err(StoreError::Corrupt);
        };
        let otp = self.issue_email_otp(
            "recovery_complete",
            owner,
            &address,
            Some(&r.account_id),
            Some(id),
            source,
            now,
        )?;
        let record = if let CredentialMaterial::WebAuthn { library_record, .. } = c.public_material
        {
            library_record
        } else {
            return Err(StoreError::Corrupt);
        };
        let (options, state) = self
            .webauthn
            .authentication_options(&[record])
            .map_err(|_| reject("authentication_failed"))?;
        let cid = random_token();
        let ceremony = CeremonyRecord {
            ceremony_id: cid.clone(),
            kind: "recovery_complete".into(),
            namespace: self.config.namespace.clone(),
            rp_config_version: self.config.rp.version,
            owner_context_digest: owner.into(),
            target_account_id: Some(r.account_id),
            target_digest: Some(format!("{id}:{}", r.candidate_digest)),
            expires_at: now + 120_000,
            failed_attempts: 0,
            status: "pending".into(),
            server_state: Some(state),
            result_ref: None,
        };
        self.store.transaction(|tx| {
            tx.create(
                &format!("ceremony:{cid}"),
                "ceremony",
                ceremony.target_account_id.as_deref(),
                Some(ceremony.expires_at),
                &ceremony,
            )
        })?;
        Ok(
            json!({"api_version":2,"ok":true,"otp_id":otp["otp_id"],"ceremony_id":cid,"operation_id":cid,"options":options}),
        )
    }
    pub(super) fn recovery_complete(
        &mut self,
        id: &str,
        sid: Option<&str>,
        owner: &str,
        p: &Value,
        now: u64,
    ) -> Result<(Value, Option<String>), StoreError> {
        let (otp_id, code) = otp_fields(p)?;
        let ceremony_id = p["ceremony_id"]
            .as_str()
            .filter(|v| v.len() == 43)
            .ok_or_else(|| reject("invalid_request"))?;
        if p["operation_id"].as_str() != Some(ceremony_id) {
            return Err(reject("invalid_request"));
        }
        let request_digest = digest(
            &self.config.session_key,
            "recovery-response",
            &p.to_string(),
        );
        if let Some(value) = self.committed_identity_receipt(ceremony_id, owner, &request_digest)? {
            return Ok((value, None));
        }
        let r = self.store.transaction(|tx| {
            tx.get::<RecoveryRequest>(&format!("recovery:{id}"))?
                .ok_or_else(|| reject("authentication_failed"))
        })?;
        self.otp_precheck(
            otp_id,
            code,
            "recovery_complete",
            owner,
            Some(&r.value.account_id),
            Some(id),
            now,
        )?;
        let c = self.store.transaction(|tx| {
            tx.get::<CredentialRecord>(&credential_key(&r.value.candidate_credential_id))?
                .ok_or(StoreError::Corrupt)
        })?;
        let ceremony = self.store.transaction(|tx| {
            tx.get::<CeremonyRecord>(&format!("ceremony:{ceremony_id}"))?
                .ok_or_else(|| reject("authentication_failed"))
        })?;
        check_ceremony(&ceremony.value, owner, now)?;
        let target = format!("{id}:{}", r.value.candidate_digest);
        if ceremony.value.kind != "recovery_complete"
            || ceremony.value.target_digest.as_deref() != Some(&target)
        {
            return Err(reject("authentication_failed"));
        }
        let record =
            if let CredentialMaterial::WebAuthn { library_record, .. } = &c.value.public_material {
                library_record
            } else {
                return Err(StoreError::Corrupt);
            };
        let updated = match self.webauthn.finish_authentication(
            &p["response"],
            ceremony
                .value
                .server_state
                .as_ref()
                .ok_or(StoreError::Corrupt)?,
            record,
        ) {
            Ok(updated) => updated,
            Err(_) => {
                self.record_ceremony_failure(&format!("ceremony:{ceremony_id}"), owner, now)?;
                return Err(reject("authentication_failed"));
            }
        };
        let token = random_token();
        let config = &self.config;
        let email = &self.email;
        self.store.transaction(|tx|{if let Some(v)=read_identity_receipt(tx,ceremony_id,owner,&request_digest)?{return Ok((v,None));}let mut r=tx.get::<RecoveryRequest>(&format!("recovery:{id}"))?.ok_or(StoreError::Corrupt)?;let mut a=tx.get::<AccountRecord>(&format!("account:{}",r.value.account_id))?.ok_or(StoreError::Corrupt)?;let e=tx.get::<CredentialRecord>(&credential_key(&r.value.email_credential_id))?.ok_or(StoreError::Corrupt)?.value;check_recovery_state(&r.value,&a.value,&e,now)?;check_ready(&r.value,email.clock_healthy,now)?;let mut candidate=tx.get::<CredentialRecord>(&credential_key(&r.value.candidate_credential_id))?.ok_or(StoreError::Corrupt)?;if candidate.row_version!=c.row_version||candidate.value.state!="recovery_candidate"{return Err(reject("state_changed"));}let mut ceremony=tx.get::<CeremonyRecord>(&format!("ceremony:{ceremony_id}"))?.ok_or(StoreError::Corrupt)?;check_ceremony(&ceremony.value,owner,now)?;let mut otp=read_otp(tx,email,otp_id,code,"recovery_complete",owner,Some(&a.value.account_id),Some(id),now)?;
   for old in active_keys(tx,&a.value.account_id)? {let key=credential_key(&old.credential_record_id);let mut old=tx.get::<CredentialRecord>(&key)?.ok_or(StoreError::Corrupt)?;old.value.state="revoked".into();old.value.version+=1;tx.replace(&key,old.row_version,"credential",Some(&a.value.account_id),None,&old.value)?;}
   candidate.value.state="active".into();candidate.value.version+=1;candidate.value.last_used_at=Some(now);if let CredentialMaterial::WebAuthn{library_record,..}=&mut candidate.value.public_material{*library_record=updated.clone();}tx.replace(&credential_key(&candidate.value.credential_record_id),candidate.row_version,"credential",Some(&a.value.account_id),None,&candidate.value)?;
   let raw_id=if let CredentialMaterial::WebAuthn{credential_id,..}=&candidate.value.public_material{URL_SAFE_NO_PAD.encode(credential_id)}else{return Err(StoreError::Corrupt)};let lkey=format!("lookup:passkey:{raw_id}");let mut lookup=tx.get::<CredentialLookup>(&lkey)?.ok_or(StoreError::Corrupt)?;if lookup.value.credential_record_id!=candidate.value.credential_record_id||lookup.value.state!="recovery_candidate"{return Err(reject("state_changed"));}lookup.value.state="active".into();tx.replace(&lkey,lookup.row_version,"lookup",Some(&a.value.account_id),None,&lookup.value)?;
   a.value.policy_version+=1;a.value.security_epoch+=1;a.value.has_ever_public_key=true;a.value.last_recovery_id=Some(id.into());a.value.last_authenticated_at=Some(now);tx.replace(&format!("account:{}",a.value.account_id),a.row_version,"account",Some(&a.value.account_id),None,&a.value)?;r.value.state="completed".into();r.value.result_ref=Some(a.value.account_id.clone());tx.replace(&format!("recovery:{id}"),r.row_version,"recovery",Some(&a.value.account_id),Some(r.value.expires_at),&r.value)?;consume_otp(tx,&mut otp)?;ceremony.value.status="consumed".into();ceremony.value.server_state=None;tx.replace(&format!("ceremony:{ceremony_id}"),ceremony.row_version,"ceremony",Some(&a.value.account_id),Some(ceremony.value.expires_at),&ceremony.value)?;revoke_superseded_session(tx,&config.session_key,sid,&token,now)?;create_session(tx,config,&a.value,&candidate.value,&token,now)?;let skey=session_key(&config.session_key,&token);let mut s=tx.get::<AccountSession>(&skey)?.ok_or(StoreError::Corrupt)?;s.value.recovery_context=Some(format!("email_recovery:{id}"));tx.replace(&skey,s.row_version,"session",Some(&a.value.account_id),Some(s.value.expires_at),&s.value)?;
   tx.create(&format!("receipt:{ceremony_id}"),"receipt",Some(&a.value.account_id),Some(now+7*DAY),&OperationReceipt{operation_id:ceremony_id.into(),kind:"email_recovery_complete".into(),owner_context_digest:owner.into(),request_digest:digest(&config.session_key,"recovery-response",&p.to_string()),state:"committed".into(),result_ids:vec![a.value.account_id.clone(),id.into()],committed_at:now})?;tx.create(&format!("outbox:recovery-complete:{id}"),"recovery_notice",Some(&a.value.account_id),Some(now+90*DAY),&OutboxEvent{event_id:format!("recovery-complete:{id}"),account_id:a.value.account_id.clone(),event_type:"recovery_completed".into(),state_version:a.value.policy_version,safe_payload:json!({"recovery_id":id}),attempts:0,delivery_state:"pending".into()})?;if let Some(mut notice)=tx.get::<OutboxEvent>(&format!("outbox:recovery-notice:{id}"))?{notice.value.delivery_state="superseded".into();tx.replace(&format!("outbox:recovery-notice:{id}"),notice.row_version,"recovery_notice_done",Some(&a.value.account_id),Some(now+90*DAY),&notice.value)?;}audit(tx,&a.value,"recovery_completed",now)?;Ok((json!({"api_version":2,"ok":true,"phase":"recovery_completed","account":{"account_id":a.value.account_id,"display_name":a.value.display_name},"world":{"state":"not_requested"},"old_sessions_revoked":true}),Some(token)))})
    }
}
