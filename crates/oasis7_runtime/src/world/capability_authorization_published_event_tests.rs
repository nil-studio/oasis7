use super::*;
use crate::world::World;
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleStateUpdateParts, WorldEventBodyParts,
};

#[test]
fn published_event_clone_owns_its_actual_graph_after_stage_drop() {
    for case in 0..3 {
        let memory = MemoryBudget::new(128 << 20, 0).unwrap();
        let p = pages(&memory);
        let world = World::new();
        let owner = bootstrap(world.clone(), &p);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let owner = owner
            .bootstrap_effects(&mut p.clone(), &mut ctx)
            .map_err(|(_, error)| error)
            .unwrap();
        drop(ctx);
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let mut tx = ExecutionTransaction::begin(
            parent(owner.roots().clone()),
            [8; 32],
            &p,
            &memory,
            limits(),
        )
        .unwrap();
        let mut sink = p.clone();
        let control =
            IndexedCommandControl::new(&mut tx, &p, &mut sink, &mut ctx, 8192, 8 << 20).unwrap();
        let mut stage = TrustedCommandStage::new_indexed(&world, &control).unwrap();
        assert_eq!(stage.indexed_published_event_count(&control).unwrap(), 0);
        let meta = stage.current_event_metadata(None);
        let event = control
            .with_io(|_, _, _, ctx| {
                ctx.construct_tick_event_parts(
                    meta,
                    WorldEventBodyParts::ModuleStateUpdated(ModuleStateUpdateParts {
                        module_id: "module",
                        trace_id: "trace",
                        state: &[1, 2, 3],
                    }),
                    8 << 20,
                )
            })
            .unwrap();
        stage.append_indexed_module_event(&control, event).unwrap();
        assert_eq!(stage.indexed_published_event_count(&control).unwrap(), 1);
        let expected = stage.indexed_events_for_test()[0].clone();
        if case == 2 {
            stage.begin_indexed_module_route(&control).unwrap();
        }
        let before = memory.used();
        let result = stage.clone_indexed_published_event(&control, usize::from(case == 1), 8 << 20);
        if case != 0 {
            assert!(result.is_err());
            control.with_io(|tx, _, _, ctx| {
                assert!(ctx.is_poisoned());
                assert!(tx.contribute(|_| Ok::<_, PagedActionError>(())).is_err());
            });
            assert_eq!(stage.indexed_events_for_test(), &[expected]);
            continue;
        }
        let copied = result.unwrap();
        let owned_bytes = memory.used() - before;
        assert!(owned_bytes > 0);
        assert_eq!(copied.value(), &expected);
        assert!(copied.uses_budget(&memory));
        drop(stage);
        drop(control);
        drop(ctx);
        assert_eq!(copied.value(), &expected);
        assert!(copied.uses_budget(&memory));
        let retained = memory.used();
        assert!(retained >= owned_bytes);
        drop(copied);
        assert_eq!(memory.used(), retained - owned_bytes);
    }
}
