//! Runtime-owned correlation; node-frame encoding is a host adapter.
pub use oasis7_runtime::service_admission::correlation::*;

#[cfg(not(target_arch = "wasm32"))]
#[path = "participant_control_intent.rs"]
pub mod participant_control;

/// Register the intent inside the existing opaque RuntimeAction node frame.
#[cfg(not(target_arch = "wasm32"))]
pub fn encode_consensus_intent(
    request: &crate::SubmitIntentRequest<crate::WorldServicePayloadV1>,
) -> Result<Vec<u8>, String> {
    encode_runtime_intent(request)
}

#[cfg(not(target_arch = "wasm32"))]
fn encode_runtime_intent<T: serde::Serialize>(
    request: &crate::SubmitIntentRequest<T>,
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

/// Error returned by `encode_paid_cleanup_consensus_v2`.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug)]
pub enum PaidCleanupEncodeError<C> {
    Signature(oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1<C>),
    Encode(oasis7_wasm_abi::CanonicalCborStreamError),
}

/// Metered owner-signature verification + budgeted canonical CBOR
/// Cleanup V2 producer without cloning the request.
#[cfg(not(target_arch = "wasm32"))]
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
    use oasis7_agent_api::game::{
        DecimalU64, GAME_TASK_CLEANUP_DOMAIN_V2, GameExecutorBindingV1, GameGoalReferenceV1,
        GameTaskCloseConditionsV2, GameTaskFenceV1, GameTaskRevokeAndCloseV2, GameTaskStatusV1,
    };
    use oasis7_client_api::world_service::{
        WorldIdentity, sign_read_request, task_cleanup_v2::TaskCleanupSubmitV2,
    };
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
    use oasis7_wasm_abi::{
        CanonicalCborAllocator, CanonicalCborStreamError, CanonicalCborWorkV1,
        CapabilityCanonicalWorkV1,
    };
    use std::cell::{RefCell, RefMut};

    struct TestMeter {
        memory: MemoryBudget,
        work: RefCell<CanonicalCborWorkV1>,
    }

    impl TestMeter {
        fn new(memory: MemoryBudget) -> Self {
            Self {
                memory,
                work: RefCell::new(CanonicalCborWorkV1 {
                    visits_remaining: 1_000_000,
                    bytes_remaining: 16 << 20,
                    max_depth: 64,
                    max_map_keys: 256,
                    max_key_bytes: 4096,
                }),
            }
        }
    }

    impl CanonicalCborAllocator for TestMeter {
        type Charge = MemoryReservation;
        fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
            self.memory
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(|_| CanonicalCborStreamError::ResourceLimited("memory pool exhausted"))
        }
    }

    impl CapabilityCanonicalWorkV1 for TestMeter {
        type Loan<'a>
            = RefMut<'a, CanonicalCborWorkV1>
        where
            Self: 'a;
        fn is_metered(&self) -> bool {
            true
        }
        fn loan_canonical_work(&self) -> Self::Loan<'_> {
            self.work.borrow_mut()
        }
    }

    fn signed_cleanup_request() -> TaskCleanupSubmitV2 {
        let owner_private = "11".repeat(32);
        let owner = sign_read_request("key", (), &owner_private)
            .unwrap()
            .subject_public_key;
        let delegate = sign_read_request("key", (), &"33".repeat(32))
            .unwrap()
            .subject_public_key;
        let fence = GameTaskFenceV1 {
            world_id: "world".into(),
            genesis_digest: "genesis".into(),
            branch_id: "main".into(),
            reorg_epoch: DecimalU64(0),
            agent_id: "agent".into(),
            owner_binding: "owner".into(),
            owner_generation: DecimalU64(1),
            owner_public_key: owner,
            task_id: "task".into(),
            task_revision: DecimalU64(1),
            task_status: GameTaskStatusV1::Active,
            latest_goal_revision: DecimalU64(1),
            active_goal_revision: DecimalU64(1),
            active_goal_reference: Some(GameGoalReferenceV1 {
                goal_revision: DecimalU64(1),
                goal_ref: "44".repeat(32),
                prepare_operation_id: "prepare".into(),
                publish_operation_id: "publish".into(),
                activation_committed_height: DecimalU64(1),
            }),
            executor_epoch: DecimalU64(1),
            executor_binding: Some(GameExecutorBindingV1 {
                executor_id: "executor".into(),
                executor_public_key: delegate.clone(),
                delegation_generation: DecimalU64(1),
                executor_epoch: DecimalU64(1),
            }),
        };
        let original = sign_read_request(
            GAME_TASK_CLEANUP_DOMAIN_V2,
            GameTaskRevokeAndCloseV2 {
                api_revision: 2,
                client_operation_id: "close".into(),
                custody_account_id: "account".into(),
                termination_plan_digest: "55".repeat(32),
                permitted_branches: GameTaskCloseConditionsV2 {
                    exact_initial_active: fence,
                    own_stop_intent: None,
                },
                signer_public_key: delegate,
                signer_generation: DecimalU64(1),
                signer_nonce: DecimalU64(1),
                revoke_generation: DecimalU64(2),
                revoke_nonce: DecimalU64(2),
                cleanup_until_ms: DecimalU64(5000),
            },
            &owner_private,
        )
        .unwrap();
        TaskCleanupSubmitV2 {
            api_revision: 2,
            expected_world: WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            },
            original,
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
        tampered.original.request.client_operation_id = "tampered".into();
        let meter = TestMeter::new(memory.clone());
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
        let meter = TestMeter::new(memory.clone());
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
        let meter = TestMeter::new(memory.clone());
        let paid = encode_paid_cleanup_consensus_v2(
            &request,
            &meter,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum,
        )
        .unwrap();
        let legacy_envelope =
            crate::consensus_action_payload::decode_consensus_action_payload_envelope(
                &expected_bytes,
            )
            .unwrap();
        let paid_envelope = crate::consensus_action_payload::decode_paid_consensus_catalog_v1(
            &paid,
            &memory,
            &mut allowance(),
            &mut || false,
            maximum,
        )
        .unwrap();
        assert_eq!(paid_envelope.value(), &legacy_envelope);
        drop(paid_envelope);
        let expected_paid =
            crate::consensus_action_payload::encode_paid_canonical_consensus_payload_v1(
                &legacy_envelope,
                &memory,
                &mut allowance(),
                &mut || false,
                maximum,
            )
            .unwrap();
        assert_eq!(paid.as_slice(), expected_paid.as_slice());
        drop(expected_paid);
        assert_eq!(memory.used(), paid.reserved_bytes());
        assert!(memory.used() >= paid.len());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}
