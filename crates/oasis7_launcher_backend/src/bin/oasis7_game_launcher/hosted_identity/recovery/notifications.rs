//! Outbox retry and SMTP acceptance tracking for account recovery notifications.
use super::*;

impl IdentityService {
    /// Called by the bounded background worker, never by a GET request.
    pub(in super::super) fn retry_recovery_notifications(
        &mut self,
        now: u64,
    ) -> Result<(), StoreError> {
        if !self.email.available() {
            return Ok(());
        }
        let next = self.store.transaction(|tx| {
            Ok(tx
                .list::<OutboxEvent>("recovery_notice", None, None, 100)?
                .into_iter()
                .find_map(|(_, event)| {
                    let e = event.value;
                    if matches!(
                        e.event_type.as_str(),
                        "recovery_requested" | "recovery_completed"
                    ) && e.delivery_state == "pending"
                        && e.safe_payload["next_attempt_at"].as_u64().unwrap_or(0) <= now
                    {
                        e.safe_payload["recovery_id"]
                            .as_str()
                            .map(|id| (id.to_owned(), e.event_type == "recovery_completed"))
                    } else {
                        None
                    }
                }))
        })?;
        if let Some((id, completed)) = next {
            if completed {
                let _ = self.send_completed_recovery_notification(&id, now);
            } else {
                let _ = self.send_recovery_notification(&id, now);
            }
        }
        Ok(())
    }
    fn send_completed_recovery_notification(
        &mut self,
        id: &str,
        now: u64,
    ) -> Result<(), StoreError> {
        let (r, c) = self.store.transaction(|tx| {
            let r = tx
                .get::<RecoveryRequest>(&format!("recovery:{id}"))?
                .ok_or(StoreError::Corrupt)?
                .value;
            if r.state != "completed" {
                return Err(reject("state_changed"));
            }
            let c = tx
                .get::<CredentialRecord>(&credential_key(&r.email_credential_id))?
                .ok_or(StoreError::Corrupt)?
                .value;
            Ok((r, c))
        })?;
        let address = match &c.public_material {
            CredentialMaterial::Email {
                encrypted_address, ..
            } if c.state == "active" && c.version == r.email_credential_version => {
                Some(self.email.decrypt(encrypted_address)?)
            }
            _ => None,
        };
        let delivered = if let Some(address) = address {
            self.email.send(&address,"Oasis7 账号恢复已完成",&format!("恢复申请：{id}\n账号恢复已完成，旧通行密钥和旧登录会话已失效。若不是你发起，请使用受限支持渠道核查。"))
        } else {
            Ok(())
        };
        self.store.transaction(|tx| {
            let key = format!("outbox:recovery-complete:{id}");
            let mut e = tx.get::<OutboxEvent>(&key)?.ok_or(StoreError::Corrupt)?;
            e.value.attempts += 1;
            e.value.safe_payload["next_attempt_at"] =
                json!(now + 30_000 * (1u64 << e.value.attempts.min(5)));
            if delivered.is_ok() {
                e.value.delivery_state = "accepted_or_channel_removed".into();
            }
            tx.replace(
                &key,
                e.row_version,
                if delivered.is_ok() {
                    "recovery_notice_done"
                } else {
                    "recovery_notice"
                },
                Some(&e.value.account_id),
                Some(now + 90 * DAY),
                &e.value,
            )
        })?;
        delivered
    }
    pub(in super::super) fn send_recovery_notification(
        &mut self,
        id: &str,
        now: u64,
    ) -> Result<(), StoreError> {
        let (r, c) = self.store.transaction(|tx| {
            let r = tx
                .get::<RecoveryRequest>(&format!("recovery:{id}"))?
                .ok_or(StoreError::Corrupt)?
                .value;
            if !matches!(r.state.as_str(), "waiting" | "approved") || r.expires_at <= now {
                return Err(reject("recovery_expired"));
            }
            let c = tx
                .get::<CredentialRecord>(&credential_key(&r.email_credential_id))?
                .ok_or(StoreError::Corrupt)?
                .value;
            Ok((r, c))
        })?;
        if r.notification_accepted_at.is_some() {
            return Ok(());
        }
        let address = if let CredentialMaterial::Email {
            encrypted_address, ..
        } = c.public_material
        {
            self.email.decrypt(&encrypted_address)?
        } else {
            return Err(StoreError::Corrupt);
        };
        let delivered=self.email.send(&address,"Oasis7 账号恢复申请",&format!("恢复申请：{}\n固定候选：{}\n若不是你发起，请使用已有通行密钥登录并取消。邮件服务接受后至少等待24小时；这封邮件不包含登录链接或验证码。",r.recovery_id,r.candidate_digest));
        #[cfg(not(test))]
        let accepted_at = now.max(super::super::now_ms());
        #[cfg(test)]
        let accepted_at = now;
        self.store.transaction(|tx| {
            let mut current = tx
                .get::<RecoveryRequest>(&format!("recovery:{id}"))?
                .ok_or(StoreError::Corrupt)?;
            if !matches!(current.value.state.as_str(), "waiting" | "approved") {
                return Ok(());
            }
            let mut outbox = tx
                .get::<OutboxEvent>(&format!("outbox:recovery-notice:{id}"))?
                .ok_or(StoreError::Corrupt)?;
            outbox.value.attempts += 1;
            let delay = (30_000u64).saturating_mul(1u64 << outbox.value.attempts.min(5));
            outbox.value.safe_payload["next_attempt_at"] = json!(now.saturating_add(delay));
            if delivered.is_ok() {
                outbox.value.delivery_state = "accepted".into();
                if current.value.notification_accepted_at.is_none() {
                    current.value.notification_accepted_at = Some(accepted_at);
                    current.value.not_before = current.value.not_before.max(accepted_at + DAY);
                    tx.replace(
                        &format!("recovery:{id}"),
                        current.row_version,
                        "recovery",
                        Some(&current.value.account_id),
                        Some(current.value.expires_at),
                        &current.value,
                    )?;
                }
            }
            tx.replace(
                &format!("outbox:recovery-notice:{id}"),
                outbox.row_version,
                if delivered.is_ok() {
                    "recovery_notice_done"
                } else {
                    "recovery_notice"
                },
                Some(&outbox.value.account_id),
                Some(now + 90 * DAY),
                &outbox.value,
            )?;
            Ok(())
        })?;
        delivered
    }
}
