//! Raw signature/live-session preflight before any CAS lease.
use oasis7_proto::orthogonal_intent::BlobRefList;
use oasis7_runtime::stage_s1::{
    host_contract::{HostAdmissionError, SessionAuthorityView, VerifiedIntent},
    intent_wire::{self, SignedIntentWireError},
};
use oasis7_world_state::control_page_cbor::ControlPageContext;

pub(super) use oasis7_runtime::stage_s1::intent_wire::retained_intent_has_identity;

pub(crate) fn verify_current_intent<C: FnMut() -> bool>(
    actual_world: [u8; 16],
    intent: &VerifiedIntent<'_>,
    authority: SessionAuthorityView,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<BlobRefList, HostAdmissionError> {
    intent_wire::verify_current_intent(actual_world, intent, authority, ctx).map_err(|failure| {
        match failure {
            SignedIntentWireError::Invalid => {
                HostAdmissionError::Invalid("signed intent wire binding")
            }
            SignedIntentWireError::Unauthorized => {
                HostAdmissionError::Unauthorized("current session signature/authority")
            }
            SignedIntentWireError::Control(error) => {
                HostAdmissionError::Persistence(std::io::Error::other(error))
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oasis7_formal_protocol::incremental_value::ValueIoBudget;
    use oasis7_proto::{
        memory_budget::MemoryBudget,
        orthogonal_intent::{
            BlobKind, BlobRef, INTENT_SIGN_DOMAIN, IntentEnvelope, SCOPE_GAMEPLAY,
        },
        viewer::GameplayActionRequest,
    };
    use oasis7_runtime::stage_s1::host_contract::DelegationLimits;
    use oasis7_wasm_abi::CanonicalCborWorkV1;

    const SIGNATURE_BYTES: usize = 64;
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
