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
    let (base_1, base_32) = (world(1), world(32));
    for signer in signers {
        for maximum in [1, 32] {
            let mut world = if maximum == 1 {
                base_1.clone()
            } else {
                base_32.clone()
            };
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
    assert_effect_event_stage_err(
        &EffectEventStage::new(&world, &mut ctx, 4),
        "EffectEventStage::new(&world, &mut ctx, 4)",
    );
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
    assert_effect_event_stage_err(
        &stage.push(&world, &body, &None, &mut ctx),
        "stage.push(&world, &body, &None, &mut ctx)",
    );
    assert_effect_event_stage_err(
        &stage.push(&world, &body, &None, &mut ctx),
        "stage.push(&world, &body, &None, &mut ctx)",
    );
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
            module_id: "module".into(),
            trace_id: "trace".into(),
            kind: "custom".into(),
            payload: serde_json::json!({"nested": ["x".repeat(8192)]}),
        }),
        WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: "module".into(),
            trace_id: "trace".into(),
            state: vec![7; 8192],
        }),
        WorldEventBody::ModuleRuntimeCharged(crate::ModuleRuntimeChargeEvent {
            module_id: "module".into(),
            trace_id: "trace".into(),
            payer_agent_id: "payer".into(),
            compute_fee_kind: oasis7_agent_api::world_action::ResourceKind::Data,
            compute_fee_amount: 2,
            electricity_fee_kind: oasis7_agent_api::world_action::ResourceKind::Electricity,
            electricity_fee_amount: 3,
            input_bytes: 4,
            output_bytes: 5,
            effect_count: 1,
            emit_count: 1,
        }),
        WorldEventBody::Domain(crate::DomainEvent::ModuleTickScheduleUpdated {
            instance_id: "instance".into(),
            next_tick: Some(9),
        }),
    ];
    for body in bodies {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut budget = io();
        {
            let mut ctx =
                ControlPageContext::new(&memory, &mut budget, work(), 1000, || false).unwrap();
            let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
            stage.push(&world, &body, &None, &mut ctx).unwrap();
            assert_eq!(&stage.events().next().unwrap().body, &body);
            assert!(memory.used() > 0);
        }
        assert_eq!(memory.used(), 0);
        let mut limited = work();
        limited.bytes_remaining = 0;
        let mut ctx =
            ControlPageContext::new(&memory, &mut budget, limited, 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
        let before = memory.used();
        assert_effect_event_stage_err(
            &stage.push(&world, &body, &None, &mut ctx),
            "stage.push(&world, &body, &None, &mut ctx)",
        );
        assert_eq!(stage.events().count(), 0);
        assert_eq!(memory.used(), before);
        assert!(world.journal.events.is_empty());
        drop(stage);
        drop(ctx);
        let mut shallow = work();
        shallow.max_depth = 2;
        let mut ctx =
            ControlPageContext::new(&memory, &mut budget, shallow, 1000, || false).unwrap();
        let mut stage = EffectEventStage::new(&world, &mut ctx, 4).unwrap();
        let before = memory.used();
        assert_effect_event_stage_err(
            &stage.push(&world, &body, &None, &mut ctx),
            "stage.push(&world, &body, &None, &mut ctx)",
        );
        assert_eq!(stage.events().count(), 0);
        assert_eq!(memory.used(), before);
    }
}

#[path = "effect_receipt_work_cause_tests.rs"]
mod receipt_first_cause;

mod candidate {
    use super::*;
    use crate::world::capability_authorization_command_stage::{
        IndexedCommandControl, IndexedCommandParts, TrustedCommandStage,
    };
    use crate::world::paged_actions::{
        commands::fields::ReadyCommandFields,
        tests::{bootstrap, limits, owner_world, pages, parent, quota},
    };
    use crate::world::step_staged_clock::TickClockDelta;
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure};
    use std::cell::Cell;

    const MAXIMUM: usize = 1 << 20;

    fn body(detail: &str) -> WorldEventBody {
        WorldEventBody::ModuleCallFailed(ModuleCallFailure {
            module_id: "fixture-module".into(),
            trace_id: "fixture-candidate".into(),
            code: ModuleCallErrorCode::Trap,
            detail: detail.into(),
        })
    }

    fn indexed_parts(
        world: &World,
        memory: &MemoryBudget,
        tick: u64,
        details: &[&str],
    ) -> IndexedCommandParts {
        let pages = pages(memory);
        let owner = bootstrap(world.clone(), &pages);
        let mut sink = pages.clone();
        let owner = {
            let mut quota = quota();
            let mut ctx =
                ControlPageContext::new(memory, &mut quota, work(), 1_000_000, || false).unwrap();
            owner
                .bootstrap_effects(&mut sink, &mut ctx)
                .map_err(|(_, error)| error)
                .unwrap()
        };
        assert_eq!(owner_world(&owner).state.time, world.state.time);
        let mut quota = quota();
        let mut ctx =
            ControlPageContext::new(memory, &mut quota, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &pages,
            memory,
            limits(),
        )
        .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, MAXIMUM)
                .unwrap();
        let mut stage = TrustedCommandStage::new_indexed_at(world, tick, &control).unwrap();
        stage.record_tick_routing_metrics(3, 2, 1, 0, Some(1), std::time::Duration::ZERO);
        for detail in details {
            let meta = stage.module_event_metadata();
            let event = WorldEvent {
                id: meta.id,
                time: meta.time,
                caused_by: None,
                body: body(detail),
            };
            let paid = control
                .with_io(|_, _, _, ctx| ctx.clone_tick_event_graph(&event, MAXIMUM))
                .unwrap();
            stage.append_indexed_module_event(&control, paid).unwrap();
        }
        stage.into_indexed_parts().unwrap()
    }

    #[test]
    fn next_tick_adopts_the_complete_original_batch_and_native_consensus() {
        // The complete private original outlives the bounded native journal.
        let mut world = world(1);
        world.append_event(body("retained parent"), None).unwrap();
        let before = world.snapshot();
        let clock = TickClockDelta::ordinary_after(world.state.time);
        let mut native = world.clone();
        native.state.time = clock.time();
        let details = ["first original", "second original"];
        for detail in details {
            native.append_event(body(detail), None).unwrap();
        }
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let mut parts = indexed_parts(&world, &memory, clock.time(), &details);
        let pointer = parts.events.as_ptr();
        let source_fee = parts.fee.bytes();
        let mut io = io();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1000, || false).unwrap();
        let original = ReadyCommandFields::detach_tick_events(&mut parts, &mut ctx)
            .unwrap()
            .unwrap();
        assert_eq!(original.events().as_ptr(), pointer);
        assert_eq!(original.events().len(), 2);
        assert_eq!(original.events().last(), native.journal.events.last());
        assert!(parts.events.is_empty());
        assert!(parts.event_fee.is_none());
        assert!(parts.module_tick_routing_sample.is_some());
        assert_eq!(parts.fee.bytes(), source_fee);
        drop(parts);

        let stage =
            EffectEventStage::from_owned_next_tick(&world, clock, original, &mut ctx).unwrap();
        assert_eq!(stage.events().count(), 2);
        assert_eq!(stage.events().last(), native.journal.events.last());
        let mut fees = EventStageAllocations::default();
        let ready = stage
            .finish(
                &world,
                &fees,
                native.current_state_root_hash().unwrap(),
                &mut ctx,
            )
            .unwrap();
        assert_eq!(world.snapshot(), before);
        assert_eq!(ready.events().count(), 2);
        // Clock install belongs to the root; journal readiness never advances it.
        world.state.time = clock.time();
        ready.install(&mut world, &mut fees);
        assert_eq!(world.journal, native.journal);
        assert_eq!(world.tick_consensus_records, native.tick_consensus_records);
        assert_eq!(world.next_event_id, native.next_event_id);
        assert_eq!(world.next_event_id_era, native.next_event_id_era);
        assert_eq!(
            world.runtime_backpressure_stats.journal_events_evicted,
            native.runtime_backpressure_stats.journal_events_evicted
        );
        drop(ctx);
        drop(world);
        drop(fees);
        assert_eq!(memory.used(), 0);
    }

    #[test]
    fn detached_events_require_the_qualified_clock_pool_and_retained_parent() {
        let mut base_world = world(8);
        base_world
            .append_event(body("retained parent"), None)
            .unwrap();
        let before = base_world.snapshot();
        for expected in [
            "owned event candidate clock",
            "owned event pool",
            "owned event prefix",
            "owned event retained parent",
            "effect event stage base/pool",
        ] {
            let mut world = base_world.clone();
            let clock = TickClockDelta::ordinary_after(world.state.time);
            let memory = MemoryBudget::new(128 << 20, 0).unwrap();
            let mut parts = indexed_parts(&world, &memory, clock.time(), &["original"]);
            let mut quota = io();
            let mut ctx =
                ControlPageContext::new(&memory, &mut quota, work(), 1000, || false).unwrap();
            let original = ReadyCommandFields::detach_tick_events(&mut parts, &mut ctx)
                .unwrap()
                .unwrap();
            let error = match expected {
                "owned event candidate clock" => {
                    let wrong = TickClockDelta::ordinary_after(clock.time());
                    EffectEventStage::from_owned_next_tick(&world, wrong, original, &mut ctx)
                        .err()
                        .unwrap()
                }
                "owned event pool" => {
                    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
                    let mut quota = io();
                    let mut foreign_ctx =
                        ControlPageContext::new(&foreign, &mut quota, work(), 1000, || false)
                            .unwrap();
                    EffectEventStage::from_owned_next_tick(
                        &world,
                        clock,
                        original,
                        &mut foreign_ctx,
                    )
                    .err()
                    .unwrap()
                }
                "owned event prefix" => EffectEventStage::from_owned(&world, original, &mut ctx)
                    .err()
                    .unwrap(),
                "owned event retained parent" => {
                    let other_parent = world.clone();
                    EffectEventStage::from_owned_next_tick(&other_parent, clock, original, &mut ctx)
                        .err()
                        .unwrap()
                }
                _ => {
                    let stage =
                        EffectEventStage::from_owned_next_tick(&world, clock, original, &mut ctx)
                            .unwrap();
                    world.state.time = clock.time();
                    let rejected = stage
                        .finish(
                            &world,
                            &EventStageAllocations::default(),
                            String::new(),
                            &mut ctx,
                        )
                        .err()
                        .unwrap();
                    world.state.time = before.state.time;
                    rejected
                }
            };
            assert!(matches!(error, StageError::Invalid(reason) if reason == expected));
            assert_eq!(world.snapshot(), before);
            drop(ctx);
            drop(parts);
            assert_eq!(memory.used(), 0);
        }
    }

    #[test]
    fn canceled_handoff_preserves_indexed_rows_and_their_fees() {
        let world = world(8);
        let clock = TickClockDelta::ordinary_after(world.state.time);
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let mut parts = indexed_parts(&world, &memory, clock.time(), &["original"]);
        let mut io = io();
        let canceled = Cell::new(false);
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1000, || canceled.get()).unwrap();
        let before = memory.used();
        let pointer = parts.events.as_ptr();
        canceled.set(true);
        assert!(matches!(
            ReadyCommandFields::detach_tick_events(&mut parts, &mut ctx),
            Err(StageError::Control(_))
        ));
        assert_eq!(parts.events.as_ptr(), pointer);
        assert_eq!(parts.events.len(), 1);
        assert!(parts.event_fee.is_some());
        assert!(parts.module_tick_routing_sample.is_some());
        assert_eq!(memory.used(), before);
        drop(ctx);
        drop(parts);
        assert_eq!(memory.used(), 0);
    }
}

fn assert_effect_event_stage_err<T, E: std::fmt::Debug>(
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
