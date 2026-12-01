//! Authentication over the actual recovered Stage S1 authority.
//!
//! The caller supplies the CAS retention transaction around the durable host
//! callback. A successful signature alone never supplies a registry epoch.
use oasis7_proto::orthogonal_intent::{
    IntentEnvelope, SCOPE_GAMEPLAY, SessionDelegationCert, SessionRevocation,
};
use oasis7_runtime::stage_s1::host_contract::{
    AuthorityOperationResult, DelegationLimits, DurableIntentResult, HostAdmissionError,
    SessionAuthorityView, StageS1AdmissionHost, VerifiedIntent, actor_key_digest,
};

/// Authenticate an existing typed world-service signature against a registered
/// delegation. The exact route is the signature domain; callers extract the
/// actor/epoch from that signed typed request, never from unsigned headers.
#[allow(clippy::too_many_arguments)]
pub fn authenticate_control<H: StageS1AdmissionHost, T: serde::Serialize>(
    host: &H,
    world: [u8; 16],
    actor: [u8; 32],
    epoch: u32,
    certificate: &[u8],
    scope: u64,
    path: &str,
    request: &oasis7_client_api::world_service::SignedReadRequest<T>,
) -> Result<SessionAuthorityView, HostAdmissionError> {
    let cert = SessionDelegationCert::decode(certificate)
        .map_err(|_| HostAdmissionError::Invalid("certificate encoding"))?;
    let authority = host
        .authority_view(world, actor)?
        .ok_or(HostAdmissionError::Unauthorized("unregistered actor"))?;
    if cert.world_id != world
        || cert.actor_id != actor
        || cert.session_epoch != epoch
        || !authority.active
        || authority.active_session_epoch != epoch
        || authority.session_pubkey != cert.session_pubkey
        || authority.certificate_digest != *blake3::hash(&cert.encode()).as_bytes()
        || authority.allowed_scope_mask & scope != scope
        || authority.cumulative_quota_spend > authority.max_quota_spend
        || request.subject_public_key != hex::encode(authority.session_pubkey)
    {
        return Err(HostAdmissionError::Unauthorized("registered certificate"));
    }
    cert.verify(
        authority.current_tick,
        epoch,
        scope,
        authority.cumulative_quota_spend,
    )
    .map_err(|_| HostAdmissionError::Unauthorized("delegation"))?;
    oasis7_client_api::world_service::verify_read_request(path, request)
        .map_err(|_| HostAdmissionError::Unauthorized("control signature"))?;
    Ok(authority)
}

pub fn authorize_presign<H: StageS1AdmissionHost>(
    host: &H,
    world: [u8; 16],
    certificate: &[u8],
    signed: &oasis7_client_api::world_service::SignedReadRequest<
        oasis7_client_api::orthogonal_control::PresignRequest,
    >,
) -> Result<SessionAuthorityView, HostAdmissionError> {
    let request = &signed.request;
    if request.world_wire_id != world
        || request.nonce == 0
        || !matches!(request.kind, kind if kind == oasis7_proto::orthogonal_intent::BlobKind::WasmModule as u8 || kind == oasis7_proto::orthogonal_intent::BlobKind::Blueprint as u8 || kind == oasis7_proto::orthogonal_intent::BlobKind::AgentArchive as u8)
        || request.byte_len == 0
    {
        return Err(HostAdmissionError::Invalid("presign metadata"));
    }
    let authority = authenticate_control(
        host,
        world,
        request.actor_pubkey,
        request.session_epoch,
        certificate,
        oasis7_proto::orthogonal_intent::SCOPE_BLOB_UPLOAD,
        crate::orthogonal_gateway::PRESIGN_PATH,
        signed,
    )?;
    Ok(authority)
}

pub fn resume<H: StageS1AdmissionHost>(
    host: &H,
    world: [u8; 16],
    certificate: &[u8],
    signed: &oasis7_client_api::world_service::SignedReadRequest<
        oasis7_client_api::orthogonal_control::ResumeRequest,
    >,
) -> Result<oasis7_runtime::stage_s1::host_contract::ResumeView, HostAdmissionError> {
    let request = &signed.request;
    if request.world_wire_id != world || request.nonce == 0 {
        return Err(HostAdmissionError::Invalid("resume metadata"));
    }
    authenticate_control(
        host,
        world,
        request.actor_pubkey,
        request.session_epoch,
        certificate,
        oasis7_proto::orthogonal_intent::SCOPE_PROJECTION_READ,
        crate::orthogonal_gateway::RESUME_PATH,
        signed,
    )?;
    host.resume(world, request.actor_pubkey, request.requested_session_epoch)
}

pub fn register_session<H: StageS1AdmissionHost>(
    host: &mut H,
    world: [u8; 16],
    raw: &[u8],
) -> Result<AuthorityOperationResult, HostAdmissionError> {
    let cert = SessionDelegationCert::decode(raw)
        .map_err(|_| HostAdmissionError::Invalid("certificate encoding"))?;
    if cert.world_id != world {
        return Err(HostAdmissionError::Unauthorized("world"));
    }
    // The host verifies the master signature, derives the initial epoch, and
    // records the authority transition through its WAL before returning.
    host.register_session(raw)
}

pub fn revoke_session<H: StageS1AdmissionHost>(
    host: &mut H,
    world: [u8; 16],
    raw: &[u8],
) -> Result<AuthorityOperationResult, HostAdmissionError> {
    let revoke = SessionRevocation::decode(raw)
        .map_err(|_| HostAdmissionError::Invalid("revocation encoding"))?;
    if revoke.world_id != world {
        return Err(HostAdmissionError::Unauthorized("world"));
    }
    revoke
        .verify_signature()
        .map_err(|_| HostAdmissionError::Unauthorized("revocation signature"))?;
    host.revoke_session(raw)
}

/// The verified CAS retention transaction covers the host's
/// WAL sync. Expired signed intents still reach that host as durable no-ops;
/// their unavailable input blobs must not prevent sequence advancement.
pub fn admit_intent<H: StageS1AdmissionHost>(
    host: &mut H,
    world: [u8; 16],
    raw: &[u8],
    certificate: &[u8],
    blobs: &crate::orthogonal_gateway::BlobGateway,
) -> Result<DurableIntentResult, AdmissionError> {
    let intent =
        IntentEnvelope::decode(raw).map_err(|_| HostAdmissionError::Invalid("intent encoding"))?;
    let cert = SessionDelegationCert::decode(certificate)
        .map_err(|_| HostAdmissionError::Invalid("certificate encoding"))?;
    if intent.world_id != world || cert.world_id != world {
        return Err(HostAdmissionError::Unauthorized("world").into());
    }
    let authority = host
        .authority_view(world, intent.actor_id)?
        .ok_or(HostAdmissionError::Unauthorized("unregistered actor"))?;
    let digest = *blake3::hash(&cert.encode()).as_bytes();
    if !authority.active
        || authority.certificate_digest != digest
        || authority.session_pubkey != cert.session_pubkey
        || authority.active_session_epoch != cert.session_epoch
        || authority.allowed_scope_mask & SCOPE_GAMEPLAY != SCOPE_GAMEPLAY
        || authority.cumulative_quota_spend > authority.max_quota_spend
    {
        return Err(HostAdmissionError::Unauthorized("registered certificate").into());
    }
    intent
        .verify_authorized(
            &cert,
            authority.current_tick,
            authority.active_session_epoch,
            SCOPE_GAMEPLAY,
            authority.cumulative_quota_spend,
        )
        .map_err(|_| HostAdmissionError::Unauthorized("intent signature or delegation"))?;
    let verified = VerifiedIntent {
        world_wire_id: world,
        actor_pubkey: intent.actor_id,
        session_epoch: intent.session_epoch,
        client_seq: intent.client_seq,
        max_tick_expiry: intent.max_tick_expiry,
        signed_bytes: raw,
        delegation: DelegationLimits {
            session_pubkey: cert.session_pubkey,
            certificate_digest: digest,
            allowed_scope_mask: cert.allowed_scope_mask,
            max_quota_spend: cert.max_quota_spend,
        },
    };
    let execute = || {
        let result = host.admit_verified(verified)?;
        if result.slot.last_seq != intent.client_seq
            || result.slot.session_epoch != intent.session_epoch
            || result.slot.actor_key_digest != actor_key_digest(world, intent.actor_id)
        {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        Ok(result)
    };
    if intent.max_tick_expiry <= authority.current_tick {
        return execute().map_err(AdmissionError::Host);
    }
    blobs
        .with_verified_refs(&intent.blob_refs, authority.current_tick, execute)
        .map_err(|error| match error {
            crate::orthogonal_verified_index::RetainedCommitError::Host(error) => {
                AdmissionError::Host(error)
            }
            crate::orthogonal_verified_index::RetainedCommitError::Index(error) => {
                AdmissionError::Blob(error)
            }
        })
}

#[derive(Debug)]
pub enum AdmissionError {
    Host(HostAdmissionError),
    Blob(crate::orthogonal_gateway::GatewayError),
}
impl From<HostAdmissionError> for AdmissionError {
    fn from(error: HostAdmissionError) -> Self {
        Self::Host(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_runtime::stage_s1::{dedup_table::DedupSlot64, host_contract::ResumeView};
    struct Host {
        view: SessionAuthorityView,
        admitted: usize,
    }
    impl StageS1AdmissionHost for Host {
        fn authority_view(
            &self,
            _: [u8; 16],
            _: [u8; 32],
        ) -> Result<Option<SessionAuthorityView>, HostAdmissionError> {
            Ok(Some(self.view))
        }
        fn admit_verified(
            &mut self,
            i: VerifiedIntent<'_>,
        ) -> Result<DurableIntentResult, HostAdmissionError> {
            self.admitted += 1;
            assert_eq!(
                IntentEnvelope::decode(i.signed_bytes).unwrap().client_seq,
                i.client_seq
            );
            Ok(DurableIntentResult {
                current_tick: self.view.current_tick + 1,
                repeated: false,
                slot: DedupSlot64 {
                    last_seq: i.client_seq,
                    session_epoch: i.session_epoch,
                    outcome_code: 1,
                    last_active_window: 0,
                    actor_key_digest: actor_key_digest(i.world_wire_id, i.actor_pubkey),
                    receipt_hash: [5; 32],
                },
            })
        }
        fn resume(
            &self,
            _: [u8; 16],
            _: [u8; 32],
            _: u32,
        ) -> Result<ResumeView, HostAdmissionError> {
            unreachable!()
        }
        fn register_session(
            &mut self,
            _: &[u8],
        ) -> Result<AuthorityOperationResult, HostAdmissionError> {
            unreachable!()
        }
        fn revoke_session(
            &mut self,
            _: &[u8],
        ) -> Result<AuthorityOperationResult, HostAdmissionError> {
            unreachable!()
        }
    }
    #[test]
    fn expiry_at_current_tick_reaches_host_without_missing_blob_lookup() {
        use ed25519_dalek::SigningKey;
        use oasis7_proto::{memory_budget::MemoryBudget, orthogonal_intent::*};
        let master = SigningKey::from_bytes(&[41; 32]);
        let session = SigningKey::from_bytes(&[42; 32]);
        let mut cert = SessionDelegationCert {
            world_id: [1; 16],
            actor_id: master.verifying_key().to_bytes(),
            session_pubkey: session.verifying_key().to_bytes(),
            session_epoch: 0,
            issued_at_tick: 0,
            expires_at_tick: 100,
            allowed_scope_mask: SCOPE_GAMEPLAY,
            max_quota_spend: 100,
            master_signature: [0; 64],
        };
        cert.sign(&master).unwrap();
        let mut host = Host {
            view: SessionAuthorityView {
                active: true,
                active_session_epoch: 0,
                session_pubkey: cert.session_pubkey,
                certificate_digest: *blake3::hash(&cert.encode()).as_bytes(),
                allowed_scope_mask: SCOPE_GAMEPLAY,
                cumulative_quota_spend: 0,
                max_quota_spend: 100,
                current_tick: 10,
            },
            admitted: 0,
        };
        let mut refs = BlobRefList::default();
        refs.push(BlobRef {
            cid: [9; 32],
            byte_len: 1,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
        let mut intent = IntentEnvelope {
            world_id: [1; 16],
            actor_id: cert.actor_id,
            session_epoch: 0,
            client_seq: 41,
            max_tick_expiry: 10,
            action: oasis7_proto::viewer::GameplayActionRequest {
                action_id: "move".into(),
                target_agent_id: "owned".into(),
                actor_agent_id: None,
                player_id: "owner".into(),
                public_key: None,
                auth: None,
            },
            blob_refs: refs,
            signature: [0; 64],
        };
        intent.sign(&session).unwrap();
        let root = std::env::temp_dir().join(format!("o7-host-gateway-{}", std::process::id()));
        let blobs = crate::orthogonal_gateway::BlobGateway::prepare(
            oasis7_cas::LocalCasStore::new(&root),
            &MemoryBudget::new(16 * 1024 * 1024, 0).unwrap(),
            [1; 16],
            [],
            10,
        )
        .unwrap();
        assert_eq!(
            admit_intent(
                &mut host,
                [1; 16],
                &intent.encode().unwrap(),
                &cert.encode(),
                &blobs
            )
            .unwrap()
            .slot
            .last_seq,
            41
        );
        assert_eq!(host.admitted, 1);
        intent.max_tick_expiry = 11;
        intent.sign(&session).unwrap();
        assert!(matches!(
            admit_intent(
                &mut host,
                [1; 16],
                &intent.encode().unwrap(),
                &cert.encode(),
                &blobs
            ),
            Err(AdmissionError::Blob(
                crate::orthogonal_gateway::GatewayError::MissingBlob
            ))
        ));
        cert.max_quota_spend = 99;
        cert.sign(&master).unwrap();
        assert!(matches!(
            admit_intent(
                &mut host,
                [1; 16],
                &intent.encode().unwrap(),
                &cert.encode(),
                &blobs
            ),
            Err(AdmissionError::Host(HostAdmissionError::Unauthorized(_)))
        ));
        assert_eq!(host.admitted, 1);
        drop(blobs);
        std::fs::remove_dir_all(root).unwrap();
    }
}
