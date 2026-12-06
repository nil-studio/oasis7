use super::*;
use crate::{CapabilityGrant, EffectOrigin, PolicySet, ReceiptSigner};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn io() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn world(maximum: usize) -> World {
    let mut world = World::new();
    world.runtime_memory_limits.max_journal_events = maximum;
    world.add_capability(CapabilityGrant::allow_all("cap"));
    world.set_policy(PolicySet::allow_all());
    world.set_receipt_signer(ReceiptSigner::hmac_sha256(b"event-stage"));
    world
}

#[test]
fn one_stage_matches_hot_event_ids_journal_and_tc_without_cloning_the_old_journal() {
    for maximum in [1, 32] {
        let mut world = world(maximum);
        let mut hot = world.clone();
        let mut source = world.clone();
        source.runtime_memory_limits.max_journal_events = 32;
        source
            .emit_effect(
                "http.request",
                serde_json::json!({"owned":"x".repeat(4096)}),
                "cap",
                EffectOrigin::System,
            )
            .unwrap();
        let bodies: Vec<_> = source
            .journal
            .events
            .iter()
            .map(|e| e.body.clone())
            .collect();
        hot.emit_effect(
            "http.request",
            serde_json::json!({"owned":"x".repeat(4096)}),
            "cap",
            EffectOrigin::System,
        )
        .unwrap();
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 16).unwrap();
        for body in bodies {
            stage.push(&world, &body, &None, &mut ctx).unwrap();
        }
        assert_eq!(stage.events().count(), 2);
        let mut fees = EventStageAllocations::default();
        let ready = stage
            .finish(
                &world,
                &fees,
                world.current_state_root_hash().unwrap(),
                &mut ctx,
            )
            .unwrap();
        let journal_pointer = ready.journal.as_ptr();
        let consensus_pointer = ready.consensus.as_ptr();
        ready.install(&mut world, &mut fees);
        assert_eq!(world.journal.events.as_ptr(), journal_pointer);
        assert_eq!(world.tick_consensus_records.as_ptr(), consensus_pointer);
        assert_eq!(world.journal, hot.journal);
        assert_eq!(world.tick_consensus_records, hot.tick_consensus_records);
        assert_eq!(world.next_event_id, hot.next_event_id);
        assert_eq!(
            world.runtime_backpressure_stats.journal_events_evicted,
            hot.runtime_backpressure_stats.journal_events_evicted
        );
        drop(ctx);
        assert!(memory.used() > 0);
        drop(world);
        drop(fees);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn dropping_preparation_and_wrong_base_leave_the_canonical_world_unchanged() {
    let mut world = world(4);
    let before = world.snapshot();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    let policy = crate::PolicyDecisionRecord {
        intent_id: "intent-1".into(),
        decision: crate::PolicyDecision::Deny {
            reason: "expected deny".into(),
        },
        effect_kind: "http.request".into(),
        cap_ref: "cap".into(),
        origin_kind: crate::OriginKind::System,
    };
    stage
        .push(
            &world,
            &WorldEventBody::PolicyDecisionRecorded(policy),
            &None,
            &mut ctx,
        )
        .unwrap();
    assert_eq!(world.snapshot(), before);
    drop(stage);
    assert_eq!(memory.used(), baseline);
    let stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    world.next_event_id += 1;
    assert!(matches!(
        stage.finish(
            &world,
            &EventStageAllocations::default(),
            "0".repeat(64),
            &mut ctx
        ),
        Err(StageError::Invalid("effect event stage base/pool"))
    ));
    assert_eq!(memory.used(), baseline);
}

#[test]
fn paid_receipt_signing_matches_hot_for_all_modes_and_journal_windows() {
    let private_a = "01".repeat(32);
    let private_b = "02".repeat(32);
    let signers = [
        ReceiptSigner::hmac_sha256(vec![3; 65_537]),
        ReceiptSigner::ed25519("node-a", &private_a).unwrap(),
        ReceiptSigner::threshold_ed25519(
            2,
            std::collections::BTreeMap::from([
                ("node-a".into(), private_a),
                ("node-b".into(), private_b),
            ]),
        )
        .unwrap(),
    ];
    for signer in signers {
        for maximum in [1, 32] {
            let mut world = world(maximum);
            world.set_receipt_signer(signer.clone());
            let id = world
                .emit_effect(
                    "http.request",
                    serde_json::json!({"body":"owned"}),
                    "cap",
                    EffectOrigin::System,
                )
                .unwrap();
            world.take_next_effect().unwrap();
            let receipt = crate::EffectReceipt {
                birth_era: None,
                world: None,
                intent_payload_digest: None,
                intent_id: id,
                status: "ok".into(),
                payload: serde_json::json!({"body":"x".repeat(8192)}),
                cost_cents: Some(1),
                signature: None,
            };
            let mut hot = world.clone();
            hot.ingest_receipt(receipt.clone()).unwrap();
            let memory = MemoryBudget::new(16 << 20, 0).unwrap();
            let mut io = io();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
            let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
            let id = stage.push_receipt(&world, &receipt, &mut ctx).unwrap();
            assert_eq!(id, hot.journal.events.last().unwrap().id);
            assert_eq!(
                stage.events().last().unwrap(),
                hot.journal.events.last().unwrap()
            );
            let mut fees = EventStageAllocations::default();
            let ready = stage
                .finish(
                    &world,
                    &fees,
                    hot.current_state_root_hash().unwrap(),
                    &mut ctx,
                )
                .unwrap();
            ready.install(&mut world, &mut fees);
            assert_eq!(world.journal, hot.journal);
            assert_eq!(world.tick_consensus_records, hot.tick_consensus_records);
            drop(ctx);
            drop(world);
            drop(fees);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn exhausted_work_rejects_before_stage_allocation_or_semantic_install() {
    let world = world(1);
    let before = world.snapshot();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = io();
    let mut limited = work();
    limited.visits_remaining = 0;
    limited.bytes_remaining = 0;
    let mut ctx = ControlPageContext::new(&memory, &mut io, limited, 1000, || false).unwrap();
    let baseline = memory.used();
    assert!(EffectEventStage::new(&world, &mut ctx, 4).is_err());
    assert_eq!(memory.used(), baseline);
    assert_eq!(world.snapshot(), before);
}

#[test]
fn low_depth_and_late_tc_error_keep_values_uninstalled_and_error_fee_alive() {
    let mut world = world(4);
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = io();
    let mut shallow = work();
    shallow.max_depth = 2;
    let mut ctx = ControlPageContext::new(&memory, &mut io, shallow, 1000, || false).unwrap();
    let baseline = memory.used();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    let body = WorldEventBody::EffectQueued(crate::EffectIntent {
        birth_era: None,
        intent_id: "effect".into(),
        kind: "request".into(),
        params: serde_json::json!({"nested":{"owned":"x".repeat(8192)}}),
        cap_ref: "cap".into(),
        origin: EffectOrigin::System,
    });
    assert!(stage.push(&world, &body, &None, &mut ctx).is_err());
    assert!(stage.push(&world, &body, &None, &mut ctx).is_err());
    drop(stage);
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    world.tick_consensus_authority_source = String::new();
    let before = world.snapshot();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    stage.push(&world, &body, &None, &mut ctx).unwrap();
    let error = match stage.finish(
        &world,
        &EventStageAllocations::default(),
        "0".repeat(64),
        &mut ctx,
    ) {
        Ok(_) => panic!("empty authority must reject"),
        Err(error) => error,
    };
    assert!(matches!(&error, StageError::PaidWorld { .. }));
    assert!(
        memory.used() > baseline,
        "returned allocated error retains its real charge"
    );
    assert_eq!(world.snapshot(), before);
    drop(error);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn consecutive_emit_deny_closure_and_receipt_share_one_trimmed_prefix() {
    fn sequence(world: &mut World, receipt: &crate::EffectReceipt) {
        assert!(matches!(
            world.emit_effect(
                "denied",
                serde_json::json!({"body":2}),
                "cap",
                EffectOrigin::System
            ),
            Err(WorldError::PolicyDenied { .. })
        ));
        world
            .emit_effect(
                "allowed",
                serde_json::json!({"body":1}),
                "cap",
                EffectOrigin::System,
            )
            .unwrap();
        world.ingest_receipt(receipt.clone()).unwrap();
    }
    let (mut original, command) =
        crate::tests::capability_command_raw_publication_transaction_regressions::captured_command(
        );
    original
        .append_event_for_test(WorldEventBody::CapabilityAuthorization(command), None)
        .unwrap();
    let pending = original.take_next_effect().unwrap();
    original.add_capability(CapabilityGrant::allow_all("cap"));
    original.set_receipt_signer(ReceiptSigner::hmac_sha256(b"closure-stage"));
    let mut policy = PolicySet::allow_all();
    policy.rules.insert(
        0,
        crate::PolicyRule {
            when: crate::PolicyWhen {
                effect_kind: Some("denied".into()),
                origin_kind: None,
                cap_name: None,
            },
            decision: crate::PolicyDecision::Deny {
                reason: "expected deny".into(),
            },
        },
    );
    original.set_policy(policy);
    let receipt = crate::EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: pending.intent_id,
        status: "ok".into(),
        payload: serde_json::json!({"result":"owned"}),
        cost_cents: None,
        signature: None,
    };
    for maximum in [1, 32] {
        let mut world = original.clone();
        world.runtime_memory_limits.max_journal_events = maximum;
        let mut hot = world.clone();
        let mut source = world.clone();
        source.runtime_memory_limits.max_journal_events = usize::MAX;
        let start = source.journal.events.len();
        sequence(&mut source, &receipt);
        sequence(&mut hot, &receipt);
        let events = &source.journal.events[start..];
        assert_eq!(events.len(), 5);
        assert!(matches!(
            events[3].body,
            WorldEventBody::CapabilityAuthorization(
                crate::CapabilityAuthorizationEvent::EffectReceiptCommitted { .. }
            )
        ));
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 8).unwrap();
        for event in events.iter().take(4) {
            assert_eq!(
                stage
                    .push(&world, &event.body, &event.caused_by, &mut ctx)
                    .unwrap(),
                event.id
            );
        }
        stage.push_receipt(&world, &receipt, &mut ctx).unwrap();
        assert_eq!(
            stage.events().count(),
            5,
            "WAL keeps even canonically trimmed batch events"
        );
        assert_eq!(
            stage.events().last().unwrap(),
            hot.journal.events.last().unwrap()
        );
        let mut fees = EventStageAllocations::default();
        let ready = stage
            .finish(
                &world,
                &fees,
                hot.current_state_root_hash().unwrap(),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(ready.events().count(), 5);
        ready.install(&mut world, &mut fees);
        assert_eq!(world.journal, hot.journal);
        assert_eq!(world.tick_consensus_records, hot.tick_consensus_records);
        drop(ctx);
        drop(world);
        drop(fees);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn existing_hot_tick_integrity_is_checked_before_any_ready_install() {
    let mut world = world(4);
    world
        .emit_effect(
            "http.request",
            serde_json::json!({"body":1}),
            "cap",
            EffectOrigin::System,
        )
        .unwrap();
    world
        .tick_consensus_records
        .last_mut()
        .unwrap()
        .certificate
        .block_hash = "corrupt-original".into();
    let before = world.snapshot();
    let old_journal = world.journal.clone();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = io();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
    let baseline = memory.used();
    let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
    stage
        .push(
            &world,
            &WorldEventBody::PolicyDecisionRecorded(crate::PolicyDecisionRecord {
                intent_id: "fixture".into(),
                decision: crate::PolicyDecision::Allow,
                effect_kind: "request".into(),
                cap_ref: "cap".into(),
                origin_kind: crate::OriginKind::System,
            }),
            &None,
            &mut ctx,
        )
        .unwrap();
    let error = match stage.finish(
        &world,
        &EventStageAllocations::default(),
        "0".repeat(64),
        &mut ctx,
    ) {
        Ok(_) => panic!("corrupt old TC cannot become a borrowed preparation fact"),
        Err(e) => e,
    };
    assert!(
        matches!(&error,StageError::PaidWorld{error:WorldError::DistributedValidationFailed{reason},..} if reason.contains("retained Tick"))
    );
    assert_eq!(world.snapshot(), before);
    assert_eq!(world.journal, old_journal);
    drop(error);
    assert_eq!(memory.used(), baseline);
}

#[test]
fn command_module_events_pay_children_before_copy_and_keep_exact_bodies() {
    let world = world(32);
    let bodies = [
        WorldEventBody::ModuleEmitted(oasis7_wasm_abi::ModuleEmitEvent {
            module_id: "module".into(), trace_id: "trace".into(), kind: "custom".into(),
            payload: serde_json::json!({"nested": ["x".repeat(8192)]}),
        }),
        WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: "module".into(), trace_id: "trace".into(), state: vec![7; 8192],
        }),
        WorldEventBody::ModuleRuntimeCharged(crate::ModuleRuntimeChargeEvent {
            module_id: "module".into(), trace_id: "trace".into(), payer_agent_id: "payer".into(),
            compute_fee_kind: oasis7_agent_api::world_action::ResourceKind::Data,
            compute_fee_amount: 2,
            electricity_fee_kind: oasis7_agent_api::world_action::ResourceKind::Electricity,
            electricity_fee_amount: 3, input_bytes: 4, output_bytes: 5,
            effect_count: 1, emit_count: 1,
        }),
        WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
            instance_id: "instance".into(), next_tick: Some(9),
        }),
    ];
    for body in bodies {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut budget = io();
        {
            let mut ctx = ControlPageContext::new(&memory, &mut budget, work(), 1000, || false).unwrap();
            let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
            stage.push(&world, &body, &None, &mut ctx).unwrap();
            assert_eq!(&stage.events().next().unwrap().body, &body);
            assert!(memory.used() > 0);
        }
        assert_eq!(memory.used(), 0);
        let mut limited = work();
        limited.bytes_remaining = 0;
        let mut ctx = ControlPageContext::new(&memory, &mut budget, limited, 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
        let before = memory.used();
        assert!(stage.push(&world, &body, &None, &mut ctx).is_err());
        assert_eq!(stage.events().count(), 0);
        assert_eq!(memory.used(), before);
        assert!(world.journal.events.is_empty());
        drop(stage);
        drop(ctx);
        let mut shallow = work();
        shallow.max_depth = 2;
        let mut ctx = ControlPageContext::new(&memory, &mut budget, shallow, 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
        let before = memory.used();
        assert!(stage.push(&world, &body, &None, &mut ctx).is_err());
        assert_eq!(stage.events().count(), 0);
        assert_eq!(memory.used(), before);
    }
}

#[path = "effect_receipt_work_cause_tests.rs"]
mod receipt_first_cause;
