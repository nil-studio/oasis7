use super::*;
fn work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 100_000,
        bytes_remaining: 8 << 20,
        max_depth: 64,
        max_map_keys: 1024,
        max_key_bytes: 1 << 16,
    }
}
fn quota() -> ValueIoBudget {
    ValueIoBudget {
        nodes_remaining: 100_000,
        read_bytes_remaining: 8 << 20,
        write_bytes_remaining: 8 << 20,
    }
}
fn balance(value: i64) -> Balances {
    BTreeMap::from([("ore".to_owned(), value)])
}

#[test]
fn normalized_materials_match_original_core_source_for_missing_empty_and_conflicting_world() {
    for world in [None, Some(Balances::new()), Some(balance(9))] {
        for compat in [Balances::new(), balance(3)] {
            let mut original = crate::state::WorldState {
                materials: compat.clone(),
                ..Default::default()
            };
            if let Some(world) = &world {
                original
                    .material_ledgers
                    .insert(MaterialLedgerId::world(), world.clone());
            }
            let event = crate::events::DomainEvent::AgentMoved {
                agent_id: "absent".into(),
                from: oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
                to: oasis7_agent_api::world_action::GeoPos::new(1, 0, 0),
            };
            crate::state::core_policy_transition::PreparedCorePolicyEvent::prepare(
                &original, &event, 1,
            )
            .unwrap()
            .install_infallible(&mut original);
            let memory = MemoryBudget::new(16 << 20, 0).unwrap();
            let mut io = quota();
            let mut ctx =
                ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
            let owned = ctx
                .construct_tick_normalized_materials(world.as_ref(), &compat, 1 << 20)
                .unwrap();
            assert_eq!(owned.materials(), &original.materials);
            assert_eq!(
                owned.world_materials(),
                &original.material_ledgers[&MaterialLedgerId::world()]
            );
            if !owned.materials().is_empty() {
                assert_ne!(
                    owned.materials().first_key_value().unwrap().0.as_ptr(),
                    owned
                        .world_materials()
                        .first_key_value()
                        .unwrap()
                        .0
                        .as_ptr()
                );
            }
            drop(ctx);
            assert!(memory.used() >= 2 * size_of::<Balances>());
            drop(owned);
            assert_eq!(memory.used(), 0);
        }
    }
}

#[test]
fn normalized_materials_exact_zero_n_minus_one_n_and_source_drop() {
    let source = balance(8);
    let n = 2
        * (size_of::<Balances>()
            + oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(1).unwrap()
            + 3);
    for available in [0, n - 1, n] {
        const LIMIT: usize = 16 << 20;
        let memory = MemoryBudget::new(LIMIT, 0).unwrap();
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let before = memory.used();
        let blocker = memory
            .reserve(LIMIT - before - available, MemoryClass::Ordinary)
            .unwrap();
        let mut input = source.clone();
        // The clone plan uses the original String clone's length, never this
        // source's excess capacity or a retained/adopted output approximation.
        let mut key = String::with_capacity(4096);
        key.push_str("ore");
        input.clear();
        input.insert(key, 8);
        let result = ctx.construct_tick_normalized_materials(Some(&input), &Balances::new(), n);
        if available < n {
            assert!(result.is_err());
            assert!(ctx.is_poisoned());
            assert_eq!(memory.used(), before + blocker.bytes());
            drop(blocker);
            drop(ctx);
        } else {
            let owned = result.unwrap();
            drop(input);
            drop(ctx);
            drop(blocker);
            assert_eq!(memory.used(), n);
            assert_eq!(owned.materials(), &source);
            assert_eq!(owned.world_materials(), &source);
            drop(owned);
        }
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn material_transfer_rejects_foreign_and_nonempty_destinations_without_detaching_owner() {
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
    for nonempty in [false, true] {
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
        let owner = ctx
            .construct_tick_normalized_materials(None, &balance(7), 1 << 20)
            .unwrap();
        let mut compat = if nonempty {
            balance(99)
        } else {
            Balances::new()
        };
        let mut world = Balances::new();
        let mut marker = foreign.reserve(0, MemoryClass::Ordinary).unwrap();
        assert!(
            owner
                .prepare_into_slots(&mut compat, &mut world, &mut marker, &mut ctx)
                .is_err()
        );
        assert!(world.is_empty());
        if nonempty {
            assert_eq!(compat, balance(99));
        } else {
            assert!(compat.is_empty());
        }
        drop(ctx);
        drop(marker);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

#[test]
fn typed_ledger_skeleton_clones_only_keys_and_supplies_real_world_ordinal() {
    let source = Ledgers::from([
        (MaterialLedgerId::agent("actor"), balance(3)),
        (MaterialLedgerId::site("site"), balance(4)),
        (MaterialLedgerId::factory("factory"), balance(5)),
    ]);
    let memory = MemoryBudget::new(16 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100_000, || false).unwrap();
    let owned = ctx
        .construct_tick_material_ledger_skeleton(&source, 1 << 20)
        .unwrap();
    assert_eq!(owned.ledger_count(), source.len() + 1);
    let mut expected = source.clone();
    expected.insert(MaterialLedgerId::world(), Balances::new());
    let ordinal = expected
        .keys()
        .position(|key| key == &MaterialLedgerId::world())
        .unwrap();
    assert_eq!(owned.world_position(), ordinal);
    let mut fee = memory.reserve(0, MemoryClass::Ordinary).unwrap();
    let mut slot = Ledgers::new();
    owned
        .prepare_into_slot(&mut slot, &mut fee, &mut ctx)
        .unwrap();
    assert!(slot.values().all(BTreeMap::is_empty));
    assert!(slot.keys().eq(expected.keys()));
    drop(ctx);
    drop(source);
    drop(expected);
    assert!(memory.used() > 0);
    drop(slot);
    drop(fee);
    assert_eq!(memory.used(), 0);
}
