//! Original TC kernel and actual no-fail publication; not whole-E acceptance.
use super::*;
use crate::world::paged_actions::tests::{quota, work};

#[test]
fn tick_context_uses_candidate_clock_and_install_keeps_history_without_fee_accumulation() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut world = World::new();
    let mut ledger = EventStageAllocations::default();
    let mut previous = None;
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let baseline = memory.used();
    for tick in 1..=4 {
        let mut hot = world.clone();
        hot.state.time = tick;
        let root = hot.current_state_root_hash().unwrap();
        let expected = hot
            .build_tick_consensus_record_for_prepared_events(tick, &[], root.clone())
            .unwrap();
        let candidate = prepare_tick_publication(
            &world,
            Inputs {
                tick,
                events: std::iter::empty(),
                scan_events: 0,
                state_root: &root,
            },
            &memory,
            &mut ctx,
        )
        .unwrap();
        assert_eq!(candidate.values.last().unwrap(), &expected);
        if let Some(parent) = previous {
            assert_eq!(
                candidate.values.last().unwrap().block.header.parent_hash,
                parent
            );
        }
        previous = Some(expected.certificate.block_hash.clone());
        let held = memory.used();
        candidate.install(&mut world, &mut ledger);
        assert!(memory.used() <= held);
        assert_eq!(world.tick_consensus_records.len(), tick as usize);
        assert_eq!(ledger.consensus.len(), tick as usize);
        // Clock publication belongs to the enclosing complete Tick consumer.
        assert_eq!(world.state.time, 0);
        let fees: usize = ledger
            .consensus
            .iter()
            .flatten()
            .map(MemoryReservation::bytes)
            .sum();
        assert_eq!(
            memory.used(),
            baseline + fees + ledger.consensus_capacity.as_ref().unwrap().bytes()
        );
    }
    drop(world);
    drop(ledger);
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn tick_consensus_fatal_work_cancel_and_foreign_pool_leave_world_and_fees_unchanged() {
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(32 << 20, 0).unwrap();
    let world = World::new();
    let root = world.current_state_root_hash().unwrap();
    for case in 0..3 {
        let mut io = quota();
        let mut budget = work();
        if case == 0 {
            budget.visits_remaining = 0;
        }
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, budget, 1_000_000, || case == 1).unwrap();
        let baseline = memory.used();
        let result = prepare_tick_publication(
            &world,
            Inputs {
                tick: 1,
                events: std::iter::empty(),
                scan_events: 0,
                state_root: &root,
            },
            if case == 2 { &foreign } else { &memory },
            &mut ctx,
        );
        assert!(result.is_err());
        drop(result);
        assert!(ctx.is_poisoned());
        assert!(world.tick_consensus_records.is_empty());
        assert_eq!(world.state.time, 0);
        assert_eq!(memory.used(), baseline);
        assert_eq!(foreign.used(), 0);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn tick_consensus_exact_reservation_boundary_refunds_before_publication() {
    let world = World::new();
    let root = world.current_state_root_hash().unwrap();
    let measure = MemoryBudget::new(32 << 20, 0).unwrap();
    let needed = {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&measure, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = measure.used();
        let paid = prepare_tick_publication(
            &world,
            Inputs {
                tick: 1,
                events: std::iter::empty(),
                scan_events: 0,
                state_root: &root,
            },
            &measure,
            &mut ctx,
        )
        .unwrap();
        let held = measure.used();
        drop(paid);
        assert_eq!(measure.used(), baseline);
        drop(ctx);
        assert_eq!(measure.used(), 0);
        held
    };
    for available in [needed - 1, needed] {
        let memory = MemoryBudget::new(available, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let result = prepare_tick_publication(
            &world,
            Inputs {
                tick: 1,
                events: std::iter::empty(),
                scan_events: 0,
                state_root: &root,
            },
            &memory,
            &mut ctx,
        );
        if available == needed {
            assert!(result.is_ok());
            assert!(!ctx.is_poisoned());
        } else {
            assert!(matches!(&result, Err(StageError::Memory(_))));
            assert!(ctx.is_poisoned());
        }
        drop(result);
        assert_eq!(memory.used(), baseline);
        assert!(world.tick_consensus_records.is_empty());
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
