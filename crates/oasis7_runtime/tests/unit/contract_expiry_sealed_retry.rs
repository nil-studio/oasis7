//! Rebuild the private frame after a sealed batch fails during publication.
use super::super::super::super::build_factory::tests::with_live_owner_frame;
use super::super::super::super::rule_plan::tests::{bootstrap_paged_owner, raw_worker};
use super::*;
use crate::world::paid_rule_budget_scope::decision_batch::history::tests::{
    COMMIT_BYTES, commit_bound, fixture as evidence,
};
use crate::world::paid_rule_budget_scope::decision_batch::release::tests::install as sign;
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
        assert_eq!((probe.attempts, probe.selected, probe.total.calls), (2, 2, 2));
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
            assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &after);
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
        // The old frame, transaction and control page have all been dropped.
        let (_, retried) = with_live_owner_frame(
            owner,
            || false,
            |frame, pool| run(frame, pool, file, exact),
        );
        assert_eq!(failed, retried);
    });
    replay_tail(snapshot, &hot);
}
