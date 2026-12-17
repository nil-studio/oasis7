//! Catalog/mixed-batch boundaries only, not Native approval or World success.
use super::*;
use oasis7_agent_api::game::*;
use oasis7_client_api::world_service::{SubmitIntentRequest, sign_read_request};
fn fixture() -> (
    TaskCleanupSubmitV2,
    SubmitIntentRequest<WorldServicePayloadV1>,
) {
    let private = "11".repeat(32);
    let owner = sign_read_request("key", (), &private)
        .unwrap()
        .subject_public_key;
    let delegate = sign_read_request("key", (), &"22".repeat(32))
        .unwrap()
        .subject_public_key;
    let world = WorldIdentity {
        world_id: "world".into(),
        genesis_digest: "genesis".into(),
    };
    let fence = GameTaskFenceV1 {
        world_id: world.world_id.clone(),
        genesis_digest: world.genesis_digest.clone(),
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
            goal_ref: "33".repeat(32),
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
            termination_plan_digest: "44".repeat(32),
            permitted_branches: GameTaskCloseConditionsV2 {
                exact_initial_active: fence.clone(),
                own_stop_intent: None,
            },
            signer_public_key: delegate,
            signer_generation: DecimalU64(1),
            signer_nonce: DecimalU64(1),
            revoke_generation: DecimalU64(2),
            revoke_nonce: DecimalU64(2),
            cleanup_until_ms: DecimalU64(5000),
        },
        &private,
    )
    .unwrap();
    let close = TaskCleanupSubmitV2 {
        api_revision: 2,
        expected_world: world.clone(),
        original,
    };
    close.verify_owner_signature().unwrap();
    let stop = sign_read_request(
        GAME_EXECUTOR_CONTROL_DOMAIN,
        GameExecutorControlV1 {
            api_rev: 1,
            client_operation_id: "stop".into(),
            fence,
            operation: GameExecutorOperationV1::Stop,
        },
        &private,
    )
    .unwrap();
    oasis7_client_api::legacy_task_results::verify_executor_control(&stop).unwrap();
    let payload = WorldServicePayloadV1::GameExecutorControl(stop);
    let legacy = SubmitIntentRequest {
        contract_version: 1,
        correlation: oasis7_world_service::correlation::derive_correlation(world, &payload)
            .unwrap(),
        signed_payload: payload,
        deadline_unix_ms: None,
    };
    (close, legacy)
}
fn context(actions: Vec<oasis7_node::NodeConsensusAction>) -> NodeExecutionCommitContext {
    NodeExecutionCommitContext {
        world_id: "world".into(),
        node_id: "node".into(),
        proposer_id: "node".into(),
        height: 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "block".into(),
        action_root: oasis7_node::compute_consensus_action_root(&actions).unwrap(),
        committed_actions: actions,
        committed_at_unix_ms: 1000,
    }
}
#[test]
fn cleanup_v2_actual_catalog_decodes_explicit_body_and_keeps_legacy_capture_bytes() {
    let (close, legacy) = fixture();
    let bytes = oasis7_world_service::correlation::encode_cleanup_consensus_v2(&close).unwrap();
    let action = oasis7_node::NodeConsensusAction::from_payload(1, "transport", bytes).unwrap();
    let (runtime, simulator, bootstrap, inputs) =
        super::super::driver_replicated_input::decode_committed_actions(&context(vec![action]))
            .unwrap();
    assert!(runtime.is_empty() && simulator.is_empty() && bootstrap.is_none());
    assert_eq!(inputs.len(), 1);
    assert!(
        matches!(&inputs[0].1, RegisteredServiceIntent::CleanupV2(request) if **request == close)
    );
    assert_eq!(
        serde_cbor::to_vec(&RegisteredServiceIntent::LegacyV1(Box::new(legacy.clone()))).unwrap(),
        serde_cbor::to_vec(&legacy).unwrap()
    );
}
#[test]
fn paid_routes_defer_host_exclusions_until_all_envelopes_validate() {
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadBody as Body, ConsensusActionPayloadEnvelope as Envelope,
        encode_paid_canonical_consensus_payload_v1, inspect_paid_committed_routes_v1,
    };
    let (close, legacy) = fixture();
    let cleanup = Envelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: Body::WorldCleanupV2 { request: close },
    };
    let direct = Envelope {
        version: 1,
        gameplay_submission_origin: None,
        auth: None,
        body: Body::WorldServiceIntent { request: legacy },
    };
    let simulator = Envelope::from_simulator_action(
        oasis7_simulator::Action::MoveAgent {
            agent_id: "agent".into(),
            to: "site".into(),
        },
        oasis7_simulator::ActionSubmitter::System,
    );
    let runtime = Envelope::from_runtime_action(oasis7_runtime::Action::RegisterAgent {
        agent_id: "agent".into(),
        pos: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
    });
    let invalid = Envelope::from_runtime_action(oasis7_runtime::Action::WorldServiceIntent {
        request: serde_json::json!({"unknown":true}),
    });
    let maximum = 16 << 20;
    let pool = oasis7_proto::memory_budget::MemoryBudget::new(maximum, 0).unwrap();
    let mut work = oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let raw = [
        &direct, &cleanup, &cleanup, &simulator, &cleanup, &runtime, &invalid,
    ]
    .map(|e| {
        encode_paid_canonical_consensus_payload_v1(e, &pool, &mut work, &mut || false, maximum)
            .unwrap()
    });
    let before = pool.used();
    {
        use oasis7_wasm_abi::CanonicalCborStreamError;
        use oasis7_world_service::consensus_action_payload::{
            encode_paid_direct_cleanup_v2, encode_paid_direct_intent_v1,
        };
        let Body::WorldCleanupV2 { request: close } = &cleanup.body else {
            unreachable!()
        };
        let Body::WorldServiceIntent { request } = &direct.body else {
            unreachable!()
        };
        assert!(matches!(
            encode_paid_direct_cleanup_v2(close, &pool, &mut work, &mut || false, raw[1].len() - 1),
            Err(CanonicalCborStreamError::ResourceLimited(_))
        ));
        assert_eq!(pool.used(), before);
        assert!(matches!(
            encode_paid_direct_intent_v1(request, &pool, &mut work, &mut || true, maximum),
            Err(CanonicalCborStreamError::Cancelled)
        ));
        assert_eq!(pool.used(), before);
        let initial = work.bytes_remaining;
        let borrowed = [
            encode_paid_direct_intent_v1(request, &pool, &mut work, &mut || false, raw[0].len())
                .unwrap(),
            encode_paid_direct_cleanup_v2(close, &pool, &mut work, &mut || false, raw[1].len())
                .unwrap(),
        ];
        assert!(work.bytes_remaining < initial);
        for (encoded, owned) in borrowed.iter().zip(&raw) {
            assert!(encoded.uses_budget(&pool));
            assert_eq!(encoded.as_slice(), owned.as_slice());
        }
        assert_eq!(
            pool.used(),
            before + borrowed[0].reserved_bytes() + borrowed[1].reserved_bytes()
        );
        drop(borrowed);
        assert_eq!(pool.used(), before);
    }
    let mut inspect = |range: std::ops::Range<usize>| {
        let result =
            inspect_paid_committed_routes_v1(&raw[range], &pool, &mut work, &mut || false, maximum);
        assert_eq!(pool.used(), before);
        result
    };
    let one = inspect(1..2).unwrap();
    assert_eq!(check_paid_routes(&one, false), Ok(()));
    assert_eq!(
        check_paid_routes(&one, true),
        Err(CleanupBatchErrorV2::UnsupportedMixedV2)
    );
    assert_eq!(
        check_paid_routes(&inspect(1..4).unwrap(), false),
        Err(CleanupBatchErrorV2::MultipleCleanupV2)
    );
    for range in [0..3, 2..4, 4..6] {
        assert_eq!(
            check_paid_routes(&inspect(range).unwrap(), false),
            Err(CleanupBatchErrorV2::UnsupportedMixedV2)
        );
    }
    use oasis7_proto::budgeted_cbor::DecodeError;
    use oasis7_world_service::consensus_action_payload::{
        CommittedEnvelopeError, RuntimeIntentConversionError,
    };
    assert!(inspect(0..6).is_ok());
    assert!(matches!(
        inspect(0..7),
        Err(CommittedEnvelopeError::Payload(
            RuntimeIntentConversionError::Decode(DecodeError::Invalid)
        ))
    ));
    assert_eq!(inspect(0..1).unwrap().legacy, 1);
    // Retaining consumers must see the same precedence as the streaming probe.
    for (range, bootstrap, expected) in [
        (1..2, true, CleanupBatchErrorV2::UnsupportedMixedV2),
        (1..4, false, CleanupBatchErrorV2::MultipleCleanupV2),
        (0..3, false, CleanupBatchErrorV2::UnsupportedMixedV2),
        (2..4, false, CleanupBatchErrorV2::UnsupportedMixedV2),
        (4..6, false, CleanupBatchErrorV2::UnsupportedMixedV2),
    ] {
        assert!(
            matches!(retain_host_catalog(&raw[range],bootstrap,&pool,&mut work,&mut ||false,maximum),
            Err(RetainedBatchError::Composition(reason)) if reason==expected)
        );
        assert_eq!(pool.used(), before);
    }
    assert!(matches!(
        retain_host_catalog(&raw, false, &pool, &mut work, &mut || false, maximum),
        Err(RetainedBatchError::Catalog(
            CommittedEnvelopeError::Payload(RuntimeIntentConversionError::Decode(
                DecodeError::Invalid
            ))
        ))
    ));
    assert_eq!(pool.used(), before);
    for (index, expected) in [(0, &direct), (1, &cleanup), (3, &simulator), (5, &runtime)] {
        let batch = retain_host_catalog(
            &raw[index..=index],
            false,
            &pool,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        let record = &batch.records()[0];
        assert_eq!(record.envelope(), expected);
        if let Body::WorldServiceIntent { request } = &record.envelope().body {
            assert!(std::ptr::eq(record.intent().unwrap(), request));
        } else {
            assert!(record.intent().is_none());
        }
        drop(batch);
        assert_eq!(pool.used(), before);
    }
    drop(raw);
    assert_eq!(pool.used(), 0);
}

#[test]
fn cleanup_v2_mixed_inputs_are_typed_rejections_before_any_world_mutation() {
    let (close, legacy) = fixture();
    for reverse in [false, true] {
        let mut inputs = vec![
            (
                1,
                RegisteredServiceIntent::CleanupV2(Box::new(close.clone())),
            ),
            (
                2,
                RegisteredServiceIntent::LegacyV1(Box::new(legacy.clone())),
            ),
        ];
        if reverse {
            inputs.reverse();
        }
        assert_eq!(
            ServiceBatch::classify(inputs, false).err(),
            Some(CleanupBatchErrorV2::UnsupportedMixedV2)
        );
    }
    let single = || {
        (
            1,
            RegisteredServiceIntent::CleanupV2(Box::new(close.clone())),
        )
    };
    assert_eq!(
        ServiceBatch::classify(vec![single()], true).err(),
        Some(CleanupBatchErrorV2::UnsupportedMixedV2)
    );
    for other in [false, true] {
        assert_eq!(
            ServiceBatch::classify(vec![single(), single()], other).err(),
            Some(CleanupBatchErrorV2::MultipleCleanupV2)
        );
    }
    let empty = ServiceBatch::classify(Vec::new(), true).unwrap();
    assert!(empty.is_empty() && !empty.has_gameplay());
}

#[test]
fn cleanup_v2_requires_runtime_begun_context_without_caller_clock_escape() {
    let (close, _) = fixture();
    let mut world = World::new();
    let before = world.snapshot();
    let mut corrupt = close.clone();
    corrupt.original.signature_hex = "00".repeat(64);
    let signature_error = corrupt.verify_owner_signature().unwrap_err();
    for (request, expected, reason) in [
        (corrupt, None, signature_error.as_str()),
        (close.clone(), None, "cleanup v2 committed World mismatch"),
        (
            close.clone(),
            Some(&close.expected_world),
            "terminal requires begun formal committed context",
        ),
    ] {
        let batch = ServiceBatch::classify(
            vec![(1, RegisteredServiceIntent::CleanupV2(Box::new(request)))],
            false,
        )
        .unwrap();
        assert!(!batch.is_empty() && !batch.has_gameplay());
        let result = apply_registered_intents(&mut world, &context(Vec::new()), expected, batch);
        assert_eq!(result.err().as_deref(), Some(reason));
        assert_eq!(world.snapshot(), before);
    }
}

#[test]
fn cleanup_v2_catalog_rejects_ignored_additional_cbor_fields() {
    use oasis7_world_service::consensus_action_payload::*;
    let (close, _) = fixture();
    let bytes = oasis7_world_service::correlation::encode_cleanup_consensus_v2(&close).unwrap();
    let positive = decode_consensus_action_payload_envelope(&bytes).unwrap();
    let mut value: serde_cbor::Value = serde_cbor::from_slice(&bytes).unwrap();
    let serde_cbor::Value::Map(top) = &mut value else {
        unreachable!()
    };
    let serde_cbor::Value::Map(body) = top
        .get_mut(&serde_cbor::Value::Text("body".into()))
        .unwrap()
    else {
        unreachable!()
    };
    body.insert(
        serde_cbor::Value::Text("unexpected".into()),
        serde_cbor::Value::Bool(true),
    );
    let altered = serde_cbor::to_vec(&value).unwrap();
    let ignored: ConsensusActionPayloadEnvelope = serde_cbor::from_slice(&altered).unwrap();
    assert_eq!(ignored, positive); // Actual old typed Serde would ignore the extra field.
    assert!(decode_consensus_action_payload_envelope(&altered).is_err());
}

// This hook qualifies only catalog admission in this component test. It cannot
// execute a tick and is not a production cleanup Driver implementation.
struct CleanupCatalogFixtureHook {
    expected: TaskCleanupSubmitV2,
    calls: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}
impl oasis7_node::NodeExecutionHook for CleanupCatalogFixtureHook {
    fn validate_cleanup_v2_action_payload(
        &self,
        request: &TaskCleanupSubmitV2,
    ) -> Result<(), String> {
        assert_eq!(request, &self.expected);
        request.verify_owner_signature()?;
        self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }
    fn on_commit(
        &mut self,
        _: NodeExecutionCommitContext,
    ) -> Result<oasis7_node::NodeExecutionCommitResult, String> {
        panic!("catalog-only fixture must not execute a commit")
    }
}
#[test]
fn borrowed_cleanup_checks_local_identity_before_profile_and_refunds_pending_owner() {
    use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_world_service::consensus_action_payload::encode_paid_direct_cleanup_v2;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (mut close, _) = fixture();
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let mut work = oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let runtime = |world: &str| {
        NodeRuntime::new_with_memory_budget(
            NodeConfig::new("node", world, NodeRole::Observer).unwrap(),
            memory.clone(),
        )
    };
    let hook = || CleanupCatalogFixtureHook {
        expected: close.clone(),
        calls: calls.clone(),
    };
    let local = runtime("world").with_execution_hook(hook());
    let foreign = runtime("other").with_execution_hook(hook());
    let unsupported = runtime("world");
    let baseline = memory.used();
    let raw =
        encode_paid_direct_cleanup_v2(&close, &memory, &mut work, &mut || false, maximum).unwrap();
    let held = memory.used();
    for (node, genesis, reason) in [
        (&foreign, "genesis", "local identity"),
        (&local, "other", "local identity"),
        (&unsupported, "genesis", "missing hook"),
    ] {
        assert_eq!(
            node.pending_cleanup_for_test(genesis, &raw, &mut work, &mut || false)
                .err(),
            Some(reason)
        );
        assert_eq!(memory.used(), held);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }
    let entry = local
        .pending_cleanup_for_test("genesis", &raw, &mut work, &mut || false)
        .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(entry.payload_cbor.as_slice(), raw.as_slice());
    assert!(entry.uses_budget(&memory));
    drop(raw);
    assert_eq!(memory.used(), baseline + entry.reserved_bytes());
    entry.validate().unwrap();
    drop(entry);
    assert_eq!(memory.used(), baseline);
    close.original.request.cleanup_until_ms.0 += 1;
    let invalid =
        encode_paid_direct_cleanup_v2(&close, &memory, &mut work, &mut || false, maximum).unwrap();
    assert_eq!(
        local
            .pending_cleanup_for_test("genesis", &invalid, &mut work, &mut || false)
            .err(),
        Some("owner")
    );
    drop(invalid);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(memory.used(), baseline);
    assert_eq!(
        local
            .snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_action_count,
        0
    );
}
#[test]
fn cleanup_v2_public_encoder_crosses_node_and_execution_boundaries() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let (close, _) = fixture();
    close.verify_owner_signature().unwrap();
    let bytes = oasis7_world_service::correlation::encode_cleanup_consensus_v2(&close).unwrap();
    let decoded =
        oasis7_world_service::consensus_action_payload::decode_consensus_action_payload_envelope(
            &bytes,
        )
        .unwrap();
    assert!(decoded.auth.is_none());
    let calls = Arc::new(AtomicUsize::new(0));
    let config =
        oasis7_node::NodeConfig::new("node", "world", oasis7_node::NodeRole::Observer).unwrap();
    let node = oasis7_node::NodeRuntime::new(config.clone()).with_execution_hook(
        CleanupCatalogFixtureHook {
            expected: close.clone(),
            calls: calls.clone(),
        },
    );
    node.submit_consensus_action_payload(1, bytes.clone())
        .expect("the public encoder bytes must pass actual Node catalog and profile admission");
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        node.snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_action_count,
        1
    );
    let action =
        oasis7_node::NodeConsensusAction::from_payload(1, "transport", bytes.clone()).unwrap();
    let (_, _, _, inputs) =
        super::super::driver_replicated_input::decode_committed_actions(&context(vec![action]))
            .unwrap();
    assert!(
        matches!(&inputs[0].1, RegisteredServiceIntent::CleanupV2(request) if **request == close)
    );

    let unsupported = oasis7_node::NodeRuntime::new(config);
    assert!(
        unsupported
            .submit_consensus_action_payload(1, bytes.clone())
            .is_err()
    );
    assert_eq!(
        unsupported
            .snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_action_count,
        0
    );

    let mut bad_owner = decoded;
    let oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody::WorldCleanupV2 { request } = &mut bad_owner.body else { unreachable!() };
    request.original.request.cleanup_until_ms.0 += 1;
    assert!(
        node.submit_consensus_action_payload(2, serde_cbor::to_vec(&bad_owner).unwrap())
            .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        node.snapshot()
            .consensus
            .pending_consensus_actions
            .submit_buffer_action_count,
        1
    );

    // An explicit null is not the public V2 encoding. Keep both exact-byte
    // gates closed, rather than accepting both serializations as a workaround.
    let mut noncanonical: serde_cbor::Value = serde_cbor::from_slice(&bytes).unwrap();
    let serde_cbor::Value::Map(fields) = &mut noncanonical else {
        unreachable!()
    };
    fields.insert(
        serde_cbor::Value::Text("auth".into()),
        serde_cbor::Value::Null,
    );
    let noncanonical = serde_cbor::to_vec(&noncanonical).unwrap();
    assert!(
        node.submit_consensus_action_payload(3, noncanonical.clone())
            .is_err()
    );
    assert!(
        oasis7_world_service::consensus_action_payload::decode_consensus_action_payload_envelope(
            &noncanonical
        )
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn cleanup_v2_alignment_preserves_legacy_public_and_null_auth_envelopes() {
    let (_, legacy) = fixture();
    let bytes = oasis7_world_service::correlation::encode_consensus_intent(&legacy).unwrap();
    for explicit_null in [false, true] {
        let wire = if explicit_null {
            let mut envelope: serde_cbor::Value = serde_cbor::from_slice(&bytes).unwrap();
            let serde_cbor::Value::Map(fields) = &mut envelope else {
                unreachable!()
            };
            fields.insert(
                serde_cbor::Value::Text("auth".into()),
                serde_cbor::Value::Null,
            );
            serde_cbor::to_vec(&envelope).unwrap()
        } else {
            bytes.clone()
        };
        let node = oasis7_node::NodeRuntime::new(
            oasis7_node::NodeConfig::new("node", "world", oasis7_node::NodeRole::Observer).unwrap(),
        );
        node.submit_consensus_action_payload(1, wire.clone())
            .unwrap();
        assert_eq!(
            node.snapshot()
                .consensus
                .pending_consensus_actions
                .submit_buffer_action_count,
            1
        );
        let action = oasis7_node::NodeConsensusAction::from_payload(1, "transport", wire).unwrap();
        let (_, _, _, inputs) =
            super::super::driver_replicated_input::decode_committed_actions(&context(vec![action]))
                .unwrap();
        assert!(
            matches!(&inputs[0].1, RegisteredServiceIntent::LegacyV1(request) if **request == legacy)
        );
    }
    assert_eq!(
        bytes,
        oasis7_world_service::correlation::encode_consensus_intent(&legacy).unwrap()
    );
}

#[test]
fn scheduler_paid_conversion_matches_host_committed_batch_in_original_order() {
    use oasis7_proto::memory_budget::MemoryBudget;
    use oasis7_wasm_abi::CanonicalCborWorkV1;
    use oasis7_world_service::consensus_action_payload::{
        ConsensusActionPayloadEnvelope, convert_paid_catalog_runtime_intent_v1,
        encode_paid_direct_intent_v1,
    };
    let corpus: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../oasis7_client_api/tests/fixtures/legacy_scheduler_baseline.json"
    ))
    .unwrap();
    let records = corpus["records"].as_array().unwrap();
    assert_eq!(records.len(), 19);
    let mut actions = Vec::new();
    let mut envelopes = Vec::with_capacity(records.len());
    let mut direct = Vec::with_capacity(records.len());
    for (index, record) in records.iter().enumerate() {
        let request = SubmitIntentRequest {
            contract_version: 1,
            correlation: serde_json::from_value(record["correlation"].clone()).unwrap(),
            deadline_unix_ms: None,
            signed_payload: serde_json::from_str::<WorldServicePayloadV1>(
                record["json"].as_str().unwrap(),
            )
            .unwrap(),
        };
        let bytes = oasis7_world_service::correlation::encode_consensus_intent(&request).unwrap();
        // Build the candidate from the frozen request, independently of
        // historical decoding. Only the Host oracle consumes committed bytes.
        envelopes.push(ConsensusActionPayloadEnvelope::from_runtime_action(
            oasis7_runtime::Action::WorldServiceIntent {
                request: serde_json::to_value(&request).unwrap(),
            },
        ));
        direct.push(request);
        actions.push(
            oasis7_node::NodeConsensusAction::from_payload(101 + index as u64, "transport", bytes)
                .unwrap(),
        );
    }
    let committed = context(actions);
    let (runtime, simulator, bootstrap, inputs) =
        super::super::driver_replicated_input::decode_committed_actions(&committed).unwrap();
    assert!(runtime.is_empty() && simulator.is_empty() && bootstrap.is_none());
    assert_eq!(runtime.capacity(), 0);
    assert_eq!(simulator.capacity(), 0);
    assert_eq!(inputs.len(), records.len());
    assert_eq!(inputs.capacity(), records.len());

    // Use the historical decoder only as an oracle. The paid path consumes a
    // separate canonical encoding and never rewrites the committed payload.
    let maximum = 16 << 20;
    let memory = MemoryBudget::new(maximum, 0).unwrap();
    let allowance = || CanonicalCborWorkV1 {
        visits_remaining: 100_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let mut work = allowance();
    {
        use oasis7_world_service::consensus_action_payload::{
            encode_paid_canonical_consensus_payload_v1, inspect_paid_committed_routes_v1,
        };
        let raw: [_; 19] = std::array::from_fn(|i| {
            encode_paid_canonical_consensus_payload_v1(
                &envelopes[i],
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap()
        });
        let baseline = memory.used();
        // #8337 Node accepts direct signed originals only. The Host's
        // Runtime JSON route remains separately qualified below.
        use oasis7_node::{NodeConfig, NodeRole, NodeRuntime};
        let config = NodeConfig::new("host-proof", "world", NodeRole::Observer).unwrap();
        let node_limit = config.max_consensus_action_payload_bytes;
        let node = NodeRuntime::new_with_memory_budget(config, memory.clone());
        let mut produced_batch = Vec::with_capacity(direct.len());
        let mut over_limit = 0;
        for (wrapped, request) in raw.iter().zip(&direct) {
            let before = memory.used();
            // Independently measure the native root with the Host allowance.
            // Nested JSON pays for both map trees. Some roots exceed the
            // default Node ceiling before the route check can run.
            let measured = oasis7_client_api::consensus_action_wire::decode_paid_native_catalog_v1(
                wrapped,
                &memory,
                &mut work,
                &mut || false,
                maximum,
            )
            .unwrap();
            let expected = if measured.reserved_bytes() > node_limit {
                over_limit += 1;
                "decode memory"
            } else {
                "unsupported"
            };
            drop(measured);
            assert_eq!(
                node.pending_signed_agent_for_test("genesis", wrapped, &mut work, &mut || false)
                    .err(),
                Some(expected)
            );
            assert_eq!(memory.used(), before);
            let produced =
                encode_paid_direct_intent_v1(request, &memory, &mut work, &mut || false, maximum)
                    .unwrap();
            let held = memory.used();
            assert!(matches!(
                node.pending_signed_agent_for_test("other", &produced, &mut work, &mut || false),
                Err("correlation")
            ));
            assert_eq!(memory.used(), held);
            let entry = node
                .pending_signed_agent_for_test("genesis", &produced, &mut work, &mut || false)
                .unwrap();
            assert!(entry.uses_budget(&memory));
            assert_eq!(entry.payload_cbor.as_slice(), produced.as_slice());
            assert_eq!(memory.used(), held + entry.reserved_bytes());
            entry.validate().unwrap();
            drop(entry);
            assert_eq!(memory.used(), held);
            produced_batch.push(produced);
        }
        // Reject a late correlation mismatch after all earlier direct signatures passed.
        // Retry with the same originals, then cross the independent wire decoder.
        let mut changed = direct.last().unwrap().clone();
        changed.correlation.payload_digest.push('0');
        let mut invalid =
            encode_paid_direct_intent_v1(&changed, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        let retained = memory.used();
        std::mem::swap(produced_batch.last_mut().unwrap(), &mut invalid);
        assert!(matches!(
            node.signed_proposal_for_test(
                "genesis",
                101,
                &produced_batch,
                &mut allowance(),
                &mut || false
            ),
            Err("correlation")
        ));
        assert_eq!(memory.used(), retained);
        std::mem::swap(produced_batch.last_mut().unwrap(), &mut invalid);
        drop(invalid);
        let retained = memory.used();
        let proposal = node
            .signed_proposal_for_test("genesis", 101, &produced_batch, &mut work, &mut || false)
            .unwrap();
        assert!(proposal.uses_budget(&memory));
        assert_eq!(memory.used(), retained + proposal.reserved_bytes());
        let originals =
            oasis7_consensus::formal_bft_payload_v3::decode_private_actions_v3(&proposal).unwrap();
        assert_eq!(originals.len(), direct.len());
        for (i, (action, original)) in originals.iter().zip(&produced_batch).enumerate() {
            assert_eq!(action.action_id, 101 + i as u64);
            assert_eq!(action.payload_cbor.as_slice(), original.as_slice());
        }
        drop(proposal);
        drop(produced_batch);
        assert_eq!(memory.used(), baseline);
        {
            use super::super::driver_replicated_input::borrowed_catalog::{Error, retain};
            use oasis7_node::{NodeConsensusAction, SignedAgentRefusal};
            let identity = WorldIdentity {
                world_id: "world".into(),
                genesis_digest: "genesis".into(),
            };
            let wrapped = context(
                raw.iter()
                    .enumerate()
                    .map(|(i, bytes)| {
                        NodeConsensusAction::from_payload(
                            101 + i as u64,
                            "transport",
                            bytes.as_slice().to_vec(),
                        )
                        .unwrap()
                    })
                    .collect(),
            );
            let mut native = context(originals);
            // Each commit has a separate allowance. Retention and all
            // verification within one commit share the same counters.
            for candidate in [&native, &wrapped] {
                use oasis7_proto::{
                    budgeted_cbor::DecodeError,
                    memory_budget::{MemoryClass, ReservedValue},
                };
                let actions = &candidate.committed_actions;
                let total = actions.capacity() * std::mem::size_of::<NodeConsensusAction>()
                    + actions.len() * std::mem::size_of::<ReservedValue<&Vec<u8>>>()
                    + actions
                        .iter()
                        .map(|a| {
                            a.payload_cbor.capacity()
                                + a.submitter_player_id.capacity()
                                + a.payload_hash.capacity()
                        })
                        .sum::<usize>();
                // A one-byte shortfall must refuse the entire batch before
                // reading player text or hashing even the first payload.
                let pressure = memory
                    .reserve(maximum - baseline - total + 1, MemoryClass::Ordinary)
                    .unwrap();
                let mut short = allowance();
                let before = short.bytes_remaining;
                assert!(
                    matches!(retain(candidate,&memory,&mut short,&mut ||false,maximum),
                    Err(Error::Input(DecodeError::Pool(e))) if e.requested==total && e.used==maximum-total+1)
                );
                assert_eq!(short.bytes_remaining, before);
                assert_eq!(memory.used(), maximum - total + 1);
                drop(pressure);
                // Cancel after at least one view has been retained and a
                // second reservation split. Both parts must be released.
                let second_view = 3 + actions[0].payload_cbor.len().div_ceil(8192);
                let mut admitted_polls = 0;
                assert!(matches!(
                    retain(
                        candidate,
                        &memory,
                        &mut allowance(),
                        &mut || {
                            if memory.used() > baseline {
                                assert_eq!(memory.used(), baseline + total);
                                admitted_polls += 1;
                            }
                            admitted_polls == second_view
                        },
                        maximum
                    ),
                    Err(Error::Input(DecodeError::Cancelled))
                ));
                assert_eq!(admitted_polls, second_view);
                assert_eq!(memory.used(), baseline);
                let mut work = allowance();
                let batch = retain(candidate, &memory, &mut work, &mut || false, maximum).unwrap();
                let held = memory.used();
                let checked = batch
                    .check_agents(&identity, &memory, &mut work, &mut || false)
                    .unwrap();
                assert_eq!(memory.used(), held);
                assert_eq!(checked.intents().len(), direct.len());
                for (i, (action, intent)) in checked.intents().enumerate() {
                    assert!(std::ptr::eq(action, &candidate.committed_actions[i]));
                    assert_eq!(intent, &direct[i]);
                }
                drop(checked);
                assert_eq!(memory.used(), baseline);
            }
            let batch = retain(&native, &memory, &mut work, &mut || false, maximum).unwrap();
            assert!(matches!(
                batch.check_agents(&identity, &memory, &mut work, &mut || true),
                Err(Error::Input(
                    oasis7_proto::budgeted_cbor::DecodeError::Cancelled
                ))
            ));
            assert_eq!(memory.used(), baseline);
            // Recompute both transport hashes so rejection must come from
            // the final original and cannot be masked by an invalid action.
            for signature in [false, true] {
                let mut work = allowance();
                let mut changed = direct.last().unwrap().clone();
                if signature {
                    let WorldServicePayloadV1::Scheduler(signed) = &mut changed.signed_payload
                    else {
                        unreachable!()
                    };
                    signed.signature_hex = "00".repeat(64);
                } else {
                    changed.correlation.payload_digest.push('0');
                }
                let bytes = encode_paid_direct_intent_v1(
                    &changed,
                    &memory,
                    &mut work,
                    &mut || false,
                    maximum,
                )
                .unwrap();
                let last = native.committed_actions.last_mut().unwrap();
                *last = NodeConsensusAction::from_payload(
                    last.action_id,
                    "transport",
                    bytes.as_slice().to_vec(),
                )
                .unwrap();
                drop(bytes);
                native.action_root =
                    oasis7_node::compute_consensus_action_root(&native.committed_actions).unwrap();
                let batch = retain(&native, &memory, &mut work, &mut || false, maximum).unwrap();
                let error = batch
                    .check_agents(&identity, &memory, &mut work, &mut || false)
                    .err()
                    .expect("tampered final entry accepted");
                match (signature, &error) {
                    (
                        true,
                        Error::Agent(SignedAgentRefusal::Authority(
                            oasis7_client_api::world_service::ServiceAuthorityWorkErrorV1::Protocol(
                                _,
                            ),
                        )),
                    )
                    | (false, Error::Agent(SignedAgentRefusal::Correlation)) => {}
                    _ => panic!(
                        "signature mutation={signature}, unexpected refusal {error:?}, remaining visits={}, bytes={}",
                        work.visits_remaining, work.bytes_remaining
                    ),
                }
                drop(error);
                assert_eq!(memory.used(), baseline);
            }
        }
        assert!(over_limit > 0 && over_limit < records.len());
        let routes =
            inspect_paid_committed_routes_v1(&raw, &memory, &mut work, &mut || false, maximum)
                .unwrap();
        assert_eq!(routes.legacy, inputs.len());
        assert!(!routes.runtime && !routes.simulator);
        assert_eq!(check_paid_routes(&routes, false), Ok(()));
        assert_eq!(memory.used(), baseline);
        // Count checkpoints independently so the refusal occurs after the
        // last nested conversion, while every prefix owner is still live.
        let mut checkpoints = 0usize;
        let batch = retain_host_catalog(
            &raw,
            false,
            &memory,
            &mut work,
            &mut || {
                checkpoints += 1;
                false
            },
            maximum,
        )
        .unwrap();
        assert_eq!(batch.routes(), &routes);
        assert_eq!(batch.records().len(), direct.len());
        for ((record, expected), envelope) in batch.records().iter().zip(&direct).zip(&envelopes) {
            assert_eq!(record.envelope(), envelope);
            assert_eq!(record.intent(), Some(expected));
        }
        drop(batch);
        assert_eq!(memory.used(), baseline);
        let mut seen = 0usize;
        assert!(matches!(retain_host_catalog(&raw,false,&memory,&mut work,&mut ||{seen+=1;seen==checkpoints},maximum),
            Err(RetainedBatchError::Catalog(oasis7_world_service::consensus_action_payload::CommittedEnvelopeError::Payload(
                oasis7_world_service::consensus_action_payload::RuntimeIntentConversionError::Decode(oasis7_proto::budgeted_cbor::DecodeError::Cancelled))))));
        assert_eq!(memory.used(), baseline);
        let retry =
            retain_host_catalog(&raw, false, &memory, &mut work, &mut || false, maximum).unwrap();
        drop(raw);
        assert_eq!(retry.records().last().unwrap().intent(), direct.last());
        drop(retry);
        assert_eq!(memory.used(), 0);
    }
    let mut retained =
        super::super::paid_batch_tests::PaidBatch::new(&memory, records.len()).unwrap();
    let mut charged = retained.backing_bytes();
    assert_eq!(memory.used(), charged);
    let batch = super::super::paid_batch_tests::decode_batch::<19>(
        envelopes.as_slice().try_into().unwrap(),
        &memory,
        &mut work,
        maximum,
    );
    let source_charge = memory.used() - charged;

    // Stop after the first delivery. The unconsumed intent must release its
    // fee while the delivered owner, source batch and reusable slots stay live.
    let baseline = memory.used();
    for typed in batch.iter().take(2) {
        let intent = convert_paid_catalog_runtime_intent_v1(
            typed,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        retained.push(intent);
    }
    let mut deliveries = retained.drain();
    let delivered = deliveries.next().unwrap();
    assert_eq!(deliveries.len(), 1);
    assert!(memory.used() > baseline + delivered.reserved_bytes());
    drop(deliveries);
    assert_eq!(retained.len(), 0);
    assert_eq!(memory.used(), baseline + delivered.reserved_bytes());
    drop(delivered);
    assert_eq!(memory.used(), baseline);

    // Retry the complete batch in the same slots.
    for (((action, (id, input)), record), typed) in committed
        .committed_actions
        .iter()
        .zip(&inputs)
        .zip(records)
        .zip(batch.iter())
    {
        assert_eq!(*id, action.action_id);
        let RegisteredServiceIntent::LegacyV1(expected) = input else {
            panic!("unexpected cleanup routing");
        };
        if retained.len() + 1 == records.len() {
            use oasis7_proto::memory_budget::MemoryClass;
            use oasis7_wasm_abi::CanonicalCborStreamError;
            use oasis7_world_service::consensus_action_payload::RuntimeIntentConversionError;

            // A refused final conversion must leave the complete prefix live.
            let baseline = charged + source_charge;
            assert_eq!(memory.used(), baseline);
            let blocker = memory
                .reserve(maximum - baseline, MemoryClass::Ordinary)
                .unwrap();
            assert!(matches!(
                convert_paid_catalog_runtime_intent_v1(
                    typed,
                    &memory,
                    &mut work,
                    &mut || false,
                    maximum
                ),
                Err(RuntimeIntentConversionError::Encode(
                    CanonicalCborStreamError::ResourceLimited(_)
                ))
            ));
            assert_eq!(memory.used(), maximum);
            drop(blocker);
            assert_eq!(memory.used(), baseline);

            // Measure the last poll without hard-coding the decoder traversal.
            // Cancel there with all 18 earlier requests and the source batch live.
            let mut polls = 0usize;
            let before = work.bytes_remaining;
            let probe = convert_paid_catalog_runtime_intent_v1(
                typed,
                &memory,
                &mut work,
                &mut || {
                    polls += 1;
                    false
                },
                maximum,
            )
            .unwrap();
            let spent = before - work.bytes_remaining;
            assert!(polls > 0 && spent > 0);
            assert_eq!(probe.value(), expected.as_ref());
            drop(probe);
            assert_eq!(memory.used(), baseline);

            let mut seen = 0usize;
            let before = work.bytes_remaining;
            assert!(matches!(
                convert_paid_catalog_runtime_intent_v1(
                    typed,
                    &memory,
                    &mut work,
                    &mut || {
                        seen += 1;
                        seen == polls
                    },
                    maximum
                ),
                Err(RuntimeIntentConversionError::Decode(
                    oasis7_proto::budgeted_cbor::DecodeError::Cancelled
                ))
            ));
            assert_eq!(seen, polls);
            assert_eq!(before - work.bytes_remaining, spent);
            assert_eq!(memory.used(), baseline);
        }
        let converted = convert_paid_catalog_runtime_intent_v1(
            typed,
            &memory,
            &mut work,
            &mut || false,
            maximum,
        )
        .unwrap();
        assert_eq!(converted.value(), expected.as_ref());
        assert_eq!(
            serde_json::to_string(&converted.value().signed_payload).unwrap(),
            record["json"].as_str().unwrap()
        );
        assert_eq!(
            memory.used(),
            charged + source_charge + converted.reserved_bytes()
        );
        charged += converted.reserved_bytes();
        retained.push(converted);
    }
    drop(batch);
    assert_eq!(memory.used(), charged);
    assert_eq!(retained.len(), records.len());
    for ((converted, action), record) in retained
        .drain()
        .zip(&committed.committed_actions)
        .zip(records)
    {
        super::super::paid_batch_tests::verify_scheduler(
            converted.value(),
            record,
            &memory,
            &mut work,
            maximum,
        );
        assert_eq!(
            oasis7_world_service::correlation::encode_consensus_intent(converted.value()).unwrap(),
            action.payload_cbor
        );
        charged -= converted.reserved_bytes();
        drop(converted);
        assert_eq!(memory.used(), charged);
    }
    assert_eq!(memory.used(), retained.backing_bytes());
    drop(retained);
    assert_eq!(memory.used(), 0);
}

#[cfg(unix)]
#[test]
fn borrowed_catalog_cleanup_uses_begun_runtime_clock() {
    use super::super::driver_replicated_input::borrowed_catalog::retain;
    use wire::consensus_action_payload::encode_paid_direct_cleanup_v2;
    let (close, _) = fixture();
    let maximum = 16 << 20;
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(maximum, 0).unwrap();
    let mut work = oasis7_wasm_abi::CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 28,
        max_depth: 64,
        max_map_keys: 4096,
        max_key_bytes: 4096,
    };
    let raw =
        encode_paid_direct_cleanup_v2(&close, &memory, &mut work, &mut || false, maximum).unwrap();
    let commit = context(vec![
        oasis7_node::NodeConsensusAction::from_payload(1, "transport", raw.as_slice().to_vec())
            .unwrap(),
    ]);
    drop(raw);
    let (mut world, _) = super::super::governance_authorization_tests::qualified_world_and_anchor();
    let mut apply = |w: &mut World, expected: &WorldIdentity| {
        let batch = retain(&commit, &memory, &mut work, &mut || false, maximum).unwrap();
        let result = batch.apply_cleanup(w, expected);
        assert_eq!(memory.used(), 0);
        result.err()
    };
    let before = world.snapshot();
    let mut foreign = close.expected_world.clone();
    foreign.genesis_digest.push('x');
    assert_eq!(
        apply(&mut world, &foreign).as_deref(),
        Some("cleanup v2 committed World mismatch")
    );
    assert_eq!(
        apply(&mut world, &close.expected_world).as_deref(),
        Some("terminal requires begun formal committed context")
    );
    assert_eq!(world.snapshot(), before);
    let tick = oasis7_runtime::RuntimeCommittedTickContext {
        height: world.state().time + 1,
        slot: 0,
        epoch: 0,
        node_block_hash: "b".repeat(64),
        action_root: commit.action_root.clone(),
        authority_node_id: world.tick_consensus_authority_source().into(),
        committed_at_unix_ms: 5001,
    };
    world.begin_formal_execution_tick(&tick).unwrap();
    let before = world.snapshot();
    assert_eq!(
        apply(&mut world, &close.expected_world).as_deref(),
        Some("terminal owner or deadline unavailable")
    );
    assert_eq!(world.snapshot(), before);

    assert_eq!(memory.used(), 0);
}
