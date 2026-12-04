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
