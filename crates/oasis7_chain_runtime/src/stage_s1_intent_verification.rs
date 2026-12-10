//! The actual Host's raw signature/live-session check before any CAS lease.
//! This does not parse Rule/Action DATA or replace Runtime's canonical admission.
use oasis7_proto::{
    memory_budget::MemoryClass,
    orthogonal_intent::{
        BlobKind, BlobRef, BlobRefList, INTENT_SIGN_DOMAIN, MAX_BLOB_REFS_PER_INTENT,
        MAX_INTENT_BYTES, SCOPE_GAMEPLAY,
    },
};
use oasis7_runtime::stage_s1::host_contract::{
    HostAdmissionError, SessionAuthorityView, VerifiedIntent,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

const ACTION_OFFSET: usize = 76;
const BLOB_REF_BYTES: usize = 37;
const SIGNATURE_BYTES: usize = 64;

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

fn has_intent_original_prefix(bytes: &[u8]) -> bool {
    (ACTION_OFFSET + 1 + SIGNATURE_BYTES..=MAX_INTENT_BYTES).contains(&bytes.len())
        && bytes.starts_with(b"O7I1")
}

struct IntentHeader {
    world: [u8; 16],
    actor: [u8; 32],
    epoch: u32,
    sequence: u64,
    expiry: u64,
}

fn intent_header(bytes: &[u8]) -> Result<IntentHeader, HostAdmissionError> {
    Ok(IntentHeader {
        world: array(bytes, 4)?,
        actor: array(bytes, 20)?,
        epoch: u32::from_le_bytes(array(bytes, 52)?),
        sequence: u64::from_le_bytes(array(bytes, 56)?),
        expiry: u64::from_le_bytes(array(bytes, 64)?),
    })
}

fn intent_tail(bytes: &[u8]) -> Result<(usize, usize, usize), HostAdmissionError> {
    let action_len = u32::from_le_bytes(array(bytes, 72)?) as usize;
    let refs_at = ACTION_OFFSET.checked_add(action_len).ok_or_else(invalid)?;
    let count = usize::from(*bytes.get(refs_at).ok_or_else(invalid)?);
    if count > MAX_BLOB_REFS_PER_INTENT {
        return Err(invalid());
    }
    let signature_at = refs_at
        .checked_add(1)
        .and_then(|n| n.checked_add(count * BLOB_REF_BYTES))
        .ok_or_else(invalid)?;
    if signature_at.checked_add(SIGNATURE_BYTES) != Some(bytes.len()) {
        return Err(invalid());
    }
    Ok((refs_at, count, signature_at))
}

/// Match the fixed signed-original fields to a guarded receipt's own identity.
/// Historical session and action semantics remain with Runtime replay.
pub(super) fn retained_intent_has_identity<C: FnMut() -> bool>(
    bytes: &[u8],
    world: [u8; 16],
    actor: [u8; 32],
    epoch: u32,
    sequence: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<bool, ControlPageError> {
    ctx.charge_work(3, ACTION_OFFSET as u64 + 1)?;
    if !has_intent_original_prefix(bytes) || sequence == 0 {
        return Ok(false);
    }
    Ok(intent_header(bytes).is_ok_and(|header| {
        (header.world, header.actor, header.epoch, header.sequence)
            == (world, actor, epoch, sequence)
    }) && intent_tail(bytes).is_ok())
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
    if !has_intent_original_prefix(bytes) {
        return Err(invalid());
    }
    ctx.charge_work(1, bytes.len() as u64)
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    let IntentHeader {
        world,
        actor,
        epoch,
        sequence,
        expiry,
    } = intent_header(bytes)?;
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
    let (refs_at, count, signature_at) = intent_tail(bytes)?;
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
    ctx.charge_work(count as u64, 0)
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    let mut refs = BlobRefList::default();
    for i in 0..count {
        let at = refs_at + 1 + i * BLOB_REF_BYTES;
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
    let signature = ed25519_dalek::Signature::from_bytes(&array(bytes, signature_at)?);
    let verified = ctx
        .contribute(|ctx| -> Result<bool, ControlPageError> {
            let length = INTENT_SIGN_DOMAIN.len() + signature_at;
            // Prepay construction of the domain-prefixed message and its hash.
            ctx.charge_work(1, 2 * length as u64)?;
            let Ok(key) = ed25519_dalek::VerifyingKey::from_bytes(&authority.session_pubkey) else {
                return Ok(false);
            };
            if key.is_weak() {
                return Ok(false);
            }
            let _fee = ctx.memory_budget().reserve(length, MemoryClass::Ordinary)?;
            let mut message = Vec::new();
            message
                .try_reserve_exact(length)
                .map_err(|_| ControlPageError::Invalid("Stage S1 intent signature allocation"))?;
            if message.capacity() != length {
                return Err(ControlPageError::Invalid(
                    "Stage S1 intent signature capacity",
                ));
            }
            message.extend_from_slice(INTENT_SIGN_DOMAIN);
            message.extend_from_slice(&bytes[..signature_at]);
            Ok(key.verify_strict(&message, &signature).is_ok())
        })
        .map_err(|e| HostAdmissionError::Persistence(std::io::Error::other(e)))?;
    if !verified {
        return Err(unauthorized());
    }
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
        let work = |bytes_remaining| CanonicalCborWorkV1 {
            visits_remaining: 1000,
            bytes_remaining,
            max_depth: 64,
            max_map_keys: 64,
            max_key_bytes: 512,
        };
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(1 << 20), 1000, || false).unwrap();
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
        let different_certificate = SessionAuthorityView {
            certificate_digest: [6; 32],
            ..authority
        };
        assert!(matches!(
            verify_current_intent(world, &intent, different_certificate, &mut ctx),
            Err(HostAdmissionError::Unauthorized(_))
        ));
        let wrong_sequence = VerifiedIntent {
            client_seq: 42,
            ..intent
        };
        assert!(matches!(
            verify_current_intent(world, &wrong_sequence, authority, &mut ctx),
            Err(HostAdmissionError::Invalid(_))
        ));
        let trailing = [bytes.as_slice(), &[0]].concat();
        let malformed = VerifiedIntent {
            signed_bytes: &trailing,
            ..intent
        };
        assert!(matches!(
            verify_current_intent(world, &malformed, authority, &mut ctx),
            Err(HostAdmissionError::Invalid(_))
        ));
        assert!(!ctx.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);

        let preimage_len = INTENT_SIGN_DOMAIN.len() + bytes.len() - SIGNATURE_BYTES;
        let one_short = (bytes.len() + 2 * preimage_len - 1) as u64;
        let mut depleted =
            ControlPageContext::new(&memory, &mut io, work(one_short), 1000, || false).unwrap();
        let baseline = memory.used();
        assert!(matches!(
            verify_current_intent(world, &intent, authority, &mut depleted),
            Err(HostAdmissionError::Persistence(_))
        ));
        assert!(depleted.is_poisoned());
        assert_eq!(memory.used(), baseline);
        drop(depleted);
        assert_eq!(memory.used(), 0);
    }
}
