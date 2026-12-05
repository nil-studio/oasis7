use super::*;
use crate::{CapabilityGrant, EffectOrigin, PolicySet, ReceiptSigner};
use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_wasm_abi::CanonicalCborWorkV1;
use std::cell::Cell;

fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 10_000_000,
        bytes_remaining: 1 << 30,
        max_depth: 64,
        max_map_keys: 256,
        max_key_bytes: 4096,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    }
}
fn limits() -> OriginalLimits {
    OriginalLimits {
        encoded: 1 << 20,
        owned: 2 << 20,
    }
}
fn original_prefix() -> World {
    original_prefix_with_sizes([65_536, 65_536])
}
fn original_prefix_with_sizes(sizes: [usize; 2]) -> World {
    let mut world = World::new();
    world.runtime_memory_limits.max_journal_events = 64;
    world.add_capability(CapabilityGrant::allow_all("cap"));
    world.set_policy(PolicySet::allow_all());
    world.set_receipt_signer(ReceiptSigner::hmac_sha256(b"replay-original"));
    for (number, size) in sizes.into_iter().enumerate() {
        world
            .emit_effect(
                "http.request",
                serde_json::json!({"owned":"x".repeat(size),"number":number}),
                "cap",
                EffectOrigin::System,
            )
            .unwrap();
    }
    assert!(world.journal.events.len() >= 4);
    assert!(!world.tick_consensus_records.is_empty());
    world
}
fn payload_pointer(world: &World) -> *const u8 {
    world
        .journal
        .events
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::EffectQueued(intent) => {
                intent.params.get("owned")?.as_str().map(str::as_ptr)
            }
            _ => None,
        })
        .unwrap()
}

#[test]
fn paid_replay_adopter_funds_nonempty_original_prefix_and_tc_without_resigning() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut candidate = original_prefix();
    let expected_journal = candidate.journal.clone();
    let expected_tc = serde_json::to_vec(&candidate.tick_consensus_records).unwrap();
    let address = std::ptr::from_ref(&candidate);
    let external_payload = payload_pointer(&candidate);
    let mut ledger = EventStageAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let total = candidate.journal.events.len();
    let adopter = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits(),
        &mut ctx,
    )
    .unwrap();
    assert_eq!(std::ptr::from_ref(&candidate), address);
    assert_eq!(candidate.journal, expected_journal);
    assert_eq!(
        serde_json::to_vec(&candidate.tick_consensus_records).unwrap(),
        expected_tc
    );
    assert!(ledger.journal.iter().all(Option::is_some));
    assert!(ledger.consensus.iter().all(Option::is_some));
    assert_eq!(ledger.journal.len(), total);
    assert_eq!(
        ledger.consensus.len(),
        candidate.tick_consensus_records.len()
    );
    assert_ne!(payload_pointer(&candidate), external_payload);
    assert!(memory.used() >= 2 * 65_536);
    // A second recovery admission of already paid rows must preserve their
    // actual graphs and fees, rather than cloning and paying them yet again.
    drop(adopter);
    let paid_payload = payload_pointer(&candidate);
    let paid_bytes = memory.used();
    let adopter = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits(),
        &mut ctx,
    )
    .unwrap();
    assert_eq!(payload_pointer(&candidate), paid_payload);
    assert_eq!(memory.used(), paid_bytes);
    adopter
        .finish(&mut candidate, &mut ledger, &mut ctx)
        .unwrap();
    assert_eq!(candidate.journal, expected_journal);
    assert_eq!(
        serde_json::to_vec(&candidate.tick_consensus_records).unwrap(),
        expected_tc
    );
    drop(ctx);
    assert!(memory.used() >= 2 * 65_536);
    drop(candidate);
    assert!(memory.used() > 0);
    drop(ledger);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_replay_adopter_trims_original_rows_and_credit_after_complete_tail_only() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut candidate = original_prefix();
    let expected_last = candidate.journal.events.last().unwrap().clone();
    let expected_tc = candidate.tick_consensus_records.clone();
    let total = candidate.journal.events.len();
    let evicted = candidate.runtime_backpressure_stats.journal_events_evicted;
    candidate.runtime_memory_limits.max_journal_events = 1;
    let mut ledger = EventStageAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let adopter = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits(),
        &mut ctx,
    )
    .unwrap();
    assert_eq!(candidate.journal.events.len(), total);
    let before_trim = memory.used();
    adopter
        .finish(&mut candidate, &mut ledger, &mut ctx)
        .unwrap();
    assert_eq!(candidate.journal.events, [expected_last]);
    assert_eq!(candidate.journal.events.capacity(), 1);
    assert_eq!(ledger.journal.len(), 1);
    assert!(ledger.journal[0].is_some());
    assert_eq!(candidate.tick_consensus_records, expected_tc);
    assert_eq!(
        candidate.runtime_backpressure_stats.journal_events_evicted,
        evicted + (total - 1) as u64
    );
    assert!(memory.used() < before_trim);
    drop(ctx);
    drop(candidate);
    drop(ledger);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_replay_adopter_appends_one_paid_original_and_matches_hot_next_tick_tc() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut candidate = original_prefix();
    let mut hot = candidate.clone(); // Independent original builder oracle, test only.
    let intent = crate::EffectIntent {
        birth_era: None,
        intent_id: "replayed-next-tick".into(),
        kind: "http.request".into(),
        params: serde_json::json!({}),
        cap_ref: "cap".into(),
        origin: EffectOrigin::System,
    };
    let event = WorldEvent {
        id: candidate.journal.events.last().unwrap().id + 1,
        time: 1,
        caused_by: None,
        body: WorldEventBody::PolicyDecisionRecorded(crate::PolicyDecisionRecord::from_intent(
            &intent,
            crate::PolicyDecision::Allow,
        )),
    };
    hot.journal.events.push(event.clone());
    hot.state.time = 1;
    hot.runtime_memory_limits.max_journal_events = 1;
    hot.record_tick_consensus_for_tick(1).unwrap();
    candidate.runtime_memory_limits.max_journal_events = 1;
    let total = candidate.journal.events.len() + 1;
    let mut ledger = EventStageAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let adopter = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits(),
        &mut ctx,
    )
    .unwrap();
    let encoded = ctx.canonical_bytes(&event, limits().encoded).unwrap();
    let paid = ctx
        .decode_world_event_original_at_depth(&encoded, limits().owned, 1)
        .unwrap();
    adopter
        .append(&mut candidate, &mut ledger, paid, &mut ctx)
        .unwrap();
    drop(encoded);
    candidate.state.time = 1;
    // This component accepts an external root candidate. The full recovery
    // consumer must use its paid projection; this test compares the old TC
    // builder and does not grant that consumer qualification.
    let root = candidate.current_state_root_hash().unwrap();
    adopter
        .record_tick(&mut candidate, &mut ledger, 1, &root, &mut ctx)
        .unwrap();
    drop(root);
    assert_eq!(candidate.journal, hot.journal);
    assert_eq!(candidate.tick_consensus_records, hot.tick_consensus_records);
    assert_eq!(candidate.journal.events.len(), total);
    adopter
        .finish(&mut candidate, &mut ledger, &mut ctx)
        .unwrap();
    assert_eq!(candidate.tick_consensus_records, hot.tick_consensus_records);
    assert_eq!(candidate.journal.events, [event]);
    assert_eq!(candidate.journal.events.capacity(), 1);
    assert!(ledger.journal.iter().all(Option::is_some));
    assert!(ledger.consensus.iter().all(Option::is_some));
    drop(ctx);
    drop(candidate);
    drop(ledger);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_replay_adopter_late_owned_limit_failure_drops_prepared_prefix() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut candidate = original_prefix_with_sizes([65_536, 131_072]);
    let before = candidate.snapshot();
    let journal = candidate.journal.clone();
    let tc = candidate.tick_consensus_records.clone();
    let total = journal.events.len();
    assert!(matches!(
        &journal.events.last().unwrap().body,
        WorldEventBody::EffectQueued(intent)
            if intent.params["owned"].as_str().unwrap().len() == 131_072
    ));
    let mut ledger = EventStageAllocations::default();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let limits = OriginalLimits {
        encoded: 1 << 20,
        owned: 100_000,
    };
    // Establish on the actual original reader that every earlier row fits
    // this same limit. The final, genuinely larger Hot-produced row does not.
    for event in &journal.events[..total - 1] {
        let bytes = ctx.canonical_bytes(event, limits.encoded).unwrap();
        let paid = ctx
            .decode_world_event_original_at_depth(&bytes, limits.owned, 1)
            .unwrap();
        drop(paid);
        drop(bytes);
    }
    let error = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits,
        &mut ctx,
    )
    .err()
    .expect("the final original graph exceeds the concrete owned limit");
    assert!(matches!(
        error,
        StageError::Control(ControlPageError::Invalid("Action original allocation"))
    ));
    assert!(ctx.is_poisoned());
    assert_eq!(candidate.snapshot(), before);
    assert_eq!(candidate.journal, journal);
    assert_eq!(candidate.tick_consensus_records, tc);
    assert!(ledger.journal.is_empty());
    assert!(ledger.consensus.is_empty());
    drop(error);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_replay_adopter_cancelled_original_admission_has_no_partial_install() {
    let memory = MemoryBudget::new(128 << 20, 0).unwrap();
    let mut candidate = original_prefix();
    let before = candidate.snapshot();
    let original_journal = candidate.journal.clone();
    let original_tc = candidate.tick_consensus_records.clone();
    let pointer = payload_pointer(&candidate);
    let total = candidate.journal.events.len();
    let mut ledger = EventStageAllocations::default();
    let checks = Cell::new(0);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || {
        checks.set(checks.get() + 1);
        checks.get() >= 16
    })
    .unwrap();
    let error = ReplayJournal::begin(
        &mut candidate,
        &mut ledger,
        &memory,
        total,
        limits(),
        &mut ctx,
    )
    .err()
    .expect("cancel the concrete original-row adoption");
    assert!(checks.get() >= 16);
    assert!(ctx.is_poisoned());
    assert_eq!(candidate.snapshot(), before);
    assert_eq!(candidate.journal, original_journal);
    assert_eq!(candidate.tick_consensus_records, original_tc);
    assert_eq!(payload_pointer(&candidate), pointer);
    assert!(ledger.journal.is_empty());
    assert!(ledger.consensus.is_empty());
    drop(error);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn paid_replay_adopter_incomplete_or_cancelled_tail_cannot_finish() {
    for cancelled in [false, true] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let mut candidate = original_prefix();
        let total = candidate.journal.events.len() + 1;
        let mut ledger = EventStageAllocations::default();
        let stop = Cell::new(false);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || stop.get()).unwrap();
        let adopter = ReplayJournal::begin(
            &mut candidate,
            &mut ledger,
            &memory,
            total,
            limits(),
            &mut ctx,
        )
        .unwrap();
        stop.set(cancelled);
        assert!(
            adopter
                .finish(&mut candidate, &mut ledger, &mut ctx)
                .is_err()
        );
        assert!(ctx.is_poisoned());
        drop(ctx);
        // The full recovery consumer must destroy this sole private candidate;
        // this component does not promise rollback or publication authority.
        drop(candidate);
        drop(ledger);
        assert_eq!(memory.used(), 0);
    }
}
