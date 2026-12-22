//! Component tests of the real command backend; these do not qualify a Host.
use super::tests::{Pages, bootstrap, limits, pages, parent, quota, source_page_charge, work};
use super::*;
use crate::world::capability_authorization_command_stage::{
    CommandEffectBackend, IndexedCommandControl, TrustedCommandStage,
};
use crate::{EffectIntent, EffectOrigin};
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let value = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    value
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}
fn effect(id: &str, era: Option<u64>) -> EffectIntent {
    EffectIntent {
        intent_id: id.into(),
        birth_era: era,
        kind: "command-effect".into(),
        params: serde_json::json!({"original": [1, "原件", 1.5]}),
        cap_ref: "original-cap".into(),
        origin: EffectOrigin::System,
    }
}

#[test]
fn indexed_command_reads_its_actual_append_without_mutating_the_world() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    let first = effect("existing", Some(3));
    world.pending_effects.push_back(first.clone());
    let cold = owner(world, &pages);
    let original = cold.state().world.snapshot();
    let address = std::ptr::from_ref(&*cold.state().world);
    let baseline = memory.used() - source_page_charge(&pages);
    {
        let mut tx = ExecutionTransaction::begin(
            parent(cold.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        assert!(backend.contains_identity(&first.identity_key()).unwrap());
        let next = effect("new-in-this-transaction", Some(4));
        assert!(!backend.contains_identity(&next.identity_key()).unwrap());
        backend.push_effect(&next).unwrap();
        assert!(backend.contains_identity(&next.identity_key()).unwrap());
        assert!(
            !backend
                .contains_identity("effect:v2:3:new-in-this-transaction")
                .unwrap()
        );
        assert!(backend.take_failure().is_none());
        backend.finish(17, 4).unwrap();
        assert!(!ctx.is_poisoned());
        assert_eq!(cold.state().world.snapshot(), original);
        assert_eq!(std::ptr::from_ref(&*cold.state().world), address);
    }
    assert_eq!(memory.used() - source_page_charge(&pages), baseline);
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn swallowed_backend_resource_or_cancel_error_still_prevents_sealing() {
    let limit = 256 << 20;
    let memory = MemoryBudget::new(limit, 0).unwrap();
    let pages = pages(&memory);
    let cold = owner(World::new(), &pages);
    let original = cold.state().world.snapshot();
    let baseline = memory.used() - source_page_charge(&pages);
    for mode in 0..3 {
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &pages, &memory, limits()).unwrap();
        let cancelled = Cell::new(false);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get())
                .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let hold = if mode == 1 {
            Some(
                memory
                    .reserve(limit - memory.used() - 1, MemoryClass::Ordinary)
                    .unwrap(),
            )
        } else {
            None
        };
        match mode {
            0 => assert_command_control_err(
                &backend.charge_work_at_depth(u64::MAX, 0, 1),
                "backend.charge_work_at_depth(u64::MAX, 0, 1)",
            ),
            1 => assert_command_control_err(&backend.reserve_owned(2), "backend.reserve_owned(2)"),
            _ => {
                cancelled.set(true);
                assert_command_control_err(
                    &backend.contains_identity("absent"),
                    "backend.contains_identity(\"absent\")",
                );
            }
        }
        assert!(backend.take_failure().is_some());
        // Taking the original cause may not reset either failure latch.
        assert_command_control_err(&backend.finish(1, 0), "backend.finish(1, 0)");
        drop(hold);
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_command_control_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        assert_eq!(cold.state().world.snapshot(), original);
        drop(guard);
        drop(ctx);
        assert_eq!(memory.used() - source_page_charge(&pages), baseline);
    }
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn indexed_command_seed_preserves_cache_order_and_pays_until_its_values_drop() {
    use oasis7_wasm_abi::{ModuleArtifact, ModuleCache};
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.module_cache = ModuleCache::new(2);
    for key in ["a", "b"] {
        world.module_cache.insert(ModuleArtifact {
            wasm_hash: key.into(),
            bytes: Arc::from(vec![7; 4096]),
        });
    }
    drop(world.module_cache.get("a"));
    let cold = owner(world, &pages);
    let original = cold.state().world.snapshot();
    let baseline = memory.used() - source_page_charge(&pages);
    {
        let mut tx = ExecutionTransaction::begin(
            parent(cold.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let before = memory.used();
        let stage = TrustedCommandStage::new_indexed(&cold.state().world, &backend).unwrap();
        assert!(memory.used() > before);
        let parts = stage.into_indexed_parts().unwrap();
        assert_eq!(parts.module_cache, cold.state().world.module_cache);
        assert!(parts.reserved_owned_bytes() >= 8192);
        drop(parts);
        assert_eq!(memory.used(), before);
        backend.finish(1, 0).unwrap();
        assert_eq!(cold.state().world.snapshot(), original);
    }
    assert_eq!(memory.used() - source_page_charge(&pages), baseline);
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn indexed_command_cannot_escape_failure_latches_through_hot_only_paths() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let cold = owner(World::new(), &pages);
    let original = cold.state().world.snapshot();
    for getter in [false, true] {
        let base = parent(cold.roots().clone());
        let fence = base.fence().unwrap();
        let tick = base.roots.simulation_tick;
        let mut tx = ExecutionTransaction::begin(base, [8; 32], &pages, &memory, limits()).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let stage = TrustedCommandStage::new_indexed(&cold.state().world, &backend).unwrap();
        if getter {
            assert_command_control_err(
                &catch_unwind(AssertUnwindSafe(|| {
                    let _ = stage.pending_effects();
                })),
                "catch_unwind(AssertUnwindSafe(|| { let _ = stage.pending_effects(); }))",
            );
            drop(stage);
        } else {
            assert_command_control_err(
                &stage.prepare("0".repeat(64)),
                "stage.prepare(\"0\".repeat(64))",
            );
        }
        assert!(
            backend.take_failure().is_some(),
            "wrong mode must retain a real cause"
        );
        assert_command_control_err(&backend.finish(1, 0), "backend.finish(1, 0)");
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert_command_control_err(
            &tx.seal_with_binding(&guard, &fence, tick),
            "tx.seal_with_binding(&guard, &fence, tick)",
        );
        assert_eq!(cold.state().world.snapshot(), original);
    }
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[path = "captured_command_control_tests.rs"]
mod captured;
#[path = "recorded_command_control_tests.rs"]
mod recorded;

#[allow(dead_code)]
fn assert_command_control_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: &str,
) {
    let Err(err) = result else {
        panic!("expected command control rejection ({context}), got Ok");
    };
    assert!(
        !format!("{err:?}").is_empty(),
        "{context}: empty error debug"
    );
}
