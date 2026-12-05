use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::tests::{bootstrap, limits, pages, parent, quota, work};
use crate::{Action, ModuleRuntimeChargeEvent, World, WorldEventBody};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;

#[test]
fn prepared_command_fields_keep_depleted_stock_backing_until_value_drop() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "payer".into(),
        pos: crate::tests::pos(0, 0),
    });
    world.step().unwrap();
    for kind in [ResourceKind::Data, ResourceKind::Electricity] {
        world.set_agent_resource_balance("payer", kind, 1).unwrap();
    }
    let owner = bootstrap(world, &pages);
    let mut q = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut q, work(), 1_000_000, || false).unwrap();
    let mut owner = owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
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
    // These caller-owned event strings are admitted before construction and
    // remain funded until the actual event owner is dropped below.
    let input_fee = memory
        .reserve(
            "metered".len() + "depleted-stock".len() + "payer".len(),
            MemoryClass::Ordinary,
        )
        .unwrap();
    stage
        .append_event(WorldEventBody::ModuleRuntimeCharged(
            ModuleRuntimeChargeEvent {
                module_id: "metered".into(),
                trace_id: "depleted-stock".into(),
                payer_agent_id: "payer".into(),
                compute_fee_kind: ResourceKind::Data,
                compute_fee_amount: 1,
                electricity_fee_kind: ResourceKind::Electricity,
                electricity_fee_amount: 1,
                input_bytes: 0,
                output_bytes: 0,
                effect_count: 0,
                emit_count: 0,
            },
        ))
        .unwrap();
    let parts = stage.into_indexed_parts().unwrap();
    assert!(
        parts.agent_resource_updates["payer"]
            .resources
            .amounts
            .is_empty()
    );
    drop(backend);
    let mut ledger = CommandFieldAllocations::default();
    let (ready, events) =
        ReadyCommandFields::prepare(&owner.state().world, &ledger, parts, &mut ctx).unwrap();
    assert_eq!(
        owner.state().world.state.agents["payer"]
            .state
            .resources
            .amounts
            .len(),
        2
    );
    ready.install(&mut owner.state_mut().world, &mut ledger);
    assert!(
        owner.state().world.state.agents["payer"]
            .state
            .resources
            .amounts
            .is_empty()
    );
    drop(events);
    drop(input_fee);
    assert!(
        ledger.agent_values["payer"].as_ref().unwrap().bytes()
            >= requested_btree_bytes::<ResourceKind, i64>(1).unwrap(),
        "removing the last entry retains a pinned std BTree leaf"
    );
    drop(tx);
    drop(ctx);
    drop(owner);
    drop(ledger);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
