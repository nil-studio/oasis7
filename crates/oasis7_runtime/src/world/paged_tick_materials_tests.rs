//! Actual ordinary publication is the oracle, not the broader replay reducer.
use super::*;
use crate::agent_cell::AgentCell;
use crate::agent_state::AgentState;
use crate::world::World;
use crate::world::paged_actions::tests::{quota, work};
use crate::{RejectReason, WorldEventBody};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_proto::memory_budget::MemoryBudget;
fn balance(amount: i64) -> Balances {
    BTreeMap::from([("ore".into(), amount)])
}
fn source(world: Option<Balances>, compatibility: Balances) -> World {
    let mut result = World::new();
    result.state.material_ledgers.clear();
    result.state.materials = compatibility;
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
        .state
        .material_ledgers
        .insert(MaterialLedgerId::site("site"), balance(42));
    result
        .state
        .material_ledgers
        .insert(MaterialLedgerId::factory("factory"), balance(43));
    result.state.agents.insert(
        "actor".into(),
        AgentCell::new(AgentState::new("actor", GeoPos::new(0, 0, 0)), 0),
    );
    result
}
fn moved() -> DomainEvent {
    DomainEvent::AgentMoved {
        agent_id: "actor".into(),
        from: GeoPos::new(0, 0, 0),
        to: GeoPos::new(1, 2, 3),
    }
}
fn registered() -> DomainEvent {
    DomainEvent::AgentRegistered {
        agent_id: "new".into(),
        pos: GeoPos::new(2, 3, 4),
        registration_contract_version: 0,
    }
}
fn rejected() -> DomainEvent {
    DomainEvent::ActionRejected {
        action_id: 7,
        reason: RejectReason::RuleDenied {
            notes: vec!["test denial".into()],
        },
    }
}

#[test]
fn material_candidate_matches_hot_registered_move_and_rejected_publications() {
    for world_ledger in [None, Some(Balances::new()), Some(balance(9))] {
        for compatibility in [Balances::new(), balance(3)] {
            for event in [registered(), moved(), rejected()] {
                let mut actual = source(world_ledger.clone(), compatibility.clone());
                let before = actual.state.material_ledgers.clone();
                let old_graph_pointers: Vec<_> = [
                    MaterialLedgerId::agent("actor"),
                    MaterialLedgerId::site("site"),
                    MaterialLedgerId::factory("factory"),
                ]
                .into_iter()
                .map(|key| {
                    let pointer = actual.state.material_ledgers[&key]
                        .first_key_value()
                        .unwrap()
                        .0
                        .as_ptr() as usize;
                    (key, pointer)
                })
                .collect();
                let mut hot = actual.clone();
                hot.append_event(WorldEventBody::Domain(event.clone()), None)
                    .unwrap();
                let memory = MemoryBudget::new(32 << 20, 0).unwrap();
                let mut io = quota();
                let mut ctx =
                    ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
                let mut rows =
                    MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
                let normalized = rows.normalize_core_body(&event, 8 << 20, &mut ctx).unwrap();
                assert_eq!(
                    normalized,
                    !matches!(event, DomainEvent::ActionRejected { .. })
                );
                let mut allocations = MaterialFieldAllocations::default();
                let prepared =
                    PreparedMaterials::prepare(rows, &allocations, 8 << 20, &mut ctx).unwrap();
                assert_eq!(prepared.is_some(), normalized);
                drop(ctx);
                if let Some(prepared) = prepared {
                    assert_eq!(
                        super::super::agents::count_native_install_allocations(|| {
                            prepared.install(&mut actual.state, &mut allocations);
                        }),
                        0,
                        "typed material install allocated"
                    );
                }
                assert_eq!(actual.state.materials, hot.state.materials);
                assert_eq!(actual.state.material_ledgers, hot.state.material_ledgers);
                for key in [
                    MaterialLedgerId::agent("actor"),
                    MaterialLedgerId::site("site"),
                    MaterialLedgerId::factory("factory"),
                ] {
                    assert_eq!(actual.state.material_ledgers[&key], before[&key]);
                }
                for (key, pointer) in old_graph_pointers {
                    assert_eq!(
                        actual.state.material_ledgers[&key]
                            .first_key_value()
                            .unwrap()
                            .0
                            .as_ptr() as usize,
                        pointer,
                        "old ledger graph was copied"
                    );
                }
                drop(actual);
                drop(allocations);
                assert_eq!(memory.used(), 0);
            }
        }
    }
}

#[test]
fn material_latest_two_successes_and_next_tick_preserve_joint_graph_funding() {
    let mut actual = source(Some(balance(9)), balance(3));
    let mut hot = actual.clone();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut allocations = MaterialFieldAllocations::default();
    for _ in 0..2 {
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
        for event in [registered(), moved()] {
            assert!(rows.normalize_core_body(&event, 8 << 20, &mut ctx).unwrap());
            hot.append_event(WorldEventBody::Domain(event), None)
                .unwrap();
            assert_eq!(rows.compatibility(), &hot.state.materials);
            assert_eq!(
                rows.world(&mut ctx).unwrap(),
                hot.state.material_ledgers.get(&MaterialLedgerId::world())
            );
        }
        let prepared = PreparedMaterials::prepare(rows, &allocations, 8 << 20, &mut ctx)
            .unwrap()
            .unwrap();
        drop(ctx);
        assert!(memory.used() > 0);
        assert_eq!(
            super::super::agents::count_native_install_allocations(|| {
                prepared.install(&mut actual.state, &mut allocations);
            }),
            0,
            "next-tick material replacement allocated"
        );
        assert_eq!(actual.state.materials, hot.state.materials);
        assert_eq!(actual.state.material_ledgers, hot.state.material_ledgers);
        assert!(memory.used() > 0);
    }
    drop(actual);
    drop(allocations);
    assert_eq!(memory.used(), 0);
}

#[test]
fn material_prepared_drop_cancel_foreign_and_unwind_leave_source_unchanged() {
    let actual = source(None, balance(3));
    let before = serde_cbor::to_vec(&actual.state).unwrap();
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let foreign = MemoryBudget::new(32 << 20, 0).unwrap();
    let allocations = MaterialFieldAllocations::default();
    for mode in 0..4 {
        let cancelled = std::cell::Cell::new(false);
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || cancelled.get())
                .unwrap();
        let mut rows = MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
        rows.normalize_core_body(&moved(), 8 << 20, &mut ctx)
            .unwrap();
        match mode {
            0 | 1 => {
                let prepared = PreparedMaterials::prepare(rows, &allocations, 8 << 20, &mut ctx)
                    .unwrap()
                    .unwrap();
                drop(ctx);
                if mode == 0 {
                    drop(prepared);
                } else {
                    assert!(
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
                            let _owner = prepared;
                            panic!("before material P");
                        }))
                        .is_err()
                    );
                }
            }
            2 => {
                cancelled.set(true);
                assert!(PreparedMaterials::prepare(rows, &allocations, 8 << 20, &mut ctx).is_err());
                assert!(ctx.is_poisoned());
                drop(ctx);
            }
            _ => {
                drop(ctx);
                let mut io = quota();
                let mut other =
                    ControlPageContext::new(&foreign, &mut io, work(), 1_000_000, || false)
                        .unwrap();
                assert!(
                    PreparedMaterials::prepare(rows, &allocations, 8 << 20, &mut other).is_err()
                );
                assert!(other.is_poisoned());
                drop(other);
            }
        }
        assert_eq!(serde_cbor::to_vec(&actual.state).unwrap(), before);
        assert_eq!(memory.used(), 0);
        assert_eq!(foreign.used(), 0);
    }
}

#[test]
fn small_world_source_still_prepays_large_stale_compatibility_destruction() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    for large_compatibility in [false, true] {
        let compatibility = if large_compatibility {
            (0..4096).map(|i| (format!("old-{i}"), i)).collect()
        } else {
            balance(3)
        };
        let actual = source(Some(balance(9)), compatibility);
        let before = serde_cbor::to_vec(&actual.state).unwrap();
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = quota();
        let mut bounded = work();
        bounded.bytes_remaining = 32 << 10;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, bounded, 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
        // Both cases copy the same tiny selected World graph successfully.
        rows.normalize_core_body(&moved(), 8 << 20, &mut ctx)
            .unwrap();
        assert_eq!(rows.compatibility(), &balance(9));
        let result = PreparedMaterials::prepare(
            rows,
            &MaterialFieldAllocations::default(),
            8 << 20,
            &mut ctx,
        );
        if large_compatibility {
            assert!(matches!(
                result,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::ResourceLimited("control consumer bytes")
                )))
            ));
            assert!(ctx.is_poisoned());
        } else {
            drop(result.unwrap().unwrap());
        }
        assert_eq!(serde_cbor::to_vec(&actual.state).unwrap(), before);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn consecutive_material_successes_prepay_old_latest_drop_with_exact_work_boundary() {
    use oasis7_formal_protocol::incremental_value::ValueTreeError;
    use oasis7_world_state::control_page_cbor::ControlPageError;
    let actual = source(Some(balance(9)), balance(3));
    let key_bytes = "ore".len();
    let height =
        (usize::BITS - actual.state.material_ledgers.len().max(1).leading_zeros()) as usize;
    // The first source uses one original World unit-key lookup; the second
    // reads the held latest. Four original map clones each copy one key text.
    let prefix = height * 12 * size_of::<MaterialLedgerId>()
        + 4 * key_bytes
        + 2 * size_of::<PreparedMaterialNormalization<'_, '_>>();
    let drop_n = 2 * oasis7_proto::memory_budget::requested_btree_bytes::<String, i64>(1).unwrap();
    for available_drop_work in [0, drop_n - 1, drop_n] {
        let memory = MemoryBudget::new(32 << 20, 0).unwrap();
        let mut io = quota();
        let mut bounded = work();
        bounded.bytes_remaining = (prefix + available_drop_work) as u64;
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, bounded, 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
        rows.normalize_core_body(&registered(), 8 << 20, &mut ctx)
            .unwrap();
        let before = memory.used();
        let pointer = rows.compatibility().first_key_value().unwrap().0.as_ptr();
        let result = rows.normalize_core_body(&moved(), 8 << 20, &mut ctx);
        if available_drop_work < drop_n {
            assert!(matches!(
                result,
                Err(PagedActionError::Page(ControlPageError::Value(
                    ValueTreeError::ResourceLimited("control consumer bytes")
                )))
            ));
            assert!(ctx.is_poisoned());
            assert_eq!(
                rows.compatibility().first_key_value().unwrap().0.as_ptr(),
                pointer,
                "failed drop admission replaced the held source"
            );
        } else {
            assert!(result.unwrap());
            assert!(!ctx.is_poisoned());
            assert_ne!(
                rows.compatibility().first_key_value().unwrap().0.as_ptr(),
                pointer
            );
        }
        assert_eq!(
            memory.used(),
            before,
            "new temporary graph leaked or original fee escaped"
        );
        drop(ctx);
        drop(rows);
        assert_eq!(memory.used(), 0);
    }
}

#[test]
fn material_normalization_plan_drop_keeps_latest_and_apply_is_allocation_free() {
    let actual = source(Some(balance(9)), balance(3));
    let memory = MemoryBudget::new(32 << 20, 0).unwrap();
    let mut io = quota();
    let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
    let mut rows = MaterialRows::new(&actual.state.material_ledgers, &actual.state.materials);
    rows.normalize_core_body(&registered(), 8 << 20, &mut ctx)
        .unwrap();
    let baseline = memory.used();
    let original = rows.compatibility().first_key_value().unwrap().0.as_ptr();
    let plan = rows
        .prepare_core_body(&moved(), 8 << 20, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(
        plan.target
            .compatibility()
            .first_key_value()
            .unwrap()
            .0
            .as_ptr(),
        original,
        "preparation installed before the event capacity gate"
    );
    assert!(memory.used() > baseline);
    drop(plan);
    assert_eq!(memory.used(), baseline);
    assert_eq!(
        rows.compatibility().first_key_value().unwrap().0.as_ptr(),
        original
    );
    let plan = rows
        .prepare_core_body(&moved(), 8 << 20, &mut ctx)
        .unwrap()
        .unwrap();
    assert_eq!(
        super::super::agents::count_native_install_allocations(|| plan.apply()),
        0
    );
    assert_eq!(memory.used(), baseline);
    assert_ne!(
        rows.compatibility().first_key_value().unwrap().0.as_ptr(),
        original
    );
    drop(ctx);
    drop(rows);
    assert_eq!(memory.used(), 0);
}

#[test]
fn factory_depreciation_normalizes_materials_even_for_a_missing_outer_key() {
    for world_ledger in [None, Some(Balances::new()), Some(balance(9))] {
        let base = source(world_ledger, balance(3));
        let mut hot = base.clone();
        let event = DomainEvent::FactoryDurabilityChanged {
            factory_id: "missing".into(),
            previous_durability_ppm: 100,
            durability_ppm: 50,
            reason: "depreciation_tick".into(),
        };
        hot.append_event(WorldEventBody::Domain(event.clone()), None)
            .unwrap();
        let memory = MemoryBudget::new(8 << 20, 0).unwrap();
        let mut io = quota();
        let mut ctx =
            ControlPageContext::new(&memory, &mut io, work(), 1_000_000, || false).unwrap();
        let mut rows = MaterialRows::new(&base.state.material_ledgers, &base.state.materials);
        let plan = rows
            .prepare_factory_depreciation_body(&event, 1 << 20, &mut ctx)
            .unwrap();
        drop(plan);
        assert!(rows.latest.is_none());
        assert_eq!(rows.compatibility(), &base.state.materials);
        let plan = rows
            .prepare_factory_depreciation_body(&event, 1 << 20, &mut ctx)
            .unwrap();
        plan.apply();
        assert_eq!(rows.compatibility(), &hot.state.materials);
        assert_eq!(
            rows.world(&mut ctx).unwrap().unwrap(),
            &hot.state.material_ledgers[&MaterialLedgerId::world()]
        );
        assert!(base.state.factories.is_empty() && hot.state.factories.is_empty());
        drop(rows);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
