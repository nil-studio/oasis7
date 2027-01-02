//! Rebuild the private frame after a sealed batch fails during publication.
use super::super::super::super::build_factory::tests::with_live_owner_frame;
use super::super::super::super::rule_plan::tests::{bootstrap_paged_owner, raw_worker};
use super::*;
use crate::Journal;
use crate::world::paid_rule_budget_scope::decision_batch::history::tests::{
    COMMIT_BYTES, commit_bound, fixture as evidence,
};
use crate::world::paid_rule_budget_scope::decision_batch::release::tests::install as sign;
use oasis7_test_support::TestTempDir;
use oasis7_wasm_orchestrator::{LogicalBudgetArithmetic, LogicalUsage};
use oasis7_world_state::control_page_cbor::ControlPageError;
use std::fs::File;
use std::sync::atomic::AtomicBool;

pub(super) fn with_worker(run: impl FnOnce(&MemoryBudget, &File)) {
    use crate::world::paged_actions::raw_command_worker_tests::{binary, install};

    // A standalone raw worker owns its own sealed image, pages and pool.
    // No governed plan, shared distfs setup or heavy plan fixture lock.
    let (source_file, length) = binary();
    let memory = MemoryBudget::new(length.checked_add(700 << 20).unwrap(), 0).unwrap();
    let worker = install(source_file, length, &memory);
    let baseline = memory.used();
    run(&memory, &worker.file);
    assert_eq!(memory.used(), baseline);
    drop(worker);
    assert_eq!(memory.used(), 0);
}

#[test]
fn sealed_expiry_retries_on_same_owner_after_partial_publication() {
    let Some((_, mut req)) = guest() else {
        return;
    };
    let (mut source, exact) = late_publication_case();
    let fixture = sign::<Candidate<'_>>(&mut source, &mut req);
    let mut hot = source.clone();
    hot.state.time = 1;
    let snapshot = hot.clone();
    let before = hot.current_state_root_hash().unwrap();
    let start = hot.journal.events.len();
    let disk = TestTempDir::new("sealed-expiry-replay");
    let base = disk.join("base.json");
    let prefix = disk.join("prefix.json");
    let complete = disk.join("complete.json");
    snapshot.snapshot().save_json(base).unwrap();
    snapshot.journal.save_json(&prefix).unwrap();
    for event in hot.prepared_economic_contract_expiry_events_for_test(1) {
        hot.append_event(WorldEventBody::Domain(event), None)
            .unwrap();
    }
    let expected = &hot.journal.events[start..];
    assert_eq!(expected.len(), 2);
    let after = hot.current_state_root_hash().unwrap();
    assert_ne!(before, after);

    let ledger = LogicalBudgetArithmetic::new(LogicalUsage {
        calls: 2 + commit_bound().calls,
        fuel: req.limits.max_gas * 2,
        input_bytes: 2 << 20,
        request_bytes: 4 << 20,
        output_bytes: req.limits.max_output_bytes * 2,
        original_events: 2,
        ..commit_bound()
    });
    type Stop = Box<dyn FnMut() -> bool>;
    type Frame<'a, 'b, 'c, 'd> = TickFrame<'a, 'b, 'c, 'd, Pages, Pages, Stop>;
    let run = |frame: &mut Frame<'_, '_, '_, '_>, memory: &MemoryBudget, file: &File, limit| {
        assert_eq!(frame.clock.time(), 1);
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &before);
        let offset = frame.commands.stage.as_ref().unwrap().private_event_count();
        let stop = AtomicBool::new(false);
        let mut worker = raw_worker(file, &stop);
        worker.limits.max_request_bytes = 2 << 20;
        worker.limits.wall_time_ms = 30_000;
        let delivery = paid::Delivery {
            evidence: evidence(&fixture, MAX),
            request: &req,
            worker,
        };
        let mut probe = PaidProbe::new(memory, None, &req);
        // The artifact, request and logical allowances stay identical.
        // Only the terminal row reservation should fail at exact - 1.
        let result = frame.stage_paid_expiries(limit, ledger, delivery, &mut probe);
        assert_eq!(
            (probe.attempts, probe.selected, probe.total.calls),
            (2, 2, 2)
        );
        let stage = frame.commands.stage.as_ref().unwrap();
        let suffix = &stage.indexed_lifecycle_fields_for_test().2[offset..];
        if limit < exact {
            let Err(paid::Error::Publication(PagedActionError::Invalid(reason))) = result else {
                panic!("expected private publication capacity failure")
            };
            assert_eq!(reason, CAPACITY);
            assert_eq!(suffix, &expected[..1]);
            frame.control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                let retry = tx.contribute(|_| Ok::<_, ControlPageError>(()));
                assert!(retry.is_err());
            });
        } else {
            let settled = result.unwrap();
            let actual = LogicalUsage {
                original_events: 2,
                ..probe.total
            };
            assert_eq!(settled.used(), actual);
            assert_eq!(settled.outstanding(), commit_bound());
            assert!(settled.uses_budget(memory));
            assert_eq!(settled.reserved_bytes(), COMMIT_BYTES);
            assert_eq!(suffix, expected);
            // Persist the actual sealed-worker originals, never the Hot oracle.
            let mut journal = Journal::load_json(&prefix).unwrap();
            assert_eq!(journal.events.len(), start);
            journal.events.extend_from_slice(suffix);
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &after);
            journal.save_json(&complete).unwrap();
        }
        (offset, probe.total)
    };

    with_worker(|memory, file| {
        let (owner, _pages) = bootstrap_paged_owner(source, memory);
        let (owner, failed) = with_live_owner_frame(
            owner,
            || false,
            |frame, pool| run(frame, pool, file, exact - 1),
        );
        assert!(!complete.exists());
        assert_eq!(Journal::load_json(&prefix).unwrap(), snapshot.journal);
        // The old frame, transaction and control page have all been dropped.
        let (_, retried) =
            with_live_owner_frame(owner, || false, |frame, pool| run(frame, pool, file, exact));
        assert_eq!(failed, retried);
    });
    replay_tail(snapshot, &hot);

    let memory = MemoryBudget::new(512 << 20, 0).unwrap();
    recover_from_disk(&disk, &memory, &before, &hot);
    assert_eq!(memory.used(), 0);
}

// Exercise complete-Journal recovery on a fresh owner, without issuing a
// Stage S1 durability claim or re-running the candidate during recovery.
fn recover_from_disk(disk: &TestTempDir, memory: &MemoryBudget, before: &str, hot: &crate::World) {
    use crate::world::paged_actions::tests::{limits, no_stop, owner_world, parent, quota, work};
    use crate::{PagedCommandLimits, PagedReplayLimits, Snapshot, World};
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
    use oasis7_proto::memory_budget::MemoryClass;
    use oasis7_world_state::control_page_cbor::ControlPageContext;

    let snapshot = Snapshot::load_json(disk.join("base.json")).unwrap();
    let prefix = Journal::load_json(disk.join("prefix.json")).unwrap();
    let start = prefix.events.len();
    let restored = World::from_snapshot(snapshot, prefix).unwrap();
    assert_eq!(restored.current_state_root_hash().unwrap(), before);
    let (mut cold, pages) = bootstrap_paged_owner(restored, memory);
    let profile = PagedReplayLimits {
        maximum_event_encoded_bytes: 2 << 20,
        maximum_event_owned_bytes: 8 << 20,
        command: PagedCommandLimits {
            maximum_grant_owned_bytes: 8 << 20,
            maximum_effect_original_bytes: 2 << 20,
        },
    };
    // Install the suffix, replay the identical journal, then change only the
    // last retained event, preserving its original id and timestamp.
    for pass in 0..3 {
        let mut original = Journal::load_json(disk.join("complete.json")).unwrap();
        assert_eq!(original.events.len(), start + 2);
        assert_eq!(original, hot.journal);
        if pass == 2 {
            let event = original.events.last_mut().unwrap();
            let WorldEventBody::Domain(crate::DomainEvent::EconomicContractExpired {
                creator_reputation_delta,
                ..
            }) = &mut event.body
            else {
                panic!("missing final expiry")
            };
            *creator_reputation_delta ^= 1;
        }
        let head = parent(cold.roots().clone());
        let fence = head.fence().unwrap();
        let tick = head.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(head, [8; 32], &pages, memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 1_000_000, no_stop).unwrap();
        let mut sink = pages.clone();
        let result = cold.prepare_replay(&mut tx, &mut sink, &mut ctx, &original, profile);
        if pass == 2 {
            assert!(matches!(
                result,
                Err(PagedActionError::World(WorldError::JournalMismatch))
            ));
            assert!(ctx.is_poisoned());
            let guard = tx.guard();
            assert!(tx.seal_with_binding(&guard, &fence, tick).is_err());
            return;
        }
        let prepared = result.unwrap();
        assert_eq!(prepared.simulation_tick(), hot.state.time);
        let guard = tx.guard();
        let sealed = tx
            .seal_with_binding(&guard, &fence, prepared.simulation_tick())
            .unwrap();
        for node in &sealed.transition().new_nodes {
            sink.put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                memory
                    .reserve(node.bytes.len(), MemoryClass::Ordinary)
                    .unwrap()
                    .retain(node.bytes.clone()),
            )
            .unwrap();
        }
        cold = prepared
            .qualify(
                sealed.binding(),
                &sealed.transition().record.after,
                &mut ctx,
            )
            .unwrap()
            .install();
        let live = owner_world(&cold);
        assert_eq!(live.journal, original);
        assert_eq!(live.next_event_id, hot.next_event_id);
        assert_eq!(live.next_event_id_era, hot.next_event_id_era);
        assert_eq!(live.state.economic_contracts, hot.state.economic_contracts);
        assert_eq!(live.state.reputation_scores, hot.state.reputation_scores);
        assert_eq!(
            live.current_state_root_hash().unwrap(),
            hot.current_state_root_hash().unwrap()
        );
    }
}
