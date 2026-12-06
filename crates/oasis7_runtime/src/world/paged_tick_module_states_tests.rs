//! Sparse module-state candidate and prepared-install regressions.
use super::*;
use crate::world::World;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{cell::Cell, rc::Rc};

#[test]
fn sparse_rows_read_latest_replace_same_key_and_leave_base_unchanged() {
    let mut base = World::new();
    base.state
        .module_states
        .insert("base".into(), vec![1, 2, 3]);
    let before = serde_cbor::to_vec(&base.state).unwrap();
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = ModuleStateRows::new(&base);

    assert_eq!(rows.read("base", &mut ctx).unwrap(), Some(&[1, 2, 3][..]));
    assert_eq!(rows.read("missing", &mut ctx).unwrap(), None);
    rows.contribute_state("base", &[7; 4096], &mut ctx).unwrap();
    assert_eq!(rows.read("base", &mut ctx).unwrap(), Some(&[7; 4096][..]));
    let first_value_used = memory.used();

    rows.contribute_state("base", &[8, 9], &mut ctx).unwrap();
    assert_eq!(rows.read("base", &mut ctx).unwrap(), Some(&[8, 9][..]));
    assert!(
        memory.used() < first_value_used,
        "replacing the old latest value must release its paid Vec backing"
    );
    assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), before);

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn factory_branch_reads_parent_drops_without_mutation_and_accepts_once() {
    let mut base = World::new();
    base.state.module_states.insert("shared".into(), vec![1, 2]);
    base.state.module_states.insert("base-only".into(), vec![3]);
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = ModuleStateRows::new(&base);
    rows.contribute_state("shared", &[4; 2048], &mut ctx)
        .unwrap();

    let branch = rows.factory_branch();
    assert_eq!(
        branch.read("shared", &mut ctx).unwrap(),
        Some(&[4; 2048][..])
    );
    assert_eq!(branch.read("base-only", &mut ctx).unwrap(), Some(&[3][..]));
    let dropped = branch
        .contribute_state("shared", &[5; 64], &mut ctx)
        .unwrap();
    assert_eq!(
        dropped.read("shared", &mut ctx).unwrap(),
        Some(&[5; 64][..])
    );
    drop(dropped); // ordinary Factory business rejection before parent acceptance
    assert_eq!(rows.read("shared", &mut ctx).unwrap(), Some(&[4; 2048][..]));

    let candidate = rows
        .factory_branch()
        .contribute_state("shared", &[6, 7], &mut ctx)
        .unwrap()
        .finish();
    let before_accept = memory.used();
    rows.accept_factory(candidate, &mut ctx).unwrap();
    assert_eq!(rows.read("shared", &mut ctx).unwrap(), Some(&[6, 7][..]));
    assert!(
        memory.used() < before_accept,
        "accepting latest must drop the superseded parent Vec before its fee"
    );

    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn cancelled_factory_branch_is_discarded_and_low_memory_accept_does_not_mutate_parent() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    let mut io = quota();
    let cancelled = Rc::new(Cell::new(false));
    let cancel_check = Rc::clone(&cancelled);
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, move || {
        cancel_check.get()
    })
    .unwrap();
    let base = World::new();
    let mut rows = ModuleStateRows::new(&base);
    rows.contribute_state("parent", &[1, 2, 3], &mut ctx)
        .unwrap();
    cancelled.set(true);
    let cancelled_branch = rows
        .factory_branch()
        .contribute_state("parent", &[9], &mut ctx);
    assert!(cancelled_branch.is_err());
    drop(ctx);

    // A fresh context confirms cancellation dropped only the call-local result.
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    assert_eq!(rows.read("parent", &mut ctx).unwrap(), Some(&[1, 2, 3][..]));

    const LIMIT: usize = 1 << 20;
    let branch = rows
        .factory_branch()
        .contribute_state("new", &[4, 5], &mut ctx)
        .unwrap();
    let candidate = branch.finish();
    let filler_bytes = LIMIT - memory.used() - 1;
    let filler = memory
        .reserve(filler_bytes, MemoryClass::Ordinary)
        .expect("leave one byte for the deterministic low-memory acceptance case");
    assert!(rows.accept_factory(candidate, &mut ctx).is_err());
    assert!(ctx.is_poisoned());
    drop(filler);
    drop(ctx);

    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    assert_eq!(rows.read("new", &mut ctx).unwrap(), None);
    assert_eq!(rows.read("parent", &mut ctx).unwrap(), Some(&[1, 2, 3][..]));
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn prepare_installs_zero_n_minus_one_and_n_updates_for_next_canonical_read() {
    const N: usize = 8;
    for count in [0, N - 1, N] {
        let mut base = World::new();
        for i in 0..N {
            base.state
                .module_states
                .insert(format!("state-{i:02}"), vec![0; 3]);
        }
        let before = serde_cbor::to_vec(&base.state).unwrap();
        let memory = MemoryBudget::new(4 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = ModuleStateRows::new(&base);
        for i in 0..count {
            rows.contribute_state(&format!("state-{i:02}"), &[i as u8 + 1; 5], &mut ctx)
                .unwrap();
        }
        let mut allocations = ModuleStateAllocations::default();
        let ready = PreparedModuleStateRows::prepare(rows, &allocations, &mut ctx).unwrap();
        assert_eq!(serde_cbor::to_vec(&base.state).unwrap(), before);
        ready.install(&mut base, &mut allocations);

        let next_rows = ModuleStateRows::new(&base);
        for i in 0..N {
            let expected = if i < count {
                vec![i as u8 + 1; 5]
            } else {
                vec![0; 3]
            };
            assert_eq!(
                next_rows.read(&format!("state-{i:02}"), &mut ctx).unwrap(),
                Some(expected.as_slice())
            );
        }
        drop(next_rows);
        drop(base); // canonical values before their retained allocation ledger
        drop(allocations);
        drop(ctx);
        assert_eq!(memory.used(), 0, "fee leak for update count {count}");
    }
}
