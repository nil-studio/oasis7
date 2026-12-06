//! Factory module-state candidates share the indexed command Stage's one latest map.
use super::*;
use crate::WorldEventBody;
use crate::world::World;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, TrustedCommandStage,
};
use crate::world::paged_actions::{
    PagedActionWorld,
    tests::{Pages, bootstrap, limits, pages, parent, quota, work},
};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, requested_btree_bytes};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

fn owner(world: World, pages: &Pages) -> PagedActionWorld<Pages> {
    let owner = bootstrap(world, pages);
    let mut io = quota();
    let mut ctx =
        ControlPageContext::new(&pages.memory, &mut io, work(), 1_000_000, || false).unwrap();
    owner
        .bootstrap_effects(&mut pages.clone(), &mut ctx)
        .map_err(|(_, error)| error)
        .unwrap()
}

fn update(module_id: &str, trace_id: &str, state: Vec<u8>) -> WorldEventBody {
    WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
        module_id: module_id.into(),
        trace_id: trace_id.into(),
        state,
    })
}

#[test]
fn indexed_command_state_factory_candidate_and_next_read_share_one_stage_latest() {
    let memory = MemoryBudget::new(256 << 20, 0).unwrap();
    let pages = pages(&memory);
    let mut world = World::new();
    world.state.module_states.insert("shared".into(), vec![1]);
    let owner = owner(world, &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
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

    let input_fee = memory
        .reserve(
            size_of::<oasis7_wasm_abi::ModuleStateUpdate>() + "shared".len() + "command".len() + 2,
            MemoryClass::Ordinary,
        )
        .unwrap();
    let command_event = stage
        .append_event(update("shared", "command", vec![2, 3]))
        .unwrap();
    let branch = FactoryStateBranch::new();
    assert_eq!(branch.read(&stage, "shared").unwrap(), Some(&[2, 3][..]));
    let candidate = branch
        .contribute_state(&stage, "shared", &[4, 5, 6])
        .unwrap()
        .finish()
        .unwrap();
    let factory_event = stage
        .accept_factory_module_state_candidate(candidate, "factory")
        .unwrap();
    assert_eq!(factory_event, command_event + 1);
    // This is the exact borrowed read path a following command consumes.
    assert_eq!(
        stage.borrowed_module_state("shared").unwrap(),
        Some(&[4, 5, 6][..])
    );
    assert_eq!(owner.state().world.state.module_states["shared"], vec![1]);

    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(input_fee);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn dropped_candidate_and_low_resource_accept_leave_stage_latest_unchanged() {
    const LIMIT: usize = 256 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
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
    let input_fee = memory
        .reserve(
            size_of::<oasis7_wasm_abi::ModuleStateUpdate>() + "shared".len() + "command".len() + 2,
            MemoryClass::Ordinary,
        )
        .unwrap();
    stage
        .append_event(update("shared", "command", vec![2, 3]))
        .unwrap();

    let before_candidate = memory.used();
    let dropped = FactoryStateBranch::new()
        .contribute_state(&stage, "shared", &[9; 1024])
        .unwrap();
    assert!(memory.used() > before_candidate);
    drop(dropped); // Factory business rejection before Stage acceptance
    assert_eq!(memory.used(), before_candidate);
    assert_eq!(stage.module_state("shared"), vec![2, 3]);

    let candidate = FactoryStateBranch::new()
        .contribute_state(&stage, "shared", &[7; 2048])
        .unwrap()
        .finish()
        .unwrap();
    let filler = memory
        .reserve(LIMIT - memory.used() - 1, MemoryClass::Ordinary)
        .unwrap();
    let next_event = stage.next_event_id();
    assert!(
        stage
            .accept_factory_module_state_candidate(candidate, "factory")
            .is_err()
    );
    assert_eq!(stage.next_event_id(), next_event);
    assert_eq!(stage.module_state("shared"), vec![2, 3]);
    assert_eq!(owner.state().world.state.module_states.get("shared"), None);
    drop(filler);

    drop(stage);
    drop(backend);
    drop(tx);
    drop(ctx);
    drop(input_fee);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn late_stage_map_copy_reservation_failure_latches_after_body_and_event_slot_admission() {
    const LIMIT: usize = 256 << 20;
    let memory = MemoryBudget::new(LIMIT, 0).unwrap();
    let pages = pages(&memory);
    let owner = owner(World::new(), &pages);
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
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

    let module_id = "late-map-copy";
    let trace_id = "factory-trace";
    let state = vec![7; 4096];
    let candidate = FactoryStateBranch::new()
        .contribute_state(&stage, module_id, &state)
        .unwrap()
        .finish()
        .unwrap();

    let event_body_bytes = size_of::<oasis7_wasm_abi::ModuleStateUpdate>();
    let event_slot_bytes = size_of::<crate::WorldEvent>();
    let map_copy_bytes = requested_btree_bytes::<String, Vec<u8>>(1)
        .and_then(|bytes| bytes.checked_add(module_id.len()))
        .and_then(|bytes| bytes.checked_add(state.len()))
        .expect("one-entry Stage module-state map copy size");
    let required_before_map_failure = trace_id
        .len()
        .checked_add(event_body_bytes)
        .and_then(|bytes| bytes.checked_add(event_slot_bytes))
        .and_then(|bytes| bytes.checked_add(map_copy_bytes))
        .and_then(|bytes| bytes.checked_sub(1))
        .expect("late map-copy failure allowance");
    let remaining = LIMIT - memory.used();
    let blocker_bytes = remaining
        .checked_sub(required_before_map_failure)
        .expect("test budget leaves room for all pre-map reservations");
    let blocker = memory
        .reserve(blocker_bytes, MemoryClass::Ordinary)
        .unwrap();
    assert_eq!(
        LIMIT - memory.used(),
        required_before_map_failure,
        "only the trace, body, event slot, and one-byte-short map copy remain"
    );

    let used_before_accept = memory.used();
    let next_event = stage.next_event_id();
    assert!(
        stage
            .accept_factory_module_state_candidate(candidate, trace_id)
            .is_err()
    );

    // The body and first event slot were both admitted. The next reservation
    // is precisely the Stage latest-map node/key/value copy and fails by one.
    assert_eq!(
        memory.used(),
        used_before_accept + trace_id.len() + event_body_bytes + event_slot_bytes
    );
    assert_eq!(stage.next_event_id(), next_event);
    assert!(stage.module_state(module_id).is_empty());
    assert!(
        owner
            .state()
            .world
            .state
            .module_states
            .get(module_id)
            .is_none()
    );
    match backend.take_failure() {
        Some(ControlPageError::Value(ValueTreeError::Memory(error))) => {
            assert_eq!(error.requested, map_copy_bytes);
        }
        other => panic!("expected Stage map-copy memory failure, got {other:?}"),
    }
    backend.with_io(|tx, _, _, ctx| {
        assert!(ctx.is_poisoned());
        let guard = tx.guard();
        assert!(matches!(
            tx.validate_transaction_identity(&guard),
            Err(ExecutionError::Aborted)
        ));
    });

    drop(stage);
    assert!(matches!(
        backend.finish(next_event, 0),
        Err(ControlPageError::Poisoned)
    ));
    drop(tx);
    drop(ctx);
    drop(blocker);
    drop(owner);
    drop(sink);
    drop(pages);
    assert_eq!(memory.used(), 0);
}

#[test]
fn foreign_stage_pool_rejects_candidate_before_map_or_event_mutation() {
    let memory_a = MemoryBudget::new(64 << 20, 0).unwrap();
    let pages_a = pages(&memory_a);
    let owner_a = owner(World::new(), &pages_a);
    let mut io_a = quota();
    let mut ctx_a =
        ControlPageContext::new(&memory_a, &mut io_a, work(), 1_000_000, || false).unwrap();
    let mut tx_a = ExecutionTransaction::begin(
        parent(owner_a.roots().clone()),
        [8; 32],
        &pages_a,
        &memory_a,
        limits(),
    )
    .unwrap();
    let mut sink_a = pages_a.clone();
    let backend_a =
        IndexedCommandControl::new(&mut tx_a, &pages_a, &mut sink_a, &mut ctx_a, 8192, 1 << 20)
            .unwrap();
    let stage_a = TrustedCommandStage::new_indexed(&owner_a.state().world, &backend_a).unwrap();
    let candidate = FactoryStateBranch::new()
        .contribute_state(&stage_a, "foreign", &[5, 6, 7])
        .unwrap()
        .finish()
        .unwrap();
    drop(stage_a);
    drop(backend_a);
    drop(tx_a);
    drop(ctx_a);
    drop(owner_a);
    drop(sink_a);
    drop(pages_a);
    assert!(
        memory_a.used() > 0,
        "candidate retains its own pool charges"
    );

    let memory_b = MemoryBudget::new(64 << 20, 0).unwrap();
    let pages_b = pages(&memory_b);
    let owner_b = owner(World::new(), &pages_b);
    let mut io_b = quota();
    let mut ctx_b =
        ControlPageContext::new(&memory_b, &mut io_b, work(), 1_000_000, || false).unwrap();
    let mut tx_b = ExecutionTransaction::begin(
        parent(owner_b.roots().clone()),
        [8; 32],
        &pages_b,
        &memory_b,
        limits(),
    )
    .unwrap();
    let mut sink_b = pages_b.clone();
    let backend_b =
        IndexedCommandControl::new(&mut tx_b, &pages_b, &mut sink_b, &mut ctx_b, 8192, 1 << 20)
            .unwrap();
    let mut stage_b = TrustedCommandStage::new_indexed(&owner_b.state().world, &backend_b).unwrap();
    let next_event = stage_b.next_event_id();
    assert!(
        stage_b
            .accept_factory_module_state_candidate(candidate, "foreign")
            .is_err()
    );
    assert!(stage_b.module_state("foreign").is_empty());
    assert_eq!(stage_b.next_event_id(), next_event);
    assert_eq!(memory_a.used(), 0, "foreign candidate values and fees drop");

    drop(stage_b);
    drop(backend_b);
    drop(tx_b);
    drop(ctx_b);
    drop(owner_b);
    drop(sink_b);
    drop(pages_b);
    assert_eq!(memory_b.used(), 0);
}
