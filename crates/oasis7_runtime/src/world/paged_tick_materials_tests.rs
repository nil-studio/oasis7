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
    assert!(rows.prepare_normalization(1 << 20, &mut ctx).is_err());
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
