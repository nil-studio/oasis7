//! Actual consuming-owner replay, using an original Hot-produced Journal.
use super::*;
use crate::world::paged_actions::tests::{
    Pages, bootstrap, bootstrap_with_roots, limits as tx_limits, no_stop, pages, parent, quota,
    work,
};
use oasis7_formal_protocol::incremental_value::ValueTreeError;

fn replay_limits() -> PagedReplayLimits {
    PagedReplayLimits {
        maximum_event_encoded_bytes: 2 << 20,
        maximum_event_owned_bytes: 8 << 20,
        command: PagedCommandLimits {
            maximum_grant_owned_bytes: 8 << 20,
            maximum_effect_original_bytes: 2 << 20,
        },
    }
}
fn fixture() -> World {
    let mut world = World::new();
    world
        .capabilities
        .insert("cap".into(), crate::CapabilityGrant::allow_all("cap"));
    world.set_policy(crate::PolicySet::allow_all());
    world.set_receipt_signer(crate::ReceiptSigner::hmac_sha256(b"original-replay"));
    world
        .emit_effect(
            "prefix",
            serde_json::json!({"old":"x".repeat(4096)}),
            "cap",
            crate::EffectOrigin::System,
        )
        .unwrap();
    world
}
fn owner(world: World, p: &Pages) -> PagedActionWorld<Pages> {
    bootstrap_replay_effects(bootstrap(world, p), p)
}

fn bootstrap_replay_effects(value: PagedActionWorld<Pages>, p: &Pages) -> PagedActionWorld<Pages> {
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&p.memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    value
        .bootstrap_effects(&mut p.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
#[test]
fn consuming_replay_preserves_original_signed_ack_ids_prefix_and_tick_consensus() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let baseline = fixture();
    let mut hot = baseline.clone();
    hot.state.time = 1;
    hot.emit_effect(
        "tail",
        serde_json::json!({"new":[1,2,"原件"]}),
        "cap",
        crate::EffectOrigin::System,
    )
    .unwrap();
    let receipt = hot
        .receipt_for_effect(
            hot.pending_effects.front().unwrap(),
            "ok".into(),
            serde_json::json!({"done":true}),
            Some(2),
        )
        .unwrap();
    hot.ingest_receipt(receipt).unwrap();
    let original = hot.journal.clone();
    assert!(
        original
            .events
            .iter()
            .any(|e| matches!(&e.body,WorldEventBody::ReceiptAppended(r) if r.signature.is_some()))
    );
    let cold = owner(baseline, &p);
    let address = std::ptr::from_ref(&*cold.state().world);
    let parent = parent(cold.roots().clone());
    let fence = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let prepared = cold
        .prepare_replay(
            &mut tx,
            &mut p.clone(),
            &mut ctx,
            &original,
            replay_limits(),
        )
        .unwrap();
    assert_eq!(prepared.simulation_tick(), hot.state.time);
    let guard = tx.guard();
    let sealed = tx
        .seal_with_binding(&guard, &fence, prepared.simulation_tick())
        .unwrap();
    for node in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
    }
    let cold = prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install();
    assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    assert_eq!(cold.state().world.journal, original);
    assert_eq!(
        cold.state().world.tick_consensus_records,
        hot.tick_consensus_records
    );
    assert_eq!(cold.state().world.next_event_id, hot.next_event_id);
    assert_eq!(cold.state().world.next_intent_id, hot.next_intent_id);
    let snapshot = cold.snapshot(&mut ctx, 16 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    drop(snapshot);
    drop(cold);
    drop(sealed);
    drop(guard);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn consuming_replay_rejects_changed_retained_prefix_and_poison_prevents_seal() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let baseline = fixture();
    let mut journal = baseline.journal.clone();
    let WorldEventBody::PolicyDecisionRecorded(record) = &mut journal.events[0].body else {
        panic!("missing actual policy prefix")
    };
    record.effect_kind.push_str("-changed");
    let cold = owner(baseline, &p);
    let parent = parent(cold.roots().clone());
    let fence = parent.fence().unwrap();
    let tick = parent.roots.simulation_tick;
    let mut tx = ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let error = cold
        .prepare_replay(&mut tx, &mut p.clone(), &mut ctx, &journal, replay_limits())
        .err()
        .expect("changed prefix accepted");
    assert!(matches!(
        &error,
        PagedActionError::World(WorldError::JournalMismatch)
    ));
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert_paged_replay_err(
        &tx.seal_with_binding(&guard, &fence, tick),
        "tx.seal_with_binding(&guard, &fence, tick)",
    );
    drop(guard);
    drop(error);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn consuming_replay_cannot_install_a_sealed_old_simulation_tick() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let baseline = fixture();
    let mut hot = baseline.clone();
    hot.state.time = 1;
    hot.emit_effect(
        "tail",
        serde_json::Value::Null,
        "cap",
        crate::EffectOrigin::System,
    )
    .unwrap();
    let journal = hot.journal.clone();
    let cold = owner(baseline, &p);
    let parent = parent(cold.roots().clone());
    let old_tick = parent.roots.simulation_tick;
    let fence = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let prepared = cold
        .prepare_replay(&mut tx, &mut p.clone(), &mut ctx, &journal, replay_limits())
        .unwrap();
    assert_eq!(prepared.simulation_tick(), 1);
    assert_ne!(old_tick, prepared.simulation_tick());
    let guard = tx.guard();
    let sealed = tx.seal_with_binding(&guard, &fence, old_tick).unwrap();
    let error = prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .err()
        .expect("old tick produced Ready");
    assert!(matches!(
        &error,
        PagedActionError::Invalid("replay simulation tick")
    ));
    assert!(ctx.is_poisoned());
    drop(error);
    drop(sealed);
    drop(guard);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}

struct ObservedSink<'a> {
    pages: Pages,
    writes: &'a std::cell::Cell<usize>,
}
impl ValueNodeWriter for ObservedSink<'_> {
    fn put_node(
        &mut self,
        id: [u8; 32],
        bytes: ReservedValue<Vec<u8>>,
    ) -> Result<(), oasis7_formal_protocol::incremental_value::ValueTreeError> {
        self.pages.put_node(id, bytes)?;
        self.writes.set(self.writes.get().checked_add(1).unwrap());
        Ok(())
    }
}
#[test]
fn consuming_replay_cancel_or_panic_after_real_immutable_output_never_returns_a_candidate() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use std::{
        cell::Cell,
        panic::{AssertUnwindSafe, catch_unwind},
    };
    for panic_mode in [false, true] {
        let memory = MemoryBudget::new(256 << 20, 0).unwrap();
        let p = pages(&memory);
        let baseline = fixture();
        let mut hot = baseline.clone();
        hot.state.time = 1;
        hot.emit_effect(
            "tail",
            serde_json::json!({"owned":"z".repeat(65536)}),
            "cap",
            crate::EffectOrigin::System,
        )
        .unwrap();
        let journal = hot.journal.clone();
        let unchanged = journal.clone();
        let cold = owner(baseline, &p);
        let parent = parent(cold.roots().clone());
        let fence = parent.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
        let writes = Cell::new(0);
        let hit = Cell::new(false);
        let mut quota = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, || {
            if writes.get() > 0 {
                hit.set(true);
                if panic_mode {
                    panic!("after actual replay output")
                }
                true
            } else {
                false
            }
        })
        .unwrap();
        let mut sink = ObservedSink {
            pages: p.clone(),
            writes: &writes,
        };
        let result = catch_unwind(AssertUnwindSafe(|| {
            cold.prepare_replay(&mut tx, &mut sink, &mut ctx, &journal, replay_limits())
        }));
        assert!(hit.get());
        assert!(writes.get() > 0);
        if panic_mode {
            assert_paged_replay_err(&result, "result")
        } else {
            let error = result
                .unwrap()
                .err()
                .expect("cancelled replay returned a candidate");
            assert!(
                matches!(
                    &error,
                    PagedActionError::Page(ControlPageError::Value(ValueTreeError::Cancelled))
                        | PagedActionError::Page(ControlPageError::Canonical(
                            oasis7_wasm_abi::CanonicalCborStreamError::Cancelled
                        ))
                ),
                "{error:?}"
            );
            drop(error);
        }
        assert!(ctx.is_poisoned());
        assert_eq!(journal, unchanged);
        let guard = tx.guard();
        assert_paged_replay_err(
            &tx.seal_with_binding(&guard, &fence, 1),
            "tx.seal_with_binding(&guard, &fence, 1)",
        );
        drop(guard);
        drop(sink);
        drop(ctx);
        drop(p);
        assert_eq!(memory.used(), 0);
    }
}
#[test]
fn consuming_replay_late_unknown_ack_preserves_paid_error_and_cannot_seal() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let baseline = fixture();
    let mut hot = baseline.clone();
    hot.state.time = 1;
    hot.emit_effect(
        "tail",
        serde_json::Value::Null,
        "cap",
        crate::EffectOrigin::System,
    )
    .unwrap();
    let mut journal = hot.journal.clone();
    let missing = "missing-original-".repeat(4096);
    journal.events.push(WorldEvent {
        id: hot.next_event_id,
        time: 1,
        caused_by: None,
        body: WorldEventBody::ReceiptAppended(crate::EffectReceipt {
            intent_id: missing.clone(),
            birth_era: None,
            world: None,
            intent_payload_digest: None,
            status: "ok".into(),
            payload: serde_json::Value::Null,
            cost_cents: None,
            signature: None,
        }),
    });
    let unchanged = journal.clone();
    let cold = owner(baseline, &p);
    let parent = parent(cold.roots().clone());
    let fence = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let error = cold
        .prepare_replay(&mut tx, &mut p.clone(), &mut ctx, &journal, replay_limits())
        .err()
        .expect("unknown ACK accepted");
    assert!(matches!(&error, PagedActionError::Effects(_)));
    let detail = format!("{error:?}");
    assert!(
        detail.contains("PaidWorld")
            && detail.contains("ReceiptUnknownIntent")
            && detail.contains(&missing)
    );
    assert!(ctx.is_poisoned());
    assert_eq!(journal, unchanged);
    let guard = tx.guard();
    assert_paged_replay_err(
        &tx.seal_with_binding(&guard, &fence, 1),
        "tx.seal_with_binding(&guard, &fence, 1)",
    );
    drop(guard);
    drop(ctx);
    drop(p);
    assert!(memory.used() >= missing.len());
    drop(error);
    assert_eq!(memory.used(), 0);
}

fn install_original(
    cold: PagedActionWorld<Pages>,
    p: &Pages,
    journal: &Journal,
) -> PagedActionWorld<Pages> {
    let base = parent(cold.roots().clone());
    let fence = base.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(base, [8; 32], p, &p.memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx =
        ControlPageContext::new(&p.memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let prepared = cold
        .prepare_replay(&mut tx, &mut p.clone(), &mut ctx, journal, replay_limits())
        .unwrap();
    let guard = tx.guard();
    let sealed = tx
        .seal_with_binding(&guard, &fence, prepared.simulation_tick())
        .unwrap();
    for node in &sealed.transition().new_nodes {
        p.clone()
            .put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                p.memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
    }
    prepared
        .qualify(
            sealed.binding(),
            &sealed.transition().record.after,
            &mut ctx,
        )
        .unwrap()
        .install()
}
#[test]
fn consuming_replay_original_trusted_command_closes_its_pending_context_on_the_real_cold_prefix() {
    let (baseline, commit) =
        crate::tests::capability_command_raw_publication_transaction_regressions::captured_command(
        );
    let AuthEvent::CommandCommitted {
        effect_receipt_links,
        ..
    } = &commit
    else {
        panic!("missing real command")
    };
    assert!(!effect_receipt_links.is_empty());
    assert!(!baseline.capability_invocation_contexts.is_empty());
    let mut hot = baseline.clone();
    hot.append_event_for_test(WorldEventBody::CapabilityAuthorization(commit), None)
        .unwrap();
    let original = hot.journal.clone();
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let cold = owner(baseline, &p);
    assert!(cold.state().world.pending_effects.is_empty());
    assert!(
        cold.state()
            .world
            .capability_effect_receipt_links
            .is_empty()
    );
    let address = std::ptr::from_ref(&*cold.state().world);
    let cold = install_original(cold, &p, &original);
    assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    assert_eq!(cold.state().world.journal, original);
    assert_eq!(
        cold.state().world.tick_consensus_records,
        hot.tick_consensus_records
    );
    assert_eq!(
        cold.state().world.capability_authorization_root,
        hot.capability_authorization_root
    );
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let snapshot = cold.snapshot(&mut ctx, 32 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    assert!(!snapshot.capability_effect_receipt_links.is_empty());
    drop(snapshot);
    drop(cold);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn consuming_replay_full_original_command_activity_has_its_own_nonce_commit() {
    let (baseline,produced)=crate::tests::capability_command_raw_publication_transaction_regressions::captured_command_full_tail();
    let prefix = baseline.journal.events.len();
    let journal = produced.journal.clone();
    assert!(
        journal.events[prefix..]
            .iter()
            .any(|e| matches!(&e.body, WorldEventBody::ModuleStateUpdated(_)))
    );
    assert!(
        journal.events[prefix..]
            .iter()
            .any(|e| matches!(&e.body, WorldEventBody::EffectQueued(_)))
    );
    assert!(matches!(
        journal.events.last().map(|e| &e.body),
        Some(WorldEventBody::CapabilityAuthorization(
            AuthEvent::CommandCommitted { .. }
        ))
    ));
    let hot = World::from_snapshot(baseline.snapshot(), journal.clone())
        .expect("original full replay oracle");
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let cold = owner(baseline, &p);
    let address = std::ptr::from_ref(&*cold.state().world);
    let cold = install_original(cold, &p, &journal);
    assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    assert!(cold.state().world.pending_effects.is_empty());
    assert!(cold.state().world.inflight_effects.is_empty());
    assert!(
        cold.state()
            .world
            .capability_effect_receipt_links
            .is_empty()
    );
    assert_eq!(cold.state().world.journal, hot.journal);
    assert_eq!(
        cold.state().world.tick_consensus_records,
        hot.tick_consensus_records
    );
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let snapshot = cold.snapshot(&mut ctx, 32 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    assert!(!snapshot.capability_nonce_records.is_empty());
    assert!(!snapshot.capability_effect_receipt_links.is_empty());
    drop(snapshot);
    drop(cold);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}
#[test]
fn consuming_replay_full_original_activity_without_its_commit_is_rejected_like_hot() {
    let (baseline,produced)=crate::tests::capability_command_raw_publication_transaction_regressions::captured_command_full_tail();
    let mut journal = produced.journal.clone();
    let removed = journal.events.pop().unwrap();
    assert!(matches!(
        removed.body,
        WorldEventBody::CapabilityAuthorization(AuthEvent::CommandCommitted { .. })
    ));
    let expected = World::from_snapshot(baseline.snapshot(), journal.clone())
        .expect_err("Hot accepted incomplete command");
    assert!(matches!(expected, WorldError::JournalMismatch));
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let cold = owner(baseline, &p);
    let parent = parent(cold.roots().clone());
    let fence = parent.fence().unwrap();
    let mut tx = ExecutionTransaction::begin(parent, [8; 32], &p, &memory, tx_limits()).unwrap();
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let error = cold
        .prepare_replay(&mut tx, &mut p.clone(), &mut ctx, &journal, replay_limits())
        .err()
        .expect("Cold accepted incomplete command");
    assert!(matches!(
        &error,
        PagedActionError::World(WorldError::JournalMismatch)
    ));
    assert!(ctx.is_poisoned());
    let guard = tx.guard();
    assert_paged_replay_err(
        &tx.seal_with_binding(&guard, &fence, produced.state.time),
        "tx.seal_with_binding(&guard, &fence, produced.state.time)",
    );
    drop(guard);
    drop(error);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn consuming_replay_reconciled_action_counter_is_visible_to_the_next_real_safe_alternative() {
    use crate::world::safe_alternative::tests::{execute, fixture, proposal, signed};
    use oasis7_client_api::safe_alternative::SafeAlternativeOperationV1 as Op;
    let (mut baseline, private) = fixture();
    let proposed = baseline
        .apply_authenticated_safe_alternative(&proposal(&private, "replay-after-cause"))
        .unwrap();
    let confirmed = baseline
        .apply_authenticated_safe_alternative(&signed(
            &private,
            Op::Confirm {
                request_id: proposed["request_id"].as_str().unwrap().into(),
                generation: proposed["generation"].as_u64().unwrap(),
                candidate_id: proposed["candidates"][0]["candidate_id"]
                    .as_str()
                    .unwrap()
                    .into(),
                candidate_digest: proposed["candidates"][0]["candidate_digest"]
                    .as_str()
                    .unwrap()
                    .into(),
                confirmation_id: "confirm".into(),
                valid_until_tick: 15,
            },
        ))
        .unwrap();
    let before = baseline.next_action_id;
    let mut produced = baseline.clone();
    let causal = produced.allocate_next_action_id();
    assert_eq!(causal, before);
    produced
        .append_event_for_test(
            WorldEventBody::Domain(crate::DomainEvent::ActionAccepted {
                action_id: causal,
                action_kind: "recovery-cause".into(),
                actor_id: "agent".into(),
                eta_ticks: 0,
                notes: Vec::new(),
            }),
            Some(crate::CausedBy::Action(causal)),
        )
        .unwrap();
    let bound = produced
        .apply_authenticated_safe_alternative(&execute(&private, &confirmed))
        .unwrap();
    assert_eq!(
        bound["authorization"]["action_id"].as_u64(),
        Some(before + 1)
    );
    let journal = produced.journal.clone();
    let hot = World::from_snapshot(baseline.snapshot(), journal.clone())
        .expect("original action/SafeAlt replay oracle");
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let p = pages(&memory);
    let cold = owner(baseline, &p);
    let cold = install_original(cold, &p, &journal);
    assert_eq!(cold.state().world.next_action_id, hot.next_action_id);
    let mut quota = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut quota, work(), 1_000_000, no_stop).unwrap();
    let snapshot = cold.snapshot(&mut ctx, 32 << 20).unwrap();
    assert_eq!(&*snapshot, &hot.snapshot());
    assert!(snapshot.pending_actions.iter().any(|a| a.id == before + 1));
    drop(snapshot);
    drop(cold);
    drop(ctx);
    drop(p);
    assert_eq!(memory.used(), 0);
}

#[test]
fn stage_s1_original_replays_only_the_paid_suffix_and_binds_both_roots() {
    use oasis7_proto::orthogonal_intent::BlobRefList;
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalWrite,
    };

    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let baseline = fixture();
    let retained = baseline.journal.events.len();
    let mut emitted = baseline.clone();
    emitted
        .emit_effect(
            "original-suffix",
            serde_json::json!({"delta": true}),
            "cap",
            crate::EffectOrigin::System,
        )
        .unwrap();
    let WorldEventBody::EffectQueued(intent) = &emitted.journal.events.last().unwrap().body else {
        panic!("effect publication should end with the queue event");
    };
    // Live emission also writes a policy audit. Build an enqueue-only WAL
    // suffix with the native event allocator so the retained IDs stay contiguous.
    let mut source = baseline.clone();
    source
        .append_event_for_test(WorldEventBody::EffectQueued(intent.clone()), None)
        .unwrap();
    let hot = World::from_snapshot(baseline.snapshot(), source.journal)
        .expect("enqueue-only suffix should replay through the Hot oracle");
    let expected = install_original(owner(baseline.clone(), &pages), &pages, &hot.journal);
    let expected_roots = expected.roots().canonical_bytes().unwrap();
    let limits = StageS1OriginalLimits {
        payload_bytes: 2 << 20,
        metadata_bytes: 2 << 20,
        event_bytes: 2 << 20,
    };
    let identity = StageS1OriginalExpectation {
        tick: 1,
        leader_epoch: 1,
        parent_ledger: [7; 32],
    };
    #[derive(PartialEq)]
    enum ReplayCase {
        WrongParent,
        WrongPosition,
        WrongAfter,
        SealCancelled,
        SessionEvent,
        Accepted,
    }
    for case in [
        ReplayCase::WrongParent,
        ReplayCase::WrongPosition,
        ReplayCase::WrongAfter,
        ReplayCase::SealCancelled,
        ReplayCase::SessionEvent,
        ReplayCase::Accepted,
    ] {
        let cold = owner(baseline.clone(), &pages);
        let canonical_parent = cold.roots().canonical_bytes().unwrap();
        let mut events = hot.journal.events[retained..].to_vec();
        assert_eq!(events.len(), 1);
        if case == ReplayCase::WrongPosition {
            events[0].id += 1;
        }
        if case == ReplayCase::SessionEvent {
            let session_world = crate::world::participant_tests::fixture();
            let certificate_bytes =
                crate::world::session_delegation_tests::certificate(&session_world, 72).encode();
            events[0].body =
                WorldEventBody::CapabilityAuthorization(AuthEvent::SessionDelegationRegistered {
                    certificate_bytes,
                    host_tick: 1,
                });
        }
        let original = StageS1OriginalWrite {
            identity,
            deterministic_time_ms: 1000,
            parent_roots: if case == ReplayCase::WrongParent {
                &expected_roots
            } else {
                &canonical_parent
            },
            next_roots: if case == ReplayCase::WrongAfter {
                &canonical_parent
            } else {
                &expected_roots
            },
            state_root: "state-root",
            authorization_root: "authorization-root",
            receipts_root: "receipts-root",
            operations: &[],
            events: &events,
            tail: 0..events.len(),
            consumed: &BlobRefList::default(),
        };
        let source = parent(cold.roots().clone());
        let fence = source.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(source, [8; 32], &pages, &memory, tx_limits()).unwrap();
        let mut io = quota();
        let polls = std::cell::Cell::new(None);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || {
            if let Some(remaining) = polls.get() {
                if remaining == 0 {
                    return true;
                }
                polls.set(Some(remaining - 1));
            }
            false
        })
        .unwrap();
        let image = ctx
            .encode_stage_s1_original_record(&original, limits)
            .unwrap();
        let data = ctx
            .decode_stage_s1_original_record(image.payload(), identity, limits)
            .unwrap();
        let prepared = cold.prepare_stage_s1_original_replay(
            &mut tx,
            &mut pages.clone(),
            &mut ctx,
            &data,
            replay_limits(),
        );
        if case == ReplayCase::WrongParent {
            assert!(matches!(
                prepared,
                Err(PagedActionError::Invalid("original replay parent RootSet"))
            ));
            continue;
        }
        if case == ReplayCase::WrongPosition {
            assert!(matches!(
                prepared,
                Err(PagedActionError::World(WorldError::JournalMismatch))
            ));
            continue;
        }
        if case == ReplayCase::SessionEvent {
            assert!(matches!(
                prepared,
                Err(PagedActionError::Unsupported(
                    "Stage S1 original event replay"
                ))
            ));
            continue;
        }
        let prepared = prepared.unwrap();
        if case == ReplayCase::SealCancelled {
            // Pass the guard preflight and stop inside the seal's first Work debit.
            polls.set(Some(5));
        }
        let ready = prepared.seal_stage_s1_original(tx, &fence, &mut ctx);
        if case == ReplayCase::SealCancelled {
            assert!(matches!(
                ready,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::Cancelled
                )))
            ));
            assert!(ctx.is_poisoned());
            continue;
        }
        if case == ReplayCase::WrongAfter {
            assert!(matches!(
                ready,
                Err(PagedActionError::Invalid("original replay after RootSet"))
            ));
            continue;
        }
        let (ready, sealed) = ready.unwrap();
        let restored = ready.install();
        assert_eq!(restored.roots(), &sealed.transition().record.after);
        assert_eq!(restored.roots(), expected.roots());
        assert_eq!(restored.state().world.journal, hot.journal);
        assert_eq!(restored.state().world.next_intent_id, hot.next_intent_id);
    }
}

#[test]
fn signed_stage_s1_replay_qualifies_only_the_actual_authorization_root() {
    use crate::world::{session_delegation_tests, step_staged_clock::TickClockDelta};
    use ed25519_dalek::SigningKey;
    use oasis7_client_api::orthogonal_response::AuthorityOperation;
    use oasis7_proto::orthogonal_intent::{BlobRefList, SessionRevocation};
    use oasis7_world_state::control_page_cbor::{
        StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalLimits,
        StageS1OriginalOperation, StageS1OriginalReceipt, StageS1OriginalWrite,
    };

    const COMMIT: u64 = 7;
    const MAXIMUM: usize = 2 << 20;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let baseline = session_delegation_tests::registered_world();
    let world_id = &baseline.chain_resource_manifest.world_id;
    let mut matching = RootSetV1::empty(world_id.clone(), [9; 32]).unwrap();
    matching.simulation_tick = baseline.state.time;
    let certificate = session_delegation_tests::certificate(&baseline, 72);
    let register = certificate.encode();
    let mut revocation = SessionRevocation {
        world_id: certificate.world_id,
        actor_id: certificate.actor_id,
        revoked_epoch: 0,
        revocation_nonce: 1,
        signature: [0; 64],
    };
    revocation.sign(&SigningKey::from_bytes(&[72; 32])).unwrap();
    let revoke = revocation.encode().to_vec();
    let start = baseline.journal.events.len();
    let mut hot = baseline.clone();
    hot.state.time = TickClockDelta::ordinary_after(baseline.state.time).time();
    hot.append_capability_authorization_event_batch(vec![
        AuthEvent::SessionDelegationRegistered {
            certificate_bytes: register.clone(),
            host_tick: COMMIT,
        },
        AuthEvent::SessionDelegationRevoked {
            revocation_bytes: revoke.clone(),
            host_tick: COMMIT,
        },
    ])
    .unwrap();
    let events = &hot.journal.events[start..];
    let expected = install_original(
        bootstrap_replay_effects(
            bootstrap_with_roots(baseline.clone(), &pages, &matching),
            &pages,
        ),
        &pages,
        &hot.journal,
    );
    let authorization = &expected.state().world.capability_authorization_root;
    assert_eq!(authorization, &hot.capability_authorization_root);
    let identity = StageS1OriginalExpectation {
        tick: COMMIT,
        leader_epoch: 1,
        parent_ledger: [9; 32],
    };
    let limits = StageS1OriginalLimits {
        payload_bytes: MAXIMUM,
        metadata_bytes: MAXIMUM,
        event_bytes: MAXIMUM,
    };

    #[derive(PartialEq, Eq)]
    enum OriginalCase {
        ForeignWorld,
        WrongAuthorization,
        Valid,
    }
    for case in [
        OriginalCase::ForeignWorld,
        OriginalCase::WrongAuthorization,
        OriginalCase::Valid,
    ] {
        let mut roots = matching.clone();
        let mut after_roots = expected.roots().clone();
        if case == OriginalCase::ForeignWorld {
            roots.world_id = "foreign-root-world".into();
            after_roots.world_id = roots.world_id.clone();
        }
        let after = after_roots.canonical_bytes().unwrap();
        let cold = bootstrap_replay_effects(
            bootstrap_with_roots(baseline.clone(), &pages, &roots),
            &pages,
        );
        let before = cold.roots().canonical_bytes().unwrap();
        let source = parent(cold.roots().clone());
        let fence = source.fence().unwrap();
        let mut tx =
            ExecutionTransaction::begin(source, [8; 32], &pages, &memory, tx_limits()).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, no_stop).unwrap();
        let operations = [&register, &revoke]
            .into_iter()
            .enumerate()
            .map(|(ordinal, original)| {
                let event = &events[ordinal];
                let event_digest = ctx.canonical_sha256(event).unwrap();
                let mut receipt_hash = [0; 32];
                hex::decode_to_slice(event_digest.as_bytes(), &mut receipt_hash).unwrap();
                let receipt = AuthorityOperation {
                    actor_pubkey: certificate.actor_id,
                    session_epoch: ordinal as u32,
                    commit_tick: COMMIT.into(),
                    receipt_hash,
                    repeated: false,
                };
                let (kind, receipt) = if ordinal == 0 {
                    (
                        StageS1OriginalKind::Register,
                        StageS1OriginalReceipt::Register(receipt),
                    )
                } else {
                    (
                        StageS1OriginalKind::Revoke,
                        StageS1OriginalReceipt::Revoke(receipt),
                    )
                };
                StageS1OriginalOperation {
                    kind,
                    receipt,
                    original: original.clone(),
                    actor: certificate.actor_id,
                    epoch: 0,
                    sequence: ordinal as u64,
                    digest: *blake3::hash(original).as_bytes(),
                    ordinal: ordinal as u32,
                    event_start: ordinal,
                    event_end: ordinal + 1,
                    spend: 0,
                }
            })
            .collect::<Vec<_>>();
        let image = ctx
            .encode_stage_s1_original_record(
                &StageS1OriginalWrite {
                    identity,
                    deterministic_time_ms: 7_000,
                    parent_roots: &before,
                    next_roots: &after,
                    state_root: "state-root",
                    authorization_root: if case == OriginalCase::WrongAuthorization {
                        "wrong-authorization-root"
                    } else {
                        authorization
                    },
                    receipts_root: "receipts-root",
                    operations: &operations,
                    events,
                    tail: events.len()..events.len(),
                    consumed: &BlobRefList::default(),
                },
                limits,
            )
            .unwrap();
        let original = ctx
            .decode_stage_s1_original_record(image.payload(), identity, limits)
            .unwrap();
        let prepared = cold.prepare_stage_s1_authority_original_replay(
            &mut tx,
            &mut pages.clone(),
            &mut ctx,
            &original,
            replay_limits(),
            MAXIMUM,
        );
        let expected_error = match case {
            OriginalCase::ForeignWorld => Some("Stage S1 authority replay world"),
            OriginalCase::WrongAuthorization => Some("original replay authorization root"),
            OriginalCase::Valid => None,
        };
        if let Some(expected) = expected_error {
            assert!(
                matches!(prepared, Err(PagedActionError::Invalid(reason)) if reason == expected)
            );
            assert!(ctx.is_poisoned());
            continue;
        }
        let prepared = prepared.unwrap();
        let (ready, sealed) = prepared
            .seal_stage_s1_original(tx, &fence, &mut ctx)
            .unwrap();
        let restored = ready.install();
        assert_eq!(restored.roots(), &sealed.transition().record.after);
        assert_eq!(
            &restored.state().world.capability_authorization_root,
            authorization
        );
        assert_eq!(
            restored
                .state()
                .world
                .capability_revocation_state
                .session_delegations,
            hot.capability_revocation_state.session_delegations
        );
        assert_eq!(restored.state().world.journal, hot.journal);
    }
}

fn assert_paged_replay_err<T, E: std::fmt::Debug>(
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
