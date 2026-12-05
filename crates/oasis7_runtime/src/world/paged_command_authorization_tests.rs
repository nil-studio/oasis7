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
