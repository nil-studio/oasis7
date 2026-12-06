//! Actual command stage -> prepared fields -> owned publication carrier.
use super::super::tests::{bootstrap, limits, pages, parent, quota, source_page_charge, work};
use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::effect_event_stage::{EffectEventStage, StageError};
use std::cell::Cell;

#[test]
fn actual_stage_carrier_moves_owned_capacities_and_refunds_partial_failure() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.next_event_id = u64::MAX;
    let cold = bootstrap(world, &pages);
    let mut bootstrap_io = quota();
    let mut bootstrap_ctx =
        ControlPageContext::new(&memory, &mut bootstrap_io, work(), 1_000_000, || false).unwrap();
    let cold = cold
        .bootstrap_effects(&mut pages.clone(), &mut bootstrap_ctx)
        .map_err(|(_, e)| e)
        .unwrap();
    drop(bootstrap_ctx);
    let original = cold.state().world.snapshot();
    let owner_baseline = memory.used() - source_page_charge(&pages);
    for mode in 0..3 {
        let mut tx = ExecutionTransaction::begin(
            parent(cold.roots().clone()),
            [8; 32],
            &pages,
            &memory,
            limits(),
        )
        .unwrap();
        let mut io = quota();
        let armed = Cell::new(false);
        let threshold = Cell::new(usize::MAX);
        let observed = Cell::new(false);
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || {
            let cancel = armed.get() && memory.used() >= threshold.get();
            observed.set(observed.get() || cancel);
            cancel
        })
        .unwrap();
        let mut sink = pages.clone();
        let backend =
            IndexedCommandControl::new(&mut tx, &pages, &mut sink, &mut ctx, 8192, 1 << 20)
                .unwrap();
        let baseline = memory.used();
        let mut producer = TrustedCommandStage::new_indexed(&cold.state().world, &backend).unwrap();
        const CAPACITY: usize = 1 << 16;
        assert!(std::mem::size_of::<crate::WorldEvent>() * 8 < CAPACITY);
        for byte in [1, 2] {
            // The concrete event's first allocations are funded before they
            // happen. append_event separately funds its module-state copy.
            backend
                .with_io(|_, _, _, ctx| ctx.charge_work(4, (128 + 256 + CAPACITY) as u64))
                .unwrap();
            let mut fee = backend
                .with_io(|_, _, _, ctx| {
                    ctx.memory_budget().reserve(
                        std::mem::size_of::<oasis7_wasm_abi::ModuleStateUpdate>()
                            + 128
                            + 256
                            + CAPACITY,
                        MemoryClass::Ordinary,
                    )
                })
                .unwrap();
            producer.merge_indexed_authorization_fee(&mut fee).unwrap();
            let mut module_id = String::with_capacity(128);
            module_id.push('m');
            let mut trace_id = String::with_capacity(256);
            trace_id.push_str("trace");
            let mut state = Vec::with_capacity(CAPACITY);
            state.extend([byte; 8]);
            producer
                .append_event(crate::WorldEventBody::ModuleStateUpdated(
                    oasis7_wasm_abi::ModuleStateUpdate {
                        module_id,
                        trace_id,
                        state,
                    },
                ))
                .unwrap();
        }
        let mut parts = producer.into_indexed_parts().unwrap();
        if mode == 2 {
            parts.events[1].id = parts.events[0].id;
        }
        backend
            .finish(parts.next_intent_id, parts.next_intent_id_era)
            .unwrap();
        let (fields, carrier) = fields::ReadyCommandFields::prepare(
            &cold.state().world,
            &cold.state().command_fields,
            parts,
            &mut ctx,
        )
        .unwrap();
        drop(fields);
        let first = &carrier.events()[0];
        let crate::WorldEventBody::ModuleStateUpdated(update) = &first.body else {
            panic!("actual module event")
        };
        assert_eq!(update.state.capacity(), CAPACITY);
        let pointer = update.state.as_ptr();
        let ids: Vec<_> = carrier.events().iter().map(|e| e.id).collect();
        assert_eq!(ids[0], u64::MAX);
        if mode != 2 {
            assert_eq!(ids[1], 1);
        }
        if mode == 1 {
            // Destination carrier backing is smaller than CAPACITY. The first
            // independent row fee crosses this threshold; the next row's work
            // cancels, proving cleanup after a real first-row move.
            threshold.set(memory.used() + CAPACITY);
            armed.set(true);
        }
        let result = EffectEventStage::from_owned(&cold.state().world, carrier, &mut ctx);
        match mode {
            0 => {
                let stage = result.unwrap();
                assert_eq!(stage.events().map(|e| e.id).collect::<Vec<_>>(), ids);
                let crate::WorldEventBody::ModuleStateUpdated(update) =
                    &stage.events().next().unwrap().body
                else {
                    panic!("module event")
                };
                assert_eq!(update.state.as_ptr(), pointer);
                assert_eq!(update.state.capacity(), CAPACITY);
                assert!(memory.used() >= baseline + CAPACITY * 2);
                drop(stage);
            }
            1 => {
                assert!(matches!(
                    result,
                    Err(StageError::Control(
                        oasis7_world_state::control_page_cbor::ControlPageError::Value(
                            oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled
                        )
                    ))
                ));
                assert!(observed.get());
                assert!(ctx.is_poisoned());
            }
            _ => assert!(matches!(
                result,
                Err(StageError::Invalid("owned event prefix"))
            )),
        }
        assert_eq!(memory.used(), baseline);
        assert_eq!(cold.state().world.snapshot(), original);
        drop(ctx);
        drop(tx);
        assert_eq!(memory.used() - source_page_charge(&pages), owner_baseline);
    }
    drop(cold);
    drop(pages);
    assert_eq!(memory.used(), 0);
}
