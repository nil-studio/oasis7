use super::*;
#[test]
fn multi_batch_held_outputs_drain_without_deadlock_and_preserve_legacy_world_ledger_balances() {
    // Codex Finding 2 & 4: two held batches exceeding total capacity together must still drain
    // individually as capacity frees, and legacy `WorldState::materials` balances must be preserved
    // when `material_ledgers[World]` starts unpopulated.
    let mut state = fixture_world_state();
    state.materials.insert("slag".into(), 2);
    state.materials.insert("iron_ingot".into(), 5);
    assert!(
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .is_none_or(|m| m.is_empty())
    );
    state
        .factories
        .get_mut(SMELTER_ID)
        .expect("smelter")
        .output_ledger = MaterialLedgerId::World;

    let mut spec = OutputContainerSpec::standard_smelter();
    spec.per_kind_capacity.insert("slag".into(), 5);
    state
        .set_factory_output_container_spec(SMELTER_ID, spec)
        .expect("set smelter spec");

    // Hold two batches of 3 slag each (2 settled + 3 + 3 > 5 together, 2 settled + 3 <= 5 for batch 1).
    for (job_id, ingots) in [(610, 4), (611, 6)] {
        state
            .hold_factory_output_in_buffer(
                job_id,
                SMELTER_ID,
                "recipe.smelter.iron_ingot",
                &MaterialLedgerId::World,
                vec![
                    MaterialStack::new("iron_ingot", ingots),
                    MaterialStack::new("slag", 3),
                ],
                "container_shrunk_mid_flight",
                35,
            )
            .expect("hold batch");
    }

    // Batch 610 (3 slag) fits into remaining capacity (5 - 2 = 3) even while batch 611 is also held!
    let (released_first, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("release first fitting batch");
    assert_eq!(released_first.len(), 1);
    assert_eq!(released_first[0].job_id, 610);
    // Legacy World balances (2 slag, 5 iron_ingot) were preserved and incremented to (5, 9)!
    assert_eq!(state.materials["slag"], 5);
    assert_eq!(state.materials["iron_ingot"], 9);
    assert_eq!(state.material_ledgers[&MaterialLedgerId::World]["slag"], 5);
    assert_eq!(
        state.material_ledgers[&MaterialLedgerId::World]["iron_ingot"],
        9
    );

    // Clear 3 slag via ClearByproductToSink, freeing capacity for the second held batch (611).
    state
        .execute_clear_byproduct_to_sink(
            612,
            OWNER,
            &ClearByproductToSinkRequestV1 {
                request_id: "req-clear-world-slag".into(),
                factory_id: SMELTER_ID.into(),
                kind: "slag".into(),
                amount: 3,
            },
            36,
        )
        .expect("clear 3 slag from World output ledger");
    let (released_second, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("release second held batch");
    assert_eq!(released_second.len(), 1);
    assert_eq!(released_second[0].job_id, 611);
    assert_eq!(state.materials["slag"], 5);
    assert_eq!(state.materials["iron_ingot"], 15);
}

#[test]
fn distinct_slot_limit_tracks_unlisted_settled_products_and_held_release_preserves_overflow() {
    let mut state = fixture_world_state();
    let assembler_ledger = MaterialLedgerId::site(SITE_ASSEMBLER);
    // Shared site ledger holds upstream feedstocks (copper_wire, polymer_resin) + 1 settled gear.
    state.material_ledgers.insert(
        assembler_ledger.clone(),
        BTreeMap::from([
            ("copper_wire".into(), 8),
            ("polymer_resin".into(), 4),
            ("gear".into(), 1),
        ]),
    );
    state
        .set_factory_output_container_spec(
            ASSEMBLER_ID,
            OutputContainerSpec {
                max_distinct_slots: 1,
                per_kind_capacity: BTreeMap::new(),
            },
        )
        .expect("configure 1-slot container without explicit per-kind limits");

    // Planning more gear fits in the single occupied gear slot, while control_chip exceeds max_distinct_slots=1.
    assert!(
        state
            .check_factory_output_container_capacity(
                ASSEMBLER_ID,
                &[MaterialStack::new("gear", 2)],
                &[],
            )
            .is_ok()
    );
    let slot_err = state
        .check_factory_output_container_capacity(
            ASSEMBLER_ID,
            &[MaterialStack::new("control_chip", 1)],
            &[],
        )
        .expect_err("settled gear must occupy the single distinct slot");
    assert!(slot_err.slot_limit_exceeded);
    assert_eq!(slot_err.blocking_kind, "control_chip");
    let view = state
        .project_factory_capability_backpressure_view(OWNER, ASSEMBLER_ID)
        .expect("assembler backpressure view");
    assert_eq!(view.distinct_slots_used, 1);
    assert!(view.is_backpressured);

    // Held output release must leave batch held rather than truncating if destination balance would overflow i64::MAX.
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    state.material_ledgers.insert(
        smelter_ledger.clone(),
        BTreeMap::from([("iron_ingot".into(), i64::MAX - 1)]),
    );
    state
        .hold_factory_output_in_buffer(
            701,
            SMELTER_ID,
            "recipe.smelter.iron_ingot",
            &smelter_ledger,
            vec![MaterialStack::new("iron_ingot", 3)],
            "overflow_guard_check",
            40,
        )
        .expect("hold batch");
    let (released, _) = state
        .release_held_factory_outputs_if_capacity_freed(SMELTER_ID)
        .expect("attempt release on near-max ledger");
    assert!(released.is_empty());
    assert_eq!(
        state.material_ledgers[&smelter_ledger]["iron_ingot"],
        i64::MAX - 1
    );
    assert_eq!(
        state
            .capability_backpressure_registry()
            .expect("registry")
            .buffer_held_outputs
            .len(),
        1
    );

    // Near-i64::MAX byproduct clearance computes exact ceiling Electricity without overflow or zero-cost bypass.
    state
        .material_ledgers
        .insert(smelter_ledger, BTreeMap::from([("slag".into(), i64::MAX)]));
    let max_quote = state.quote_clear_byproduct_to_sink(OWNER, SMELTER_ID, "slag", i64::MAX);
    assert!(max_quote.electricity_cost > 0);
    assert!(!max_quote.can_execute);
}

pub(super) fn assert_capability_backpressure_err<T, E: std::fmt::Debug>(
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
