//! Native depreciation publication is the material-normalization oracle.
use super::*;
use crate::WorldEventBody;
use crate::world::World;
use crate::world::paged_actions::tests::{quota, work};
use std::cell::Cell;

fn balance(amount: i64) -> Balances {
    BTreeMap::from([("ore".to_owned(), amount)])
}

fn source(world: Option<Balances>) -> World {
    let mut result = World::new();
    result.state.material_ledgers.clear();
    result.state.materials = balance(3);
    if let Some(world) = world {
        result
            .state
            .material_ledgers
            .insert(MaterialLedgerId::world(), world);
    }
    result
        .state
        .material_ledgers
        .insert(MaterialLedgerId::agent("actor"), balance(41));
    result
}

fn depreciation() -> DomainEvent {
    DomainEvent::FactoryDurabilityChanged {
        factory_id: "missing".into(),
        previous_durability_ppm: 100,
        durability_ppm: 50,
        reason: "depreciation_tick".into(),
    }
}

#[test]
fn latest_material_normalization_matches_native_even_for_a_missing_factory() {
    for world_ledger in [None, Some(Balances::new()), Some(balance(9))] {
        let base = source(world_ledger);
        let mut hot = base.clone();
        let event = depreciation();
        hot.append_event(WorldEventBody::Domain(event.clone()), None)
            .unwrap();
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&base.state, &memory);
        assert!(rows.projection_base_matches(&base.state));
        assert!(!rows.projection_base_matches(&hot.state));

        let before = memory.used();
        drop(
            rows.prepare_factory_depreciation_body(&event, 1 << 20, &mut ctx)
                .unwrap(),
        );
        assert_eq!(memory.used(), before);
        assert!(rows.projection(&mut ctx).unwrap().is_none());
        assert_eq!(rows.compatibility(&mut ctx).unwrap(), &base.state.materials);

        for _ in 0..2 {
            let plan = rows
                .prepare_factory_depreciation_body(&event, 1 << 20, &mut ctx)
                .unwrap();
            plan.apply();
            assert_eq!(rows.compatibility(&mut ctx).unwrap(), &hot.state.materials);
            let (projected, world) = rows.projection(&mut ctx).unwrap().unwrap();
            assert_eq!(projected, &hot.state.materials);
            assert_eq!(
                world,
                &hot.state.material_ledgers[&MaterialLedgerId::world()]
            );
            assert_eq!(
                rows.ledger(&MaterialLedgerId::world(), &mut ctx).unwrap(),
                Some(world)
            );
            assert_eq!(
                rows.ledger(&MaterialLedgerId::agent("actor"), &mut ctx)
                    .unwrap(),
                Some(&balance(41))
            );
        }
        assert_eq!(
            base.state.material_ledgers[&MaterialLedgerId::agent("actor")],
            balance(41)
        );
        assert!(base.state.factories.is_empty() && hot.state.factories.is_empty());
        drop(rows);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn replacement_prepays_the_old_material_graph_drop_at_n_minus_one_and_n() {
    let base = source(Some(balance(9)));
    let height = (usize::BITS - base.state.material_ledgers.len().leading_zeros()) as usize;
    let source_bytes = height * 12 * size_of::<MaterialLedgerId>()
        + 4 * "ore".len()
        + 2 * size_of::<PreparedMaterialNormalization<'_, '_>>();
    let drop_bytes =
        2 * oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(1).unwrap();
    for available in [drop_bytes - 1, drop_bytes] {
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut bounded = work();
        bounded.bytes_remaining = (source_bytes + available) as u64;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, bounded, 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&base.state, &memory);
        rows.prepare_normalization(1 << 20, &mut ctx)
            .unwrap()
            .apply();
        let initial_fee = memory.used();
        let initial_key = rows
            .latest
            .as_ref()
            .unwrap()
            .materials()
            .first_key_value()
            .unwrap()
            .0
            .as_ptr();
        match rows.prepare_normalization(1 << 20, &mut ctx) {
            Ok(plan) if available == drop_bytes => plan.apply(),
            Err(PagedActionError::Page(
                oasis7_world_state::control_page_cbor::ControlPageError::Value(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "control consumer bytes",
                    ),
                ),
            )) if available < drop_bytes => assert!(ctx.is_poisoned()),
            _ => panic!("incorrect material drop admission at {available} bytes"),
        }
        let latest_key = rows
            .latest
            .as_ref()
            .unwrap()
            .materials()
            .first_key_value()
            .unwrap()
            .0
            .as_ptr();
        assert_eq!(latest_key == initial_key, available < drop_bytes);
        assert_eq!(memory.used(), initial_fee);
        drop(rows);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn cancellation_and_foreign_pool_leave_the_last_funded_material_value_unchanged() {
    let base = source(Some(balance(9)));
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut local_io = quota();
    let mut foreign_io = quota();
    let cancelled = Cell::new(false);
    let mut ctx = ControlPageContext::new(&memory, &mut local_io, work(), 1_000_000, || {
        cancelled.get()
    })
    .unwrap();
    let mut other =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), 1_000_000, || false).unwrap();
    let mut rows = MaterialRows::new(&base.state, &memory);
    rows.prepare_normalization(1 << 20, &mut ctx)
        .unwrap()
        .apply();
    let retained = memory.used();
    let before = rows.latest.as_ref().unwrap().materials();
    assert_eq!(before, &balance(9));
    assert!(matches!(
        rows.ledger(&MaterialLedgerId::world(), &mut other),
        Err(PagedActionError::Invalid("tick material source pool"))
    ));
    assert!(other.is_poisoned());
    cancelled.set(true);
    assert_paged_materials_err(
        &rows.prepare_normalization(1 << 20, &mut ctx),
        "rows.prepare_normalization(1 << 20, &mut ctx)",
    );
    assert!(ctx.is_poisoned());
    assert_eq!(rows.latest.as_ref().unwrap().materials(), &balance(9));
    assert_eq!(memory.used(), retained);
    assert_eq!(base.state.materials, balance(3));
    drop(rows);
    drop(ctx);
    drop(other);
    assert_eq!(memory.used(), 0);
    assert_eq!(foreign.used(), 0);
}

#[test]
fn sparse_transfer_and_factory_edits_share_latest_balances_and_projection() {
    use oasis7_world_state::state::{TickMaterialReplayFields, WorldStateProjection};
    let owner = MaterialLedgerId::agent("actor");
    let factory = MaterialLedgerId::factory("machine");
    let world = MaterialLedgerId::World;
    let mut base = source(None);
    base.state
        .material_ledgers
        .get_mut(&owner)
        .unwrap()
        .insert("parts".into(), 3);
    let unrelated_before = base.state.material_ledgers[&owner].clone();
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = MaterialRows::new(&base.state, &memory);
    rows.prepare_ledger_writes(
        &owner,
        || [("parts", 2)].into_iter(),
        false,
        1 << 20,
        &mut ctx,
    )
    .unwrap()
    .apply(&mut rows);
    rows.prepare_transit_materials(
        [Some((&owner, "ore", 34)), Some((&factory, "ore", 7))],
        &mut ctx,
    )
    .unwrap()
    .apply(&mut rows);
    rows.prepare_ledger_writes(
        &factory,
        || [("ore", 4), ("spare", 2)].into_iter(),
        true,
        1 << 20,
        &mut ctx,
    )
    .unwrap()
    .apply(&mut rows);
    rows.prepare_transit_materials(
        [Some((&factory, "ore", 2)), Some((&factory, "ore", 4))],
        &mut ctx,
    )
    .unwrap()
    .apply(&mut rows);
    rows.prepare_transit_materials(
        [Some((&world, "ore", 0)), Some((&world, "spare", 3))],
        &mut ctx,
    )
    .unwrap()
    .apply(&mut rows);
    rows.prepare_factory_depreciation_body(&depreciation(), 1 << 20, &mut ctx)
        .unwrap()
        .apply();
    assert_eq!(rows.raw_balance(&owner, "parts", &mut ctx).unwrap(), 2);
    assert_eq!(rows.build_balance(&owner, "ore", &mut ctx).unwrap(), 34);
    assert_eq!(rows.build_balance(&factory, "ore", &mut ctx).unwrap(), 4);
    assert_eq!(rows.raw_balance(&factory, "spare", &mut ctx).unwrap(), 2);
    assert_eq!(rows.build_balance(&world, "ore", &mut ctx).unwrap(), 0);
    assert_eq!(rows.raw_balance(&world, "spare", &mut ctx).unwrap(), 3);
    assert_eq!(base.state.material_ledgers[&owner], unrelated_before);

    let (normalized_world, material_balances) = rows.transit_projection(&mut ctx).unwrap();
    assert_eq!(normalized_world, Some(&balance(3)));
    let fields = TickMaterialReplayFields {
        industry: &Default::default(),
        normalized_world,
        material_balances,
        route_reservations: &BTreeMap::new(),
        route_availability: &BTreeMap::new(),
        completed_routes: &Default::default(),
        direct_receipts: &BTreeMap::new(),
        pending_transits: &BTreeMap::new(),
    };
    let overlay = WorldStateProjection::borrowed(&base.state).with_tick_material_replay(fields);
    let projected = serde_json::to_value(overlay).unwrap();
    assert_eq!(projected["materials"], serde_json::json!({"spare": 3}));
    assert_eq!(
        projected["material_ledgers"],
        serde_json::json!({
            "world":{"spare":3}, "agent:actor":{"ore":34,"parts":2}, "factory:machine":{"ore":4,"spare":2}
        })
    );
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn replay_only_normalizes_world_and_whole_patch_is_funded_before_apply() {
    let base = source(Some(Balances::new()));
    let world = MaterialLedgerId::World;
    let owner = MaterialLedgerId::agent("actor");
    let pool_size = 8 << 20;
    let memory = MemoryBudget::new(pool_size, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = MaterialRows::new(&base.state, &memory);
    assert_eq!(rows.raw_balance(&world, "ore", &mut ctx).unwrap(), 0);
    assert_eq!(rows.build_balance(&world, "ore", &mut ctx).unwrap(), 3);
    let normalization = rows
        .prepare_transit_materials([None, None], &mut ctx)
        .unwrap();
    assert_eq!(rows.raw_balance(&world, "ore", &mut ctx).unwrap(), 0);
    normalization.apply(&mut rows);
    assert_eq!(rows.raw_balance(&world, "ore", &mut ctx).unwrap(), 3);
    assert!(rows.transit_projection(&mut ctx).unwrap().1.is_empty());

    let patch = [Some((&world, "ore", 2)), Some((&owner, "ore", 42))];
    let before = memory.used();
    let plan = rows.prepare_transit_materials(patch, &mut ctx).unwrap();
    let peak = memory.used() - before;
    assert!(peak > 0);
    drop(plan);
    assert_eq!(memory.used(), before);
    let filler = memory
        .reserve(pool_size - before - peak + 1, MemoryClass::Ordinary)
        .unwrap();
    assert_paged_materials_err(
        &rows.prepare_transit_materials(patch, &mut ctx),
        "rows.prepare_transit_materials(patch, &mut ctx)",
    );
    assert!(rows.transit_projection(&mut ctx).unwrap().1.is_empty());
    drop(filler);
    let filler = memory
        .reserve(pool_size - before - peak, MemoryClass::Ordinary)
        .unwrap();
    rows.prepare_transit_materials(patch, &mut ctx)
        .unwrap()
        .apply(&mut rows);
    assert_eq!(rows.raw_balance(&world, "ore", &mut ctx).unwrap(), 2);
    assert_eq!(rows.raw_balance(&owner, "ore", &mut ctx).unwrap(), 42);
    drop(filler);
    drop(rows);
    drop(ctx);
    assert_eq!(memory.used(), 0);
}

#[test]
fn raw_zero_and_normalized_removal_replay_in_both_orders() {
    use super::super::material_transit::TransitRows;
    use oasis7_world_state::state::WorldStateProjection;

    let owner = MaterialLedgerId::agent("actor");
    for world_ledger in [None, Some(Balances::new()), Some(balance(9))] {
        let base = source(world_ledger);
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&base.state, &memory);
        let transit = TransitRows::new(&base.state, &memory);
        let raw = rows
            .prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut ctx)
            .unwrap();
        assert_eq!(
            rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
            Some(41)
        );
        raw.apply(&mut rows);
        assert_eq!(
            rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
            Some(0)
        );
        assert!(rows.projection(&mut ctx).unwrap().is_none());
        let projected = WorldStateProjection::borrowed(&base.state)
            .with_tick_material_replay(transit.projection(&rows, &mut ctx).unwrap());
        let mut expected = base.state.clone();
        expected
            .material_ledgers
            .get_mut(&owner)
            .unwrap()
            .insert("ore".into(), 0);
        assert_eq!(
            serde_json::to_vec(&projected).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );

        rows.prepare_ledger_writes(&owner, || [("ore", 0)].into_iter(), true, 1 << 20, &mut ctx)
            .unwrap()
            .apply(&mut rows);
        assert_eq!(
            rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
            None
        );
        expected
            .material_ledgers
            .get_mut(&owner)
            .unwrap()
            .remove("ore");
        expected
            .apply_domain_event_industry(&depreciation(), expected.time)
            .unwrap();
        let projected = WorldStateProjection::borrowed(&base.state)
            .with_tick_material_replay(transit.projection(&rows, &mut ctx).unwrap());
        assert_eq!(
            serde_json::to_vec(&projected).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );

        rows.prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut ctx)
            .unwrap()
            .apply(&mut rows);
        assert_eq!(
            rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
            Some(0)
        );
        expected
            .material_ledgers
            .get_mut(&owner)
            .unwrap()
            .insert("ore".into(), 0);
        let projected = WorldStateProjection::borrowed(&base.state)
            .with_tick_material_replay(transit.projection(&rows, &mut ctx).unwrap());
        assert_eq!(
            serde_json::to_vec(&projected).unwrap(),
            serde_json::to_vec(&expected).unwrap()
        );
        assert_eq!(
            serde_cbor::to_vec(&projected).unwrap(),
            serde_cbor::to_vec(&expected).unwrap()
        );
    }
}

#[test]
fn raw_zero_cannot_change_the_material_bank_without_full_payment() {
    let base = source(None);
    let owner = MaterialLedgerId::agent("actor");
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let baseline = memory.used();
    let rows = MaterialRows::new(&base.state, &memory);
    let accepted = rows
        .prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut ctx)
        .unwrap();
    let peak = memory.used();
    assert!(peak > baseline);
    drop(accepted);
    assert_eq!(memory.used(), baseline);
    let short = memory
        .reserve((8 << 20) - peak + 1, MemoryClass::Ordinary)
        .unwrap();
    assert_paged_materials_err(
        &rows.prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut ctx),
        "rows.prepare_raw_agent_material_write(&owner, \"ore\", 0, 1 << 20, &m...",
    );
    assert_eq!(
        rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
        Some(41)
    );
    assert!(rows.transit_projection(&mut ctx).unwrap().1.is_empty());
    drop(short);

    let foreign = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut foreign_io = quota();
    let mut foreign_ctx =
        ControlPageContext::new(&foreign, &mut foreign_io, work(), 1_000_000, || false).unwrap();
    let foreign_baseline = foreign.used();
    assert_paged_materials_err(
        &rows.prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut foreign_ctx),
        "rows.prepare_raw_agent_material_write(&owner, \"ore\", 0, 1 << 20, &m...",
    );
    assert_eq!(foreign.used(), foreign_baseline);
    drop(foreign_ctx);
    assert_eq!(foreign.used(), 0);

    let mut cancelled_io = quota();
    let cancel = Cell::new(false);
    let mut cancelled =
        ControlPageContext::new(&memory, &mut cancelled_io, work(), 1_000_000, || {
            cancel.get()
        })
        .unwrap();
    let cancellation_baseline = memory.used();
    cancel.set(true);
    assert_paged_materials_err(
        &rows.prepare_raw_agent_material_write(&owner, "ore", 0, 1 << 20, &mut cancelled),
        "rows.prepare_raw_agent_material_write(&owner, \"ore\", 0, 1 << 20, &m...",
    );
    assert_eq!(memory.used(), cancellation_baseline);
    drop(cancelled);
    assert_eq!(memory.used(), baseline);
    assert_eq!(
        rows.latest_balance(&owner, "ore", false, &mut ctx).unwrap(),
        Some(41)
    );
}

#[test]
fn module_lifecycle_material_plan_leaves_current_rows_untouched_until_owned_apply() {
    use oasis7_agent_api::world_action::{ModuleInstallTarget, ResourceKind};
    let base = source(Some(balance(9)));
    let memory = MemoryBudget::new(8 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = MaterialRows::new(&base.state, &memory);
    let event = DomainEvent::ModuleInstalled {
        installer_agent_id: "actor".into(),
        instance_id: "instance".into(),
        module_id: "module".into(),
        module_version: "1".into(),
        wasm_hash: "hash".into(),
        install_target: ModuleInstallTarget::SelfAgent,
        active: false,
        proposal_id: 1,
        manifest_hash: "manifest".into(),
        fee_kind: ResourceKind::Data,
        fee_amount: 0,
    };
    let before = memory.used();
    drop(
        rows.prepare_module_instance_event(&event, 1 << 20, &mut ctx)
            .unwrap(),
    );
    assert_eq!(memory.used(), before);
    assert_eq!(rows.compatibility(&mut ctx).unwrap(), &balance(3));
    rows.prepare_module_instance_event(&event, 1 << 20, &mut ctx)
        .unwrap()
        .apply();
    assert_eq!(rows.compatibility(&mut ctx).unwrap(), &balance(9));
    assert_eq!(
        rows.ledger(&MaterialLedgerId::agent("actor"), &mut ctx)
            .unwrap(),
        Some(&balance(41))
    );
    assert_eq!(base.state.materials, balance(3));
}

fn assert_paged_materials_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
