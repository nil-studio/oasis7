//! The actual Host's raw signature/live-session check before any CAS lease.
//! This does not parse Rule/Action DATA or replace Runtime's canonical admission.
use oasis7_proto::{
    memory_budget::MemoryClass,
    orthogonal_intent::{
        BlobKind, BlobRef, BlobRefList, INTENT_SIGN_DOMAIN, MAX_INTENT_BYTES, SCOPE_GAMEPLAY,
    },
};
use oasis7_runtime::stage_s1::host_contract::{
    HostAdmissionError, SessionAuthorityView, VerifiedIntent,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
fn invalid() -> HostAdmissionError {
    HostAdmissionError::Invalid("signed intent wire binding")
}
fn unauthorized() -> HostAdmissionError {
    HostAdmissionError::Unauthorized("current session signature/authority")
}
fn array<const N: usize>(bytes: &[u8], at: usize) -> Result<[u8; N], HostAdmissionError> {
    bytes
        .get(at..at + N)
        .ok_or_else(invalid)?
        .try_into()
        .map_err(|_| invalid())
}
/// The sole writer supplies its own world and actual current Runtime authority.
/// Claim fields are checked against original fixed wire fields, never trusted.
/// The returned refs are merely signed request DATA; only a fresh classification
/// may lease them, and only Runtime's actual consumed subset becomes permanent.
pub(crate) fn verify_current_intent<C: FnMut() -> bool>(
    actual_world: [u8; 16],
    intent: &VerifiedIntent<'_>,
    authority: SessionAuthorityView,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BlobRefList, HostAdmissionError> {
    let bytes = intent.signed_bytes;
    if bytes.len() > MAX_INTENT_BYTES || bytes.len() < 76 + 1 + 64 || !bytes.starts_with(b"O7I1") {
        return Err(invalid());
    }
    ctx.charge_work(1, bytes.len() as u64)
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    let world = array::<16>(bytes, 4)?;
    let actor = array::<32>(bytes, 20)?;
    let epoch = u32::from_le_bytes(array(bytes, 52)?);
    let sequence = u64::from_le_bytes(array(bytes, 56)?);
    let expiry = u64::from_le_bytes(array(bytes, 64)?);
    if world != actual_world
        || world != intent.world_wire_id
        || actor != intent.actor_pubkey
        || epoch != intent.session_epoch
        || sequence == 0
        || sequence != intent.client_seq
        || expiry != intent.max_tick_expiry
    {
        return Err(invalid());
    }
    let action_len = u32::from_le_bytes(array(bytes, 72)?) as usize;
    let refs_at = 76usize.checked_add(action_len).ok_or_else(invalid)?;
    let count = usize::from(*bytes.get(refs_at).ok_or_else(invalid)?);
    let signature_at = refs_at
        .checked_add(1)
        .and_then(|n| n.checked_add(count.checked_mul(37)?))
        .ok_or_else(invalid)?;
    if count > 8 || signature_at.checked_add(64) != Some(bytes.len()) {
        return Err(invalid());
    }
    if !authority.active
        || authority.active_session_epoch != epoch
        || authority.session_pubkey != intent.delegation.session_pubkey
        || authority.certificate_digest != intent.delegation.certificate_digest
        || authority.allowed_scope_mask != intent.delegation.allowed_scope_mask
        || authority.max_quota_spend != intent.delegation.max_quota_spend
        || authority.allowed_scope_mask & SCOPE_GAMEPLAY == 0
        || authority.cumulative_quota_spend > authority.max_quota_spend
    {
        return Err(unauthorized());
    }
    let mut refs = BlobRefList::default();
    for i in 0..count {
        let at = refs_at + 1 + i * 37;
        let kind = match bytes[at + 36] {
            1 => BlobKind::WasmModule,
            2 => BlobKind::Blueprint,
            3 => BlobKind::AgentArchive,
            _ => return Err(invalid()),
        };
        refs.push(BlobRef {
            cid: array(bytes, at)?,
            byte_len: u32::from_le_bytes(array(bytes, at + 32)?),
            kind,
        })
        .map_err(|_| invalid())?;
    }
    let key = ed25519_dalek::VerifyingKey::from_bytes(&authority.session_pubkey)
        .map_err(|_| unauthorized())?;
    if key.is_weak() {
        return Err(unauthorized());
    }
    let length = INTENT_SIGN_DOMAIN.len() + signature_at;
    let fee = ctx
        .memory_budget()
        .reserve(length, MemoryClass::Ordinary)
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    let mut message = Vec::with_capacity(length);
    if message.capacity() != length {
        return Err(invalid());
    }
    ctx.charge_work(1, length as u64)
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    message.extend_from_slice(INTENT_SIGN_DOMAIN);
    message.extend_from_slice(&bytes[..signature_at]);
    let signature = ed25519_dalek::Signature::from_bytes(&array(bytes, signature_at)?);
    let result = key
        .verify_strict(&message, &signature)
        .map_err(|_| unauthorized());
    drop(message);
    drop(fee);
    result?;
    // Expired intent is intentionally left for Runtime's original expired-no-op
    // outcome, so its sequence is durably consumed exactly once under the writer.
    Ok(refs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::{
        memory_budget::MemoryBudget,
        orthogonal_intent::{BlobKind, BlobRef, IntentEnvelope},
        viewer::GameplayActionRequest,
    };
    use oasis7_runtime::stage_s1::host_contract::DelegationLimits;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    #[test]
    fn raw_original_signature_binding_and_expired_data_do_not_lease_or_leak_message_fee() {
        let world = [7; 16];
        let key = ed25519_dalek::SigningKey::from_bytes(&[9; 32]);
        let actor = [3; 32];
        let session = key.verifying_key().to_bytes();
        let mut refs = BlobRefList::default();
        refs.push(BlobRef {
            cid: [5; 32],
            byte_len: 900,
            kind: BlobKind::Blueprint,
        })
        .unwrap();
        let mut envelope = IntentEnvelope {
            world_id: world,
            actor_id: actor,
            session_epoch: 2,
            client_seq: 41,
            max_tick_expiry: 39,
            action: GameplayActionRequest {
                action_id: "move".into(),
                target_agent_id: "a".into(),
                actor_agent_id: None,
                player_id: "p".into(),
                public_key: None,
                auth: None,
            },
            blob_refs: refs.clone(),
            signature: [0; 64],
        };
        envelope.sign(&key).unwrap();
        let bytes = envelope.encode().unwrap();
        let limits = DelegationLimits {
            session_pubkey: session,
            certificate_digest: [4; 32],
            allowed_scope_mask: SCOPE_GAMEPLAY,
            max_quota_spend: 100,
        };
        let intent = VerifiedIntent {
            world_wire_id: world,
            actor_pubkey: actor,
            session_epoch: 2,
            client_seq: 41,
            max_tick_expiry: 39,
            signed_bytes: &bytes,
            delegation: limits,
        };
        let authority = SessionAuthorityView {
            active: true,
            active_session_epoch: 2,
            next_registration_epoch: Some(3),
            next_revocation_nonce: Some(1),
            session_pubkey: session,
            certificate_digest: [4; 32],
            allowed_scope_mask: SCOPE_GAMEPLAY,
            cumulative_quota_spend: 100,
            max_quota_spend: 100,
            current_tick: 40,
        };
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let work = CanonicalCborWorkV1 {
            visits_remaining: 1000,
            bytes_remaining: 1 << 20,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        };
        let mut ctx = ControlPageContext::new(&memory, &mut io, work, 1000, || false).unwrap();
        let baseline = memory.used();
        assert_eq!(
            verify_current_intent(world, &intent, authority, &mut ctx).unwrap(),
            refs
        );
        assert_eq!(memory.used(), baseline);
        let mut forged = bytes.clone();
        *forged.last_mut().unwrap() ^= 1;
        let request = VerifiedIntent {
            signed_bytes: &forged,
            ..intent
        };
        assert!(matches!(
            verify_current_intent(world, &request, authority, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        assert_eq!(memory.used(), baseline);
        let different = SessionAuthorityView {
            active_session_epoch: 3,
            ..authority
        };
        assert!(matches!(
            verify_current_intent(world, &request, different, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
