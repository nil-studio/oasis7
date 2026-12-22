//! Codec/real-crypto tests only; these literal facts do not attest a Runtime.
use super::*;
use crate::world_service::{
    ExecutionBinding, SignedServiceResponse, request_digest, sign_read_request,
    sign_service_response,
};
use oasis7_agent_api::game::*;
fn fixture() -> (
    TaskCleanupLookupV2,
    SignedServiceResponse<TaskCleanupObservationV2>,
    String,
) {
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
        owner_public_key: owner.clone(),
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
                exact_initial_active: fence.clone(),
                own_stop_intent: None,
            },
            signer_public_key: delegate.clone(),
            signer_generation: DecimalU64(1),
            signer_nonce: DecimalU64(1),
            revoke_generation: DecimalU64(2),
            revoke_nonce: DecimalU64(2),
            cleanup_until_ms: DecimalU64(5000),
        },
        &owner_private,
    )
    .unwrap();
    let world = WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let submitted = TaskCleanupSubmitV2 {
        api_revision: 2,
        expected_world: world.clone(),
        original,
    };
    let request = TaskCleanupLookupV2 {
        api_revision: 2,
        submitted,
        observation_nonce: "66".repeat(32),
    };
    let digest = request.submitted.original_digest().unwrap();
    let closed = GameTaskClosedV2 {
        schema_revision: 2,
        close_operation_id: "close".into(),
        close_original_digest: digest.clone(),
        termination_plan_digest: "55".repeat(32),
        initial_fence: fence.clone(),
        actual_before_fence: fence,
        selected_predicate: GameTaskClosePredicateV2::InitialActive,
        revoked_signer_public_key: delegate.clone(),
        revoked_generation: DecimalU64(2),
        permanent_nonce_high_water: DecimalU64(2),
    };
    let commit = CommitRef {
        world: world.clone(),
        binding: ExecutionBinding {
            provider_world_id: "world".into(),
            branch_id: "main".into(),
            finality_ref: "finality".into(),
            reorg_generation: 0,
            governing_manifest_ref: "manifest".into(),
            authority_generation: 1,
            permission_generation: 1,
        },
        position: 3,
        execution_block_hash: "block".into(),
        state_root_ref: "root".into(),
    };
    let response = TaskCleanupObservationV2 {
        api_revision: 2,
        world,
        original_digest: digest,
        observation_nonce: request.observation_nonce.clone(),
        delivery_commit: commit.clone(),
        outcome: TaskCleanupOutcomeV2::KnownClosed {
            fact: Box::new(TaskCleanupFactV2 {
                closed,
                committed_height: DecimalU64(3),
                committed_at_unix_ms: DecimalU64(1000),
                closed_at_commit: commit,
                stop_predecessor_canonical_cbor: None,
            }),
            delivery: TaskCleanupDeliveryV2::ExactClosed(TaskCleanupCurrentV2 {
                current_owner_public_key: owner,
                current_owner_binding: "owner".into(),
                current_owner_generation: DecimalU64(1),
                current_revoked_signer_public_key: delegate,
                current_revoked_generation: DecimalU64(2),
                current_nonce_high_water: DecimalU64(2),
            }),
        },
    };
    request.validate().unwrap();
    response.validate(&request).unwrap();
    let node_private = "22".repeat(32);
    let node_public = sign_read_request("key", (), &node_private)
        .unwrap()
        .subject_public_key;
    let signed = sign_service_response(
        TASK_CLEANUP_LOOKUP_V2,
        request_digest(TASK_CLEANUP_LOOKUP_V2, &request).unwrap(),
        response,
        &node_private,
    )
    .unwrap();
    (request, signed, node_public)
}
#[test]
fn cleanup_v2_service_signature_nonce_and_whole_commit_are_bound() {
    let (request, signed, node_key) = fixture();
    verify_cleanup_observation_v2(&request, &signed, &node_key).unwrap();
    let mut other_nonce = request.clone();
    other_nonce.observation_nonce = "77".repeat(32);
    assert_task_cleanup_v2_err(
        verify_cleanup_observation_v2(&other_nonce, &signed, &node_key),
        "verify_cleanup_observation_v2(&other_nonce, &signed, &node_key)",
    );
    assert_task_cleanup_v2_err(
        verify_cleanup_observation_v2(
            &request,
            &signed,
            &request.submitted.original.subject_public_key,
        ),
        "verify_cleanup_observation_v2( &request, &signed, &request.submitted.ori",
    );
    for field in 0..12 {
        let mut altered = signed.clone();
        let c = &mut altered.payload.delivery_commit;
        match field {
            0 => c.position += 1,
            1 => c.execution_block_hash.push('x'),
            2 => c.state_root_ref.push('x'),
            3 => c.binding.finality_ref.push('x'),
            4 => c.binding.reorg_generation += 1,
            5 => c.binding.governing_manifest_ref.push('x'),
            6 => c.binding.authority_generation += 1,
            7 => c.binding.permission_generation += 1,
            8 => c.binding.provider_world_id.push('x'),
            9 => c.binding.branch_id.push('x'),
            10 => c.world.world_id.push('x'),
            _ => c.world.genesis_digest.push('x'),
        }
        assert_task_cleanup_v2_err(
            verify_cleanup_observation_v2(&request, &altered, &node_key),
            "verify_cleanup_observation_v2(&request, &altered, &node_key)",
        );
    }
}
#[test]
fn cleanup_v2_closed_wire_rejects_missing_extra_and_bad_nonce() {
    let (request, _, _) = fixture();
    let value = serde_json::to_value(&request).unwrap();
    assert_eq!(
        serde_json::from_value::<TaskCleanupLookupV2>(value.clone()).unwrap(),
        request
    );
    let mut extra = value.clone();
    extra["verified"] = true.into();
    assert_task_cleanup_v2_err(
        serde_json::from_value::<TaskCleanupLookupV2>(extra),
        "serde_json::from_value::<TaskCleanupLookupV2>(extra)",
    );
    let mut missing = value;
    missing.as_object_mut().unwrap().remove("observation_nonce");
    assert_task_cleanup_v2_err(
        serde_json::from_value::<TaskCleanupLookupV2>(missing),
        "serde_json::from_value::<TaskCleanupLookupV2>(missing)",
    );
    let mut wrong = request;
    wrong.observation_nonce = "nonce".into();
    assert_task_cleanup_v2_err(wrong.validate(), "wrong.validate()");
}

#[test]
fn cleanup_v2_node_signature_is_strict_even_when_legacy_equation_accepts() {
    let (request, signed, node_key) = fixture();
    verify_cleanup_observation_v2(&request, &signed, &node_key).unwrap();
    let weak_key = format!("01{}", "00".repeat(31));
    let mut weak = signed;
    weak.signature_hex = format!("01{}", "00".repeat(63));
    crate::world_service::verify_service_response(
        TASK_CLEANUP_LOOKUP_V2,
        &request_digest(TASK_CLEANUP_LOOKUP_V2, &request).unwrap(),
        &weak,
        &weak_key,
    )
    .unwrap();
    assert_task_cleanup_v2_err(
        verify_cleanup_observation_v2(&request, &weak, &weak_key),
        "verify_cleanup_observation_v2(&request, &weak, &weak_key)",
    );
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn strict_paid_cleanup_catalog_preserves_signed_request_and_rejects_old_packets() {
    use crate::consensus_action_wire::{
        CleanupPayloadEnvelopeV1, ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope,
        decode_paid_cleanup_consensus_payload_v1,
    };
    use oasis7_proto::{
        budgeted_cbor::DecodeError,
        memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
    };
    use oasis7_wasm_abi::{CanonicalCborWorkV1, encode_canonical_cbor};

    fn allowance() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    fn raw(memory: &MemoryBudget, bytes: &[u8]) -> ReservedValue<Vec<u8>> {
        let fee = memory.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
        let mut value = Vec::new();
        value.try_reserve_exact(bytes.len()).unwrap();
        assert_eq!(value.capacity(), bytes.len());
        value.extend_from_slice(bytes);
        fee.retain(value)
    }

    let (lookup, _, _) = fixture();
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let expected: CleanupPayloadEnvelopeV1 = ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: ConsensusActionPayloadBody::WorldCleanupV2 {
            request: lookup.submitted,
        },
    };
    let canonical = encode_canonical_cbor(&expected).unwrap();
    let charged = raw(&memory, &canonical);
    let paid = decode_paid_cleanup_consensus_payload_v1(
        &charged,
        &memory,
        &mut allowance(),
        &mut || false,
        16 << 20,
    )
    .unwrap();
    assert_eq!(paid.value(), &expected);
    let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &paid.value().body else {
        panic!("expected complete cleanup request");
    };
    request.verify_owner_signature().unwrap();
    let baseline = memory.used();
    let meter = CleanupMeter::new(memory.clone(), usize::MAX);
    request.verify_owner_signature_with_work_v1(&meter).unwrap();
    assert_eq!(memory.used(), baseline);
    assert!(meter.peak.get() > baseline);
    let calls = meter.calls.get();
    let peak = meter.peak.get();
    for fail_at in [1, calls / 2, calls] {
        let stopped = CleanupMeter::new(memory.clone(), fail_at);
        assert!(matches!(
            request.verify_owner_signature_with_work_v1(&stopped),
            Err(crate::world_service::ServiceAuthorityWorkErrorV1::Work(
                oasis7_wasm_abi::CanonicalCborStreamError::Cancelled
            ))
        ));
        assert_eq!(memory.used(), baseline);
    }
    // Keep the same raw/typed objects live. Fill the original pool until
    // exactly the measured verification peak (or one byte less) is available.
    for limit in [peak - 1, peak] {
        let pressure = memory
            .reserve((16 << 20) - limit, MemoryClass::Ordinary)
            .unwrap();
        let meter = CleanupMeter::new(memory.clone(), usize::MAX);
        let result = request.verify_owner_signature_with_work_v1(&meter);
        assert_eq!(result.is_ok(), limit == peak);
        drop(result);
        drop(pressure);
        assert_eq!(memory.used(), baseline);
    }
    assert!(paid.uses_budget(&memory));
    assert_eq!(
        memory.used(),
        charged.reserved_bytes() + paid.reserved_bytes()
    );
    drop(paid);
    assert_eq!(memory.used(), charged.reserved_bytes());
    drop(charged);
    assert_eq!(memory.used(), 0);

    let old = serde_cbor::to_vec(&expected).unwrap();
    assert_ne!(canonical, old);
    let mut cases = vec![old];
    let json = serde_json::to_value(&expected).unwrap();
    for change in 0..6 {
        let mut invalid = json.clone();
        match change {
            0 => invalid["version"] = serde_json::json!(2),
            1 => invalid["auth"] = serde_json::Value::Null,
            2 => invalid["gameplay_submission_origin"] = serde_json::Value::Null,
            3 => invalid["body"]["data"]["request"]["unknown"] = serde_json::json!(true),
            4 => {
                invalid["body"]["data"]["request"]["original"]["request"]["permitted_branches"]
                    .as_object_mut()
                    .unwrap()
                    .remove("own_stop_intent");
            }
            _ => {
                invalid["body"]["data"]["request"]["original"]["request"]["signer_nonce"] =
                    serde_json::json!("01");
            }
        }
        cases.push(encode_canonical_cbor(&invalid).unwrap());
    }
    for bytes in cases {
        let charged = raw(&memory, &bytes);
        assert!(matches!(
            decode_paid_cleanup_consensus_payload_v1(
                &charged,
                &memory,
                &mut allowance(),
                &mut || false,
                16 << 20,
            ),
            Err(DecodeError::Invalid | DecodeError::Verify)
        ));
        assert_eq!(memory.used(), charged.reserved_bytes());
        drop(charged);
        assert_eq!(memory.used(), 0);
    }
    let charged = raw(&memory, &canonical);
    assert!(matches!(
        decode_paid_cleanup_consensus_payload_v1(
            &charged,
            &memory,
            &mut allowance(),
            &mut || true,
            16 << 20,
        ),
        Err(DecodeError::Cancelled)
    ));
    let other = MemoryBudget::new(16 << 20, 0).unwrap();
    assert!(matches!(
        decode_paid_cleanup_consensus_payload_v1(
            &charged,
            &other,
            &mut allowance(),
            &mut || false,
            16 << 20,
        ),
        Err(DecodeError::Memory)
    ));
    assert_eq!(other.used(), 0);
    assert_eq!(memory.used(), charged.reserved_bytes());
    drop(charged);
    assert_eq!(memory.used(), 0);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn native_catalog_dispatch_uses_one_complete_paid_root_without_fallback() {
    use crate::consensus_action_wire::{
        ConsensusActionPayloadBody, ConsensusActionPayloadEnvelope, IgnoredSidePayloadV1,
        NativeCatalogEnvelopeV1, decode_paid_native_catalog_v1,
    };
    use oasis7_agent_api::world_action::Action;
    use oasis7_proto::{
        budgeted_cbor::DecodeError,
        memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
    };
    use oasis7_wasm_abi::{CanonicalCborWorkV1, encode_canonical_cbor};

    fn work() -> CanonicalCborWorkV1 {
        CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        }
    }
    fn raw(pool: &MemoryBudget, bytes: &[u8]) -> ReservedValue<Vec<u8>> {
        let fee = pool.reserve(bytes.len(), MemoryClass::Ordinary).unwrap();
        let mut value = Vec::new();
        value.try_reserve_exact(bytes.len()).unwrap();
        assert_eq!(value.capacity(), bytes.len());
        value.extend_from_slice(bytes);
        fee.retain(value)
    }

    let pool = MemoryBudget::new(16 << 20, 0).unwrap();
    let (lookup, _, _) = fixture();
    let cleanup: NativeCatalogEnvelopeV1 = ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: ConsensusActionPayloadBody::WorldCleanupV2 {
            request: lookup.submitted,
        },
    };
    let runtime = NativeCatalogEnvelopeV1::from_runtime_action(Action::MoveAgent {
        agent_id: "catalog-agent".into(),
        to: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
    });
    let mut legacy: NativeCatalogEnvelopeV1 = ConsensusActionPayloadEnvelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: ConsensusActionPayloadBody::WorldServiceIntent {
            request: <crate::world_service::SubmitIntentRequest<
                crate::legacy_world_service::WorldServicePayloadV1,
            > as crate::action_seed::ActionSeedDecode>::minimal_seed_fixture(),
        },
    };
    for envelope in [&cleanup, &runtime, &legacy] {
        let bytes = encode_canonical_cbor(envelope).unwrap();
        let charged = raw(&pool, &bytes);
        let mut allowance = work();
        let paid =
            decode_paid_native_catalog_v1(&charged, &pool, &mut allowance, &mut || false, 16 << 20)
                .unwrap();
        assert_eq!(paid.value(), envelope);
        assert!(paid.uses_budget(&pool));
        let charged_total = paid.reserved_bytes();
        assert_eq!(pool.used(), charged.reserved_bytes() + charged_total);
        drop(paid);
        assert_eq!(pool.used(), charged.reserved_bytes());

        if matches!(
            &envelope.body,
            ConsensusActionPayloadBody::WorldCleanupV2 { .. }
        ) {
            let mut specialized = work();
            let decoded = crate::consensus_action_wire::decode_paid_cleanup_consensus_payload_v1(
                &charged,
                &pool,
                &mut specialized,
                &mut || false,
                16 << 20,
            )
            .unwrap();
            assert_eq!(encode_canonical_cbor(decoded.value()).unwrap(), bytes);
            // Two additional comparisons per root key and two additional tags.
            assert_eq!(
                specialized.visits_remaining,
                allowance.visits_remaining + 2 * 2 + 2
            );
            drop(decoded);
            assert_eq!(pool.used(), charged.reserved_bytes());
        }

        // The classifier and selected typed construction debit the same
        // work counter; a one-byte-short allowance cannot retry another root.
        let mut short = work();
        short.bytes_remaining -= allowance.bytes_remaining + 1;
        assert!(matches!(
            decode_paid_native_catalog_v1(&charged, &pool, &mut short, &mut || false, 16 << 20,),
            Err(DecodeError::Work)
        ));
        assert_eq!(pool.used(), charged.reserved_bytes());
        assert!(matches!(
            decode_paid_native_catalog_v1(&charged, &pool, &mut work(), &mut || true, 16 << 20,),
            Err(DecodeError::Cancelled)
        ));
        assert_eq!(pool.used(), charged.reserved_bytes());
        drop(charged);
        assert_eq!(pool.used(), 0);
    }

    // Structural admission cannot substitute for authority. Keep both owners
    // live and lend the verifier only the work remaining after decoding.
    for corrupt in [false, true] {
        let mut candidate = cleanup.clone();
        let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &mut candidate.body else {
            unreachable!()
        };
        if corrupt {
            request.original.signature_hex = "00".repeat(64);
        }
        let bytes = encode_canonical_cbor(&candidate).unwrap();
        let charged = raw(&pool, &bytes);
        let mut meter = CleanupMeter::new(pool.clone(), usize::MAX);
        let typed = decode_paid_native_catalog_v1(
            &charged,
            &pool,
            meter.canonical.get_mut(),
            &mut || false,
            16 << 20,
        )
        .unwrap();
        let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &typed.value().body else {
            panic!("expected signed cleanup request");
        };
        let retained = charged.reserved_bytes() + typed.reserved_bytes();
        assert_eq!(pool.used(), retained);
        let before = meter.canonical.borrow().bytes_remaining;
        let result = request.verify_owner_signature_with_work_v1(&meter);
        if corrupt {
            let error = result.unwrap_err();
            assert_eq!(
                error.to_string(),
                request.verify_owner_signature().unwrap_err()
            );
            assert!(pool.used() > retained);
        } else {
            result.unwrap();
        }
        assert!(meter.canonical.borrow().bytes_remaining < before);
        assert_eq!(pool.used(), retained);
        assert_eq!(charged.as_slice(), bytes.as_slice());
        drop(typed);
        assert_eq!(pool.used(), charged.reserved_bytes());
        drop(charged);
        assert_eq!(pool.used(), 0);
    }

    let simulator =
        NativeCatalogEnvelopeV1::from_simulator_action(IgnoredSidePayloadV1, IgnoredSidePayloadV1);
    let mut malformed_cleanup = serde_json::to_value(&cleanup).unwrap();
    malformed_cleanup["body"]["data"]["request"]["original"]["request"]["signer_nonce"] =
        serde_json::json!("01");
    let mut wrong_tag = serde_json::to_value(&runtime).unwrap();
    wrong_tag["body"]["type"] = serde_json::json!("world_cleanup_v2");
    let mut extra = serde_json::to_value(&legacy).unwrap();
    let mut origin = extra.clone();
    extra["auth"] = serde_json::Value::Null;
    origin["gameplay_submission_origin"] = serde_json::Value::Null;
    let mut bad_version = serde_json::to_value(&cleanup).unwrap();
    let mut cleanup_auth = bad_version.clone();
    let mut cleanup_origin = bad_version.clone();
    bad_version["version"] = serde_json::json!(2);
    cleanup_auth["auth"] = serde_json::Value::Null;
    cleanup_origin["gameplay_submission_origin"] = serde_json::Value::Null;
    legacy.version = 2;
    for bytes in [
        encode_canonical_cbor(&bad_version).unwrap(),
        encode_canonical_cbor(&cleanup_auth).unwrap(),
        encode_canonical_cbor(&cleanup_origin).unwrap(),
        encode_canonical_cbor(&legacy).unwrap(),
        encode_canonical_cbor(&extra).unwrap(),
        encode_canonical_cbor(&origin).unwrap(),
        encode_canonical_cbor(&simulator).unwrap(),
        encode_canonical_cbor(&wrong_tag).unwrap(),
        encode_canonical_cbor(&malformed_cleanup).unwrap(),
        serde_cbor::to_vec(&runtime).unwrap(),
    ] {
        let charged = raw(&pool, &bytes);
        assert!(matches!(
            decode_paid_native_catalog_v1(&charged, &pool, &mut work(), &mut || false, 16 << 20,),
            Err(DecodeError::Invalid | DecodeError::Verify)
        ));
        assert_eq!(pool.used(), charged.reserved_bytes());
        drop(charged);
        assert_eq!(pool.used(), 0);
    }
}

#[cfg(not(target_arch = "wasm32"))]
struct CleanupMeter {
    pool: oasis7_proto::memory_budget::MemoryBudget,
    canonical: std::cell::RefCell<oasis7_wasm_abi::CanonicalCborWorkV1>,
    calls: std::cell::Cell<usize>,
    fail_at: usize,
    peak: std::cell::Cell<usize>,
}
#[cfg(not(target_arch = "wasm32"))]
impl CleanupMeter {
    fn new(pool: oasis7_proto::memory_budget::MemoryBudget, fail_at: usize) -> Self {
        let initial = pool.used();
        Self {
            pool,
            canonical: std::cell::RefCell::new(oasis7_wasm_abi::CanonicalCborWorkV1 {
                visits_remaining: 1_000_000,
                bytes_remaining: 16 << 20,
                max_depth: 64,
                max_map_keys: 256,
                max_key_bytes: 4096,
            }),
            calls: std::cell::Cell::new(0),
            fail_at,
            peak: std::cell::Cell::new(initial),
        }
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl oasis7_wasm_abi::CanonicalCborAllocator for CleanupMeter {
    type Charge = oasis7_proto::memory_budget::MemoryReservation;
    fn reserve(&self, n: usize) -> Result<Self::Charge, oasis7_wasm_abi::CanonicalCborStreamError> {
        let fee = self
            .pool
            .reserve(n, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .map_err(|_| {
                oasis7_wasm_abi::CanonicalCborStreamError::ResourceLimited("cleanup test memory")
            })?;
        self.peak.set(self.peak.get().max(self.pool.used()));
        Ok(fee)
    }
    fn charge_work(&self, _: u64, _: u64) -> Result<(), oasis7_wasm_abi::CanonicalCborStreamError> {
        let next = self.calls.get() + 1;
        self.calls.set(next);
        if next == self.fail_at {
            return Err(oasis7_wasm_abi::CanonicalCborStreamError::Cancelled);
        }
        Ok(())
    }
}
#[cfg(not(target_arch = "wasm32"))]
impl oasis7_wasm_abi::CapabilityCanonicalWorkV1 for CleanupMeter {
    type Loan<'a> = std::cell::RefMut<'a, oasis7_wasm_abi::CanonicalCborWorkV1>;
    fn is_metered(&self) -> bool {
        true
    }
    fn loan_canonical_work(&self) -> Self::Loan<'_> {
        self.canonical.borrow_mut()
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn cleanup_paid_verifier_preserves_shape_and_signature_refusals() {
    let (lookup, _, _) = fixture();
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0).unwrap();
    for change in 0..4 {
        let mut request = lookup.submitted.clone();
        match change {
            0 => request.expected_world.world_id.clear(),
            1 => request.original.request.signer_nonce.0 = 0,
            2 => request.expected_world.genesis_digest.push('x'),
            _ => request.original.signature_hex = "00".repeat(64),
        }
        let original = request.verify_owner_signature().unwrap_err();
        let source = CleanupMeter::new(pool.clone(), usize::MAX);
        let error = request
            .verify_owner_signature_with_work_v1(&source)
            .unwrap_err();
        assert_eq!(error.to_string(), original);
        assert!(pool.used() > 0);
        drop(error);
        assert_eq!(pool.used(), 0);
    }
}

#[allow(dead_code)]
fn assert_task_cleanup_v2_err<T, E: std::fmt::Debug>(
    result: std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected task cleanup v2 rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
