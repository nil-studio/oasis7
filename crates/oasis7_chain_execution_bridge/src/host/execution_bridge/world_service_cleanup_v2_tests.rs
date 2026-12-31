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
    assert_world_service_cleanup_v2_err(
        &decode_consensus_action_payload_envelope(&altered),
        "decode_consensus_action_payload_envelope(&altered)",
    );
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
    assert_world_service_cleanup_v2_err(
        &unsupported.submit_consensus_action_payload(1, bytes.clone()),
        "unsupported .submit_consensus_action_payload(1, bytes.clone())",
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
    assert_world_service_cleanup_v2_err(
        &node.submit_consensus_action_payload(2, serde_cbor::to_vec(&bad_owner).unwrap()),
        "node.submit_consensus_action_payload(2, serde_cbor::to_vec(&bad_owner...",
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
    assert_world_service_cleanup_v2_err(
        &node.submit_consensus_action_payload(3, noncanonical.clone()),
        "node.submit_consensus_action_payload(3, noncanonical.clone())",
    );
    assert_world_service_cleanup_v2_err(
        &oasis7_world_service::consensus_action_payload::decode_consensus_action_payload_envelope(
            &noncanonical,
        ),
        "oasis7_world_service::consensus_action_payload::decode_consensus_acti...",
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

#[path = "world_service_cleanup_v2_scheduler_tests.rs"]
mod scheduler_tests;

fn assert_world_service_cleanup_v2_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
