use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn prepared_map_4096_common_prefix_keys_admit_log_tree_work_and_install_without_allocation() {
    for replace in [false, true] {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let mut q = quota();
        let mut w = work();
        w.visits_remaining = 3_000_000; // 4097 squared would fail before construction.
        let mut ctx = ControlPageContext::new(&memory, &mut q, w, 1_000_000, || false).unwrap();
        let baseline = memory.used();
        // Existing Hot values are external fixture inputs, not newly allocated
        // under this context. The prepared replacement tree/keys are all paid.
        let prefix = "x".repeat(1024);
        let mut base: BTreeMap<_, _> = (0..4096)
            .map(|i| (format!("{prefix}-{i:04}"), format!("old-{i}")))
            .collect();
        let key = if replace {
            format!("{prefix}-0007")
        } else {
            format!("{prefix}-new")
        };
        let value_fee = memory.reserve(32, MemoryClass::Ordinary).unwrap();
        let admitted = Admitted {
            value: "new-paid-value".to_owned(),
            fee: value_fee,
        };
        let update = Update::new(&key, admitted, &mut ctx).unwrap();
        let mut ledger = MapAllocations::default();
        let proposal = PreparedMap::prepare(&base, update, String::new, &ledger, &mut ctx).unwrap();
        let prepared_bytes = memory.used();
        proposal.install(&mut base, &mut ledger);
        assert!(memory.used() <= prepared_bytes);
        assert_eq!(base.len(), 4096 + usize::from(!replace));
        assert_eq!(base[&key], "new-paid-value");
        assert_eq!(base[&format!("{prefix}-0008")], "old-8");
        assert!(memory.used() > baseline);
        drop(base);
        drop(ledger);
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn prepared_map_retains_paid_value_after_same_length_external_key_change() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    // Other-writer inputs are external fixture values; the assertion concerns
    // the separately admitted A graph, which must remain funded while live.
    let mut base = BTreeMap::from([
        ("a".to_owned(), "old-a".to_owned()),
        ("b".to_owned(), "old-b".to_owned()),
    ]);
    let replacement = ("0".to_owned(), "outside".to_owned());
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    ctx.qualify_owned_control_allocations().unwrap();
    let mut ledger = MapAllocations::default();
    let fee_a = memory.reserve(4096, MemoryClass::Ordinary).unwrap();
    let a = Admitted::new("A".repeat(4096), fee_a);
    let update = Update::new("a", a, &mut ctx).unwrap();
    PreparedMap::prepare(&base, update, String::new, &ledger, &mut ctx)
        .unwrap()
        .install(&mut base, &mut ledger);
    drop(base.remove("b").unwrap());
    assert!(base.insert(replacement.0, replacement.1).is_none());
    assert_eq!(base.len(), 2);
    assert_eq!(base["a"].len(), 4096);
    let before = memory.used();
    let fee_b = memory.reserve(7, MemoryClass::Ordinary).unwrap();
    let update = Update::new("0", Admitted::new("B".repeat(7), fee_b), &mut ctx).unwrap();
    PreparedMap::prepare(&base, update, String::new, &ledger, &mut ctx)
        .unwrap()
        .install(&mut base, &mut ledger);
    assert_eq!(base["a"], "A".repeat(4096));
    assert_eq!(base["0"], "B".repeat(7));
    assert_eq!(
        memory.used(),
        before + 7,
        "updating 0 must not retire still-live A's fee"
    );
    drop(base);
    drop(ledger);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}
