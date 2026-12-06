use super::*;
use crate::world::paged_actions::tests::{quota, work};
use oasis7_proto::memory_budget::MemoryBudget;

fn update<C: FnMut() -> bool>(
    key: &str,
    bytes: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Update<Vec<u8>> {
    let fee = ctx
        .memory_budget()
        .reserve(bytes, MemoryClass::Ordinary)
        .unwrap();
    Update::new(key, Admitted::new(vec![42; bytes], fee), ctx).unwrap()
}

#[test]
fn prepared_many_replaces_inserts_and_preserves_old_value_fees_until_install() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let baseline = memory.used();
    let mut base = BTreeMap::new();
    let mut ledger = MapAllocations::default();
    let first = update("b", 1 << 20, &mut ctx);
    PreparedMap::prepare(&base, first, Vec::new, &ledger, &mut ctx)
        .unwrap()
        .install(&mut base, &mut ledger);
    let old_bytes = memory.used();
    let mut updates = Updates::new(3, &mut ctx).unwrap();
    for (key, bytes) in [("a", 7), ("b", 11), ("c", 13)] {
        updates.push(update(key, bytes, &mut ctx)).unwrap();
    }
    let ready = PreparedMap::prepare_many(&base, updates, Vec::new, &ledger, &mut ctx).unwrap();
    assert_eq!(base["b"].len(), 1 << 20);
    assert!(
        memory.used() > old_bytes,
        "old graph remains funded before install"
    );
    let before_install = memory.used();
    ready.install(&mut base, &mut ledger);
    assert!(memory.used() < before_install - (1 << 20));
    assert_eq!(
        base.iter()
            .map(|(k, v)| (k.as_str(), v.len()))
            .collect::<Vec<_>>(),
        [("a", 7), ("b", 11), ("c", 13)]
    );
    assert_eq!(ledger.values.iter().filter(|(_, f)| f.is_some()).count(), 3);
    drop(base);
    drop(ledger);
    assert_eq!(memory.used(), baseline);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn prepared_many_abort_keeps_existing_graph_and_ledger_exactly() {
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut base = BTreeMap::new();
    let mut ledger = MapAllocations::default();
    let first = update("a", 4096, &mut ctx);
    PreparedMap::prepare(&base, first, Vec::new, &ledger, &mut ctx)
        .unwrap()
        .install(&mut base, &mut ledger);
    let before = memory.used();
    let mut updates = Updates::new(2, &mut ctx).unwrap();
    updates.push(update("a", 8192, &mut ctx)).unwrap();
    updates.push(update("b", 16384, &mut ctx)).unwrap();
    drop(PreparedMap::prepare_many(&base, updates, Vec::new, &ledger, &mut ctx).unwrap());
    assert_eq!(memory.used(), before);
    assert_eq!(base.len(), 1);
    assert_eq!(base["a"].len(), 4096);
    drop(base);
    drop(ledger);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn prepared_many_rejects_duplicate_or_unsorted_keys_without_installing() {
    for keys in [["a", "a"], ["b", "a"]] {
        let memory = MemoryBudget::new(1 << 20, 0).unwrap();
        let mut q = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
        let baseline = memory.used();
        let mut updates = Updates::new(2, &mut ctx).unwrap();
        for key in keys {
            updates.push(update(key, 7, &mut ctx)).unwrap();
        }
        let error = PreparedMap::prepare_many(
            &BTreeMap::new(),
            updates,
            Vec::new,
            &MapAllocations::default(),
            &mut ctx,
        )
        .err()
        .unwrap();
        assert!(matches!(
            error,
            PagedActionError::Invalid("command update key order")
        ));
        assert_eq!(memory.used(), baseline);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn prepared_many_module_states_consumes_real_indexed_stage_parts() {
    use crate::world::capability_authorization_command_stage::{
        IndexedCommandControl, TrustedCommandStage,
    };
    use crate::world::paged_actions::commands::fields::{
        CommandFieldAllocations, ReadyCommandFields,
    };
    use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent};
    use crate::{World, WorldEventBody};
    use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.state.module_states.insert("a".into(), vec![9; 4096]);
    let owner = bootstrap(world, &pages);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, e)| e)
        .unwrap();
    let mut tx = ExecutionTransaction::begin(
        parent(owner.roots().clone()),
        [8; 32],
        &pages,
        &memory,
        limits(),
    )
    .unwrap();
    let mut sink = pages.clone();
    let backend =
        IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20).unwrap();
    let mut stage = TrustedCommandStage::new_indexed(&owner.state().world, &backend).unwrap();
    for (id, len) in [("a", 7), ("b", 11)] {
        stage
            .append_event(WorldEventBody::ModuleStateUpdated(
                oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: id.into(),
                    trace_id: "actual-stage".into(),
                    state: vec![42; len],
                },
            ))
            .unwrap();
    }
    let parts = stage.into_indexed_parts().unwrap();
    assert_eq!(parts.module_states.len(), 2);
    drop(backend);
    let mut ledger = CommandFieldAllocations::default();
    let (ready, events) =
        ReadyCommandFields::prepare(&owner.state().world, &ledger, parts, &mut ctx).unwrap();
    assert_eq!(owner.state().world.state.module_states["a"].len(), 4096);
    assert!(!owner.state().world.state.module_states.contains_key("b"));
    ready.install(&mut owner.state_mut().world, &mut ledger);
    assert_eq!(owner.state().world.state.module_states["a"], vec![42; 7]);
    assert_eq!(owner.state().world.state.module_states["b"], vec![42; 11]);
    drop(events);
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(ledger);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
