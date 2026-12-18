//! Runtime-owned correlation; node-frame encoding is a host adapter.
pub use oasis7_runtime::service_admission::correlation::*;

/// Register the intent inside the existing opaque RuntimeAction node frame.
#[cfg(not(target_arch = "wasm32"))]
pub fn encode_consensus_intent(
    request: &crate::SubmitIntentRequest<crate::WorldServicePayloadV1>,
) -> Result<Vec<u8>, String> {
    use crate::consensus_action_payload::*;
    encode_consensus_action_payload(&ConsensusActionPayloadEnvelope {
        version: 1,
        auth: None,
        gameplay_submission_origin: None,
        body: ConsensusActionPayloadBody::RuntimeAction {
            action: oasis7_runtime::Action::WorldServiceIntent {
                request: serde_json::to_value(request).map_err(|error| error.to_string())?,
            },
        },
    })
}

/// New explicit catalog body. The embedded Owner signature is not a Native key.
#[cfg(not(target_arch = "wasm32"))]
pub fn encode_cleanup_consensus_v2(
    request: &oasis7_client_api::world_service::task_cleanup_v2::TaskCleanupSubmitV2,
) -> Result<Vec<u8>, String> {
    use crate::consensus_action_payload::*;
    request.verify_owner_signature()?;
    encode_consensus_action_payload(&ConsensusActionPayloadEnvelope {
        version: 1,
        auth: None,
        gameplay_submission_origin: None,
        body: ConsensusActionPayloadBody::WorldCleanupV2 {
            request: request.clone(),
        },
    })
}

/// Dark #8337. Error returned by `encode_paid_cleanup_consensus_v2`.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)] // dark: #8337
#[derive(Debug)]
pub enum PaidCleanupEncodeError<C> {
    Signature(oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1<C>),
    Encode(oasis7_wasm_abi::CanonicalCborStreamError),
}

/// Dark #8337. Metered owner-signature verification + budgeted canonical CBOR
/// Cleanup V2 producer without cloning the request.
#[cfg(not(target_arch = "wasm32"))]
#[allow(dead_code)] // dark: #8337
pub fn encode_paid_cleanup_consensus_v2<A: oasis7_wasm_abi::CapabilityCanonicalWorkV1>(
    request: &oasis7_client_api::world_service::task_cleanup_v2::TaskCleanupSubmitV2,
    signature_source: &A,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut oasis7_wasm_abi::CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<oasis7_proto::memory_budget::ReservedValue<Vec<u8>>, PaidCleanupEncodeError<A::Charge>>
{
    request
        .verify_owner_signature_with_work_v1(signature_source)
        .map_err(PaidCleanupEncodeError::Signature)?;
    crate::consensus_action_payload::encode_paid_direct_cleanup_v2(
        request, memory, work, cancelled, maximum,
    )
    .map_err(PaidCleanupEncodeError::Encode)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod paid_cleanup_producer_tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};
    use oasis7_agent_api::game::{
        DecimalU64, GAME_TASK_CLEANUP_DOMAIN_V2, GameGoalReferenceV1, GameTaskClosedV2,
        GameTaskFenceV1, GameTaskRevokeAndCloseV2, GameTaskStatusV1,
    };
    use oasis7_client_api::world_service::{
        SignedReadRequest, WorldIdentity, task_cleanup_v2::TaskCleanupSubmitV2,
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
    use oasis7_wasm_abi::{
        CanonicalCborAllocator, CanonicalCborStreamError, CanonicalCborWorkV1,
        CapabilityCanonicalWorkV1, encode_canonical_cbor,
    };
    use std::cell::{Cell, RefCell};

    struct TestMeter {
        memory: MemoryBudget,
        work: RefCell<CanonicalCborWorkV1>,
        cancel_at: usize,
        polls: Cell<usize>,
    }

    impl TestMeter {
        fn new(memory: MemoryBudget, cancel_at: usize) -> Self {
            Self {
                memory,
                work: RefCell::new(CanonicalCborWorkV1 {
                    visits_remaining: 1_000_000,
                    bytes_remaining: 16 << 20,
                    max_depth: 64,
                    max_map_keys: 256,
                    max_key_bytes: 4096,
                }),
                cancel_at,
                polls: Cell::new(0),
            }
        }
    }

    struct PoolAlloc(MemoryBudget);
    impl CanonicalCborAllocator for PoolAlloc {
        type Charge = MemoryReservation;
        fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
            self.0
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| CanonicalCborStreamError::Allocation)
        }
    }

    impl CapabilityCanonicalWorkV1 for TestMeter {
        type Charge = MemoryReservation;
        fn is_metered(&self) -> bool {
            true
        }
        fn charge_bytes(&self, bytes: usize) -> Result<(), CanonicalCborStreamError> {
            let mut w = self.work.borrow_mut();
            w.bytes_remaining = w
                .bytes_remaining
                .checked_sub(bytes as u64)
                .ok_or(CanonicalCborStreamError::WorkLimit)?;
            Ok(())
        }
        fn charge_visits(&self, visits: usize) -> Result<(), CanonicalCborStreamError> {
            let mut w = self.work.borrow_mut();
            w.visits_remaining = w
                .visits_remaining
                .checked_sub(visits as u64)
                .ok_or(CanonicalCborStreamError::WorkLimit)?;
            Ok(())
        }
        fn check_cancelled(&self) -> Result<(), CanonicalCborStreamError> {
            let next = self.polls.get() + 1;
            self.polls.set(next);
            if next >= self.cancel_at {
                return Err(CanonicalCborStreamError::Cancelled);
            }
            Ok(())
        }
        fn reserve_bytes(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
            PoolAlloc(self.memory.clone()).reserve(bytes)
        }
        fn canonical_work_snapshot(&self) -> CanonicalCborWorkV1 {
            *self.work.borrow()
        }
        fn apply_canonical_work(&self, updated: CanonicalCborWorkV1) {
            *self.work.borrow_mut() = updated;
        }
    }

    fn signed_cleanup_request() -> TaskCleanupSubmitV2 {
        let key = SigningKey::from_bytes(&[7u8; 32]);
        let owner_public_key = hex::encode(key.verifying_key().as_bytes());
        let world_id = "world-cleanup-paid".to_owned();
        let genesis_digest = "a".repeat(64);
        let fence = GameTaskFenceV1 {
            world_id: world_id.clone(),
            genesis_digest: genesis_digest.clone(),
            branch_id: "main".into(),
            task_id: "task-1".into(),
            owner_public_key: owner_public_key.clone(),
            goal: GameGoalReferenceV1 {
                goal_id: "goal-1".into(),
                revision: 1,
            },
            executor_binding: None,
            budget_cap: DecimalU64::new(100),
            status: GameTaskStatusV1::Active,
        };
        let payload = GameTaskRevokeAndCloseV2 {
            task_id: "task-1".into(),
            nonce: 1,
            permitted_branches: oasis7_agent_api::game::GameTaskCleanupBranchesV2 {
                exact_initial_active: fence,
                other_active_branches: Vec::new(),
            },
            closed: GameTaskClosedV2 {
                reason: "done".into(),
                final_spent: DecimalU64::new(0),
            },
        };
        let mut msg = Vec::new();
        msg.extend_from_slice(GAME_TASK_CLEANUP_DOMAIN_V2.as_bytes());
        msg.push(0);
        msg.extend_from_slice(&encode_canonical_cbor(&payload).unwrap());
        let signature_hex = hex::encode(key.sign(&msg).to_bytes());
        TaskCleanupSubmitV2 {
            api_revision: 2,
            expected_world: WorldIdentity {
                world_id,
                genesis_digest,
            },
            original: SignedReadRequest {
                subject_public_key: owner_public_key,
                request: payload,
                signature_hex,
            },
        }
    }

    #[test]
    fn paid_cleanup_producer_matches_legacy_bytes_and_recovers_on_failure() {
        let request = signed_cleanup_request();
        let expected_bytes = encode_cleanup_consensus_v2(&request).unwrap();
        let maximum = 16 << 20;
        let memory = MemoryBudget::new(maximum, 0).unwrap();
        let allowance = || CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        };

        // Invalid signature is rejected before any wire reservation leaks.
        let mut tampered = request.clone();
        tampered.original.request.nonce = 2;
        let meter = TestMeter::new(memory.clone(), usize::MAX);
        assert!(matches!(
            encode_paid_cleanup_consensus_v2(
                &tampered,
                &meter,
                &memory,
                &mut allowance(),
                &mut || false,
                maximum,
            ),
            Err(PaidCleanupEncodeError::Signature(_))
        ));
        assert_eq!(memory.used(), 0);

        // Cancellation during encode refunds everything cleanly.
        let meter = TestMeter::new(memory.clone(), usize::MAX);
        assert!(matches!(
            encode_paid_cleanup_consensus_v2(
                &request,
                &meter,
                &memory,
                &mut allowance(),
                &mut || true,
                maximum,
            ),
            Err(PaidCleanupEncodeError::Encode(
                CanonicalCborStreamError::Cancelled
            ))
        ));
        assert_eq!(memory.used(), 0);

        // Success matches legacy bytes exactly and refunds to zero on drop.
        let meter = TestMeter::new(memory.clone(), usize::MAX);
        let paid = encode_paid_cleanup_consensus_v2(
            &request,
            &meter,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum,
        )
        .unwrap();
        assert_eq!(paid.as_slice(), expected_bytes.as_slice());
        assert_eq!(memory.used(), paid.reserved_bytes());
        assert!(memory.used() >= expected_bytes.len());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}
