use super::*;
use crate::controlled_authority::formal::bounded_context::FormalBoundedWorkV1;
struct Empty;
impl MerkleNodeReader for Empty {
    type Node = Vec<u8>;
    fn read_node(&self, _: &str, _: usize) -> Result<Option<Vec<u8>>, String> {
        Ok(None)
    }
}
fn parent() -> ExecutionParent {
    ExecutionParent {
        roots: RootSetV1::empty("branch-fixture".into(), [8; 32]).unwrap(),
        commit: [7; 32],
        authority: AuthorityBinding {
            token: [9; 32],
            epoch: 3,
        },
    }
}
fn limits() -> TransactionLimits {
    TransactionLimits {
        max_reads: 32,
        max_writes: 16,
        max_facts: 16,
        max_pending_node_bytes: 1 << 20,
    }
}
#[test]
fn bootstrap_read_only_checks_actual_mutations_and_branch_identity() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    tx.read(StateNamespaceV1::Business, b"registered").unwrap();
    tx.validate_bootstrap_read_only_v1(&live).unwrap();
    let branch = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    assert!(matches!(
        tx.validate_bootstrap_read_only_v1(&live),
        Err(ExecutionError::Invalid(
            "bootstrap transaction is not pristine read-only"
        ))
    ));
    branch.discard(&mut tx, &mut common, &live).unwrap();
    assert!(matches!(
        tx.validate_bootstrap_read_only_v1(&live),
        Err(ExecutionError::Invalid(
            "bootstrap transaction is not pristine read-only"
        ))
    ));
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    tx.write(StateNamespaceV1::Business, b"same-value", None)
        .unwrap();
    assert!(matches!(
        tx.validate_bootstrap_read_only_v1(&live),
        Err(ExecutionError::Invalid(
            "bootstrap transaction is not pristine read-only"
        ))
    ));
    assert_eq!(tx.dirty, 0);
}
#[test]
fn readonly_source_guard_keeps_reads_without_relaxing_mutation_admission() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    let source = tx.guard();
    tx.read(StateNamespaceV1::Business, b"new-read").unwrap();
    assert!(matches!(
        tx.validate_guard(&source, &live),
        Err(ExecutionError::StaleGuard)
    ));
    tx.validate_read_source_guard(&source, &live).unwrap();
    // Even a same-value write is a mutation boundary for retained DATA.
    tx.write(StateNamespaceV1::Business, b"new-read", None)
        .unwrap();
    assert!(matches!(
        tx.validate_read_source_guard(&source, &live),
        Err(ExecutionError::StaleGuard)
    ));
}
#[test]
fn readonly_source_guard_rejects_facts_foreign_parent_and_abort() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let mut constrained = limits();
    constrained.max_reads = 0;
    let mut tx =
        ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, constrained).unwrap();
    let live = tx.parent_fence();
    let source = tx.guard();
    let other = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    assert!(matches!(
        other.validate_read_source_guard(&source, &live),
        Err(ExecutionError::StaleGuard)
    ));
    let mut changed = live;
    changed.authority.epoch += 1;
    assert!(matches!(
        tx.validate_read_source_guard(&source, &changed),
        Err(ExecutionError::ParentConflict)
    ));
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [5; 32],
    })
    .unwrap();
    assert!(matches!(
        tx.validate_read_source_guard(&source, &live),
        Err(ExecutionError::StaleGuard)
    ));
    let source = tx.guard();
    assert!(matches!(
        tx.read(StateNamespaceV1::Business, b""),
        Err(ExecutionError::ResourceLimited("read-set entries"))
    ));
    assert!(matches!(
        tx.validate_read_source_guard(&source, &live),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn readonly_source_guard_rejects_both_branch_resolutions() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    for commit in [false, true] {
        let pages = Empty;
        let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
        let mut stop = || false;
        let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let mut tx =
            ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
        let live = tx.parent_fence();
        let original = tx.guard();
        let branch = tx
            .begin_staged_branch_v1(&mut common, &original, &live)
            .unwrap();
        assert!(matches!(
            tx.validate_read_source_guard(&original, &live),
            Err(ExecutionError::StaleGuard)
        ));
        tx.read(StateNamespaceV1::Business, b"child-read").unwrap();
        let child = tx.guard();
        let evidence = if commit {
            branch.commit(&mut tx, &mut common, &live).unwrap()
        } else {
            branch.discard(&mut tx, &mut common, &live).unwrap()
        };
        let rebound = evidence
            .rebind_source_guard(&child, &tx, &common, &live)
            .unwrap();
        tx.validate_guard(&rebound, &live).unwrap();
        assert!(matches!(
            tx.validate_read_source_guard(&rebound, &live),
            Err(ExecutionError::StaleGuard)
        ));
        assert!(matches!(
            tx.validate_read_source_guard(&original, &live),
            Err(ExecutionError::StaleGuard)
        ));
        tx.validate_guard(&tx.guard(), &live).unwrap();
    }
}
#[test]
fn discard_keeps_real_read_dependencies_and_parent_writes_without_refunding_work() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    tx.write(StateNamespaceV1::Business, b"parent", Some([1; 32]))
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Input,
        id: [2; 32],
    })
    .unwrap();
    let original = tx.guard();
    let before = work.remaining_steps();
    let branch = tx
        .begin_staged_branch_v1(&mut common, &original, &live)
        .unwrap();
    tx.validate_transaction_identity(&original).unwrap();
    assert!(matches!(
        tx.validate_exact_transaction_identity(&original),
        Err(ExecutionError::StaleGuard)
    ));
    tx.write(StateNamespaceV1::Business, b"parent", Some([3; 32]))
        .unwrap();
    tx.write(StateNamespaceV1::Business, b"only-child", Some([4; 32]))
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [5; 32],
    })
    .unwrap();
    let child = tx.guard();
    let during = work.remaining_steps();
    let evidence = branch.discard(&mut tx, &mut common, &live).unwrap();
    assert_eq!(
        tx.read(StateNamespaceV1::Business, b"parent").unwrap(),
        Some([1; 32])
    );
    assert_eq!(
        tx.read(StateNamespaceV1::Business, b"only-child").unwrap(),
        None
    );
    assert_eq!(tx.reads, 2);
    assert_eq!(tx.dirty, 1);
    assert_eq!(tx.ordered_fact_count(), 1);
    assert!(work.remaining_steps() < during && during < before);
    tx.validate_transaction_identity(&original).unwrap();
    assert!(matches!(
        tx.validate_transaction_identity(&child),
        Err(ExecutionError::StaleGuard)
    ));
    assert_eq!(evidence.disposition(), StagedBranchDispositionV1::Discarded);
    let rebound = evidence
        .rebind_source_guard(&child, &tx, &common, &live)
        .unwrap();
    tx.validate_guard(&rebound, &live).unwrap();
    assert!(matches!(
        evidence.rebind_source_guard(&original, &tx, &common, &live),
        Err(StagedExecutionBranchErrorV1::Execution(
            ExecutionError::StaleGuard
        ))
    ));
}
#[test]
fn commit_moves_actual_facts_and_rejoins_only_the_exact_finished_child() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    let original = tx.guard();
    let branch = tx
        .begin_staged_branch_v1(&mut common, &original, &live)
        .unwrap();
    tx.write(StateNamespaceV1::Effects, b"child-effect", Some([3; 32]))
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [4; 32],
    })
    .unwrap();
    let child = tx.guard();
    let evidence = branch.commit(&mut tx, &mut common, &live).unwrap();
    assert_eq!(evidence.disposition(), StagedBranchDispositionV1::Committed);
    assert_eq!(
        tx.read(StateNamespaceV1::Effects, b"child-effect").unwrap(),
        Some([3; 32])
    );
    assert_eq!(tx.ordered_fact(0).unwrap().id, [4; 32]);
    assert!(matches!(
        tx.validate_transaction_identity(&child),
        Err(ExecutionError::StaleGuard)
    ));
    let rebound = evidence
        .rebind_source_guard(&child, &tx, &common, &live)
        .unwrap();
    tx.validate_guard(&rebound, &live).unwrap();
    tx.read(StateNamespaceV1::Business, b"new-read").unwrap();
    assert!(matches!(
        evidence.rebind_source_guard(&child, &tx, &common, &live),
        Err(StagedExecutionBranchErrorV1::Execution(
            ExecutionError::StaleGuard
        ))
    ));
}
#[test]
fn abandoned_stage_and_swallowed_child_error_cannot_escape_poison() {
    let memory = MemoryBudget::new(32 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(100_000, 16 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    let branch = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    drop(branch);
    assert!(matches!(
        tx.validate_guard(&tx.guard(), &live),
        Err(ExecutionError::Aborted)
    ));
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let branch = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    let _: Result<(), ExecutionError> = tx.contribute(|_| Err(ExecutionError::Invalid("sentinel")));
    assert!(matches!(
        branch.discard(&mut tx, &mut common, &live),
        Err(StagedExecutionBranchErrorV1::Execution(
            ExecutionError::Aborted
        ))
    ));
    assert!(matches!(
        tx.validate_guard(&tx.guard(), &live),
        Err(ExecutionError::Aborted)
    ));
}
#[test]
fn nested_commit_then_outer_discard_retains_reads_and_requires_each_rejoin() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(1_000_000, 64 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    tx.write(StateNamespaceV1::Business, b"root", Some([1; 32]))
        .unwrap();
    let root = tx.guard();
    let outer = tx
        .begin_staged_branch_v1(&mut common, &root, &live)
        .unwrap();
    tx.write(StateNamespaceV1::Business, b"outer", Some([2; 32]))
        .unwrap();
    let outer_guard = tx.guard();
    let inner = tx
        .begin_staged_branch_v1(&mut common, &outer_guard, &live)
        .unwrap();
    tx.validate_transaction_identity(&root).unwrap();
    tx.validate_transaction_identity(&outer_guard).unwrap();
    assert!(matches!(
        tx.validate_exact_transaction_identity(&root),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_guard(&outer_guard, &live),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_read_source_guard(&root, &live),
        Err(ExecutionError::StaleGuard)
    ));
    tx.read(StateNamespaceV1::Business, b"inner-read").unwrap();
    tx.write(StateNamespaceV1::Business, b"inner", Some([3; 32]))
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [4; 32],
    })
    .unwrap();
    let child = tx.guard();
    let before = work.remaining_steps();
    let inner_receipt = inner.commit(&mut tx, &mut common, &live).unwrap();
    let rebound = inner_receipt
        .rebind_source_guard(&child, &tx, &common, &live)
        .unwrap();
    tx.validate_exact_transaction_identity(&rebound).unwrap();
    assert!(matches!(
        tx.validate_transaction_identity(&child),
        Err(ExecutionError::StaleGuard)
    ));
    let outer_receipt = outer.discard(&mut tx, &mut common, &live).unwrap();
    assert!(matches!(
        inner_receipt.validate_parent(&tx, &common, &live),
        Err(StagedExecutionBranchErrorV1::Execution(
            ExecutionError::StaleGuard
        ))
    ));
    let final_guard = outer_receipt
        .rebind_source_guard(&rebound, &tx, &common, &live)
        .unwrap();
    tx.validate_guard(&final_guard, &live).unwrap();
    assert!(matches!(
        outer_receipt.rebind_source_guard(&child, &tx, &common, &live),
        Err(StagedExecutionBranchErrorV1::Execution(
            ExecutionError::StaleGuard
        ))
    ));
    assert_eq!(
        tx.read(StateNamespaceV1::Business, b"root").unwrap(),
        Some([1; 32])
    );
    assert_eq!(tx.read(StateNamespaceV1::Business, b"outer").unwrap(), None);
    assert_eq!(tx.read(StateNamespaceV1::Business, b"inner").unwrap(), None);
    assert_eq!(tx.ordered_fact_count(), 0);
    assert_eq!(tx.reads, 4);
    assert_eq!(tx.dirty, 1);
    assert!(work.remaining_steps() < before);
}
#[test]
fn abandoning_or_resolving_outer_with_live_inner_poison_all_descendants() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    for abandon in [true, false] {
        let pages = Empty;
        let work = FormalBoundedWorkV1::new(1_000_000, 64 << 20).unwrap();
        let mut stop = || false;
        let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let mut tx =
            ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
        let live = tx.parent_fence();
        let outer = tx
            .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
            .unwrap();
        let inner = tx
            .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
            .unwrap();
        if abandon {
            drop(outer)
        } else {
            assert!(matches!(
                outer.discard(&mut tx, &mut common, &live),
                Err(StagedExecutionBranchErrorV1::Execution(
                    ExecutionError::StaleGuard
                ))
            ))
        }
        assert!(matches!(
            tx.validate_guard(&tx.guard(), &live),
            Err(ExecutionError::Aborted)
        ));
        assert!(matches!(
            inner.commit(&mut tx, &mut common, &live),
            Err(StagedExecutionBranchErrorV1::Execution(
                ExecutionError::Aborted
            ))
        ));
        assert!(matches!(
            tx.read(StateNamespaceV1::Business, b"cannot-escape"),
            Err(ExecutionError::Aborted)
        ));
    }
}
#[test]
fn inner_discard_then_outer_commit_keeps_only_outer_facts() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(1_000_000, 64 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    let outer = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [2; 32],
    })
    .unwrap();
    let inner = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    tx.write(StateNamespaceV1::Business, b"only-inner", Some([3; 32]))
        .unwrap();
    tx.append_fact(ExecutionFactRefV1 {
        kind: ExecutionFactKindV1::Event,
        id: [4; 32],
    })
    .unwrap();
    inner.discard(&mut tx, &mut common, &live).unwrap();
    outer.commit(&mut tx, &mut common, &live).unwrap();
    assert_eq!(tx.ordered_fact_count(), 1);
    assert_eq!(tx.ordered_fact(0).unwrap().id, [2; 32]);
    assert_eq!(
        tx.read(StateNamespaceV1::Business, b"only-inner").unwrap(),
        None
    );
    assert_eq!(tx.reads, 1);
}

#[test]
fn nested_unwind_and_swallowed_inner_abort_never_restore_live_outer() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    for unwind in [true, false] {
        let pages = Empty;
        let work = FormalBoundedWorkV1::new(1_000_000, 64 << 20).unwrap();
        let mut stop = || false;
        let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
        let mut tx =
            ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
        let live = tx.parent_fence();
        let outer = tx
            .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
            .unwrap();
        if unwind {
            let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _inner = tx
                    .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
                    .unwrap();
                panic!("nested staged fixture unwind");
            }))
            .expect_err("nested staged branch unwind must propagate");
            assert_eq!(
                caught.downcast_ref::<&str>(),
                Some(&"nested staged fixture unwind")
            );
        } else {
            let inner = tx
                .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
                .unwrap();
            let _: Result<(), ExecutionError> =
                tx.contribute(|_| Err(ExecutionError::Invalid("nested sentinel")));
            assert!(matches!(
                inner.discard(&mut tx, &mut common, &live),
                Err(StagedExecutionBranchErrorV1::Execution(
                    ExecutionError::Aborted
                ))
            ));
        }
        assert!(matches!(
            tx.validate_guard(&tx.guard(), &live),
            Err(ExecutionError::Aborted)
        ));
        assert!(matches!(
            outer.commit(&mut tx, &mut common, &live),
            Err(StagedExecutionBranchErrorV1::Execution(
                ExecutionError::Aborted
            ))
        ));
    }
}
#[test]
fn constant_time_lineage_rejects_closed_siblings_descendants_and_foreign_domain() {
    let memory = MemoryBudget::new(64 << 20, 1 << 20).unwrap();
    let pages = Empty;
    let work = FormalBoundedWorkV1::new(1_000_000, 64 << 20).unwrap();
    let mut stop = || false;
    let mut common = FormalBoundedContextV1::new(&memory, &work, &mut stop);
    let mut tx = ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let live = tx.parent_fence();
    let foreign =
        ExecutionTransaction::begin(parent(), [1; 32], &pages, &memory, limits()).unwrap();
    let foreign_guard = foreign.guard();
    let root = tx.guard();
    let outer = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    let outer_guard = tx.guard();
    let first = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    let closed = tx.guard();
    tx.validate_transaction_identity(&root).unwrap();
    tx.validate_transaction_identity(&outer_guard).unwrap();
    assert!(matches!(
        tx.validate_transaction_identity(&foreign_guard),
        Err(ExecutionError::StaleGuard)
    ));
    first.discard(&mut tx, &mut common, &live).unwrap();
    assert_ne!(closed.owner.closed_end.load(Ordering::Acquire), 0);
    // A resolved descendant cannot be read in its restored parent.
    assert!(matches!(
        tx.validate_transaction_identity(&closed),
        Err(ExecutionError::StaleGuard)
    ));
    let sibling = tx
        .begin_staged_branch_v1(&mut common, &tx.guard(), &live)
        .unwrap();
    assert!(closed.owner.start < tx.owner.start);
    assert!(Arc::ptr_eq(&closed.owner.domain, &tx.owner.domain));
    // Merely sharing a domain and being older cannot admit a closed sibling.
    assert!(matches!(
        tx.validate_transaction_identity(&closed),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_exact_transaction_identity(&outer_guard),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_guard(&outer_guard, &live),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_read_source_guard(&outer_guard, &live),
        Err(ExecutionError::StaleGuard)
    ));
    tx.validate_transaction_identity(&root).unwrap();
    tx.validate_transaction_identity(&outer_guard).unwrap();
    sibling.commit(&mut tx, &mut common, &live).unwrap();
    outer.commit(&mut tx, &mut common, &live).unwrap();
    assert!(matches!(
        tx.validate_transaction_identity(&outer_guard),
        Err(ExecutionError::StaleGuard)
    ));
    assert!(matches!(
        tx.validate_transaction_identity(&closed),
        Err(ExecutionError::StaleGuard)
    ));
    tx.validate_transaction_identity(&root).unwrap();
}
