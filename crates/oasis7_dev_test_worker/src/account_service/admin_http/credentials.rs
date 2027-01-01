//! Shared site-local sealing and CAS for both administrator transports.
//! A staged ciphertext is never written unless the corresponding command commits.
use super::{
    AdminCommand, AdminMutationRequest, Config, CredentialSource, Env, JsValue, PendingSeal,
    ReceiptLookup, State, js_admin, kek_hex, secret, store,
};

pub(in crate::account_service) struct Credentials {
    sealed: Option<(String, u64, String)>,
    verified: Option<(String, u64)>,
}

impl Credentials {
    pub(in crate::account_service) async fn stage(
        raw: &JsValue,
        env: &Env,
        config: &Config,
        state: &State,
        request: &AdminMutationRequest,
        pending: Option<PendingSeal>,
    ) -> Result<Self, &'static str> {
        Self::stage_with_kek(raw, config, state, request, pending, kek_hex(env, config)).await
    }

    pub(in crate::account_service) async fn stage_with_kek(
        raw: &JsValue,
        config: &Config,
        state: &State,
        request: &AdminMutationRequest,
        pending: Option<PendingSeal>,
        kek: Option<String>,
    ) -> Result<Self, &'static str> {
        let mut staged = Self {
            sealed: None,
            verified: None,
        };
        if let Some((record_id, version, material)) = pending
            && !matches!(
                state.lookup_receipt(&request.operation_id),
                Ok(ReceiptLookup::Committed { .. })
            )
        {
            if !state.is_dynamic() {
                return Err("migration_required");
            }
            if version == 0 {
                return Err("unknown_account");
            }
            let kek = kek.as_deref().ok_or("credential_unavailable")?;
            let aad = CredentialSource::sealed_aad(
                state.service_id_for(config),
                request.command.target_ref(),
                version,
                &record_id,
            );
            let wrapped = js_admin::seal_cred(kek, &aad, &material)
                .await
                .map_err(|_| "credential_unavailable")?;
            staged.sealed = Some((record_id, version, wrapped));
        }
        if let AdminCommand::SetAccountDisabled {
            account_ref,
            disabled: false,
        } = &request.command
            && let Some((CredentialSource::SealedVault { record_id }, version)) =
                state.account_credential(account_ref)
            && let Some(kek) = kek.as_deref()
        {
            let key = CredentialSource::sealed_record_key(record_id);
            let aad = CredentialSource::sealed_aad(
                state.service_id_for(config),
                account_ref,
                version,
                record_id,
            );
            if js_admin::verify_cred(raw, kek, &key, &aad).await.as_bool() == Some(true) {
                staged.verified = Some((record_id.clone(), version));
            }
        }
        Ok(staged)
    }

    pub(in crate::account_service) fn ready(
        &self,
        env: &Env,
        source: &CredentialSource,
        version: u64,
    ) -> bool {
        match source {
            CredentialSource::WorkerSecret { secret_name } => {
                secret(env, secret_name).is_some_and(|s| !s.is_empty() && s.len() <= 5120)
            }
            CredentialSource::SealedVault { record_id } => {
                self.sealed
                    .as_ref()
                    .is_some_and(|(id, v, _)| id == record_id && *v == version)
                    || self
                        .verified
                        .as_ref()
                        .is_some_and(|(id, v)| id == record_id && *v == version)
            }
        }
    }

    pub(in crate::account_service) fn into_record(self) -> Option<(String, String)> {
        self.sealed
            .map(|(id, _, wrapped)| (CredentialSource::sealed_record_key(&id), wrapped))
    }

    pub(in crate::account_service) fn commit(
        self,
        raw: &JsValue,
        previous: &str,
        next: &str,
    ) -> Result<(), JsValue> {
        match self.sealed {
            Some((id, _, wrapped)) => store::commit_ledger(
                raw,
                previous,
                next,
                &CredentialSource::sealed_record_key(&id),
                "",
                &wrapped,
            ),
            None => store::commit(raw, "policy-meta", previous, next),
        }
    }
}
