//! Required-tier regression tests for recipe batch duration ladder `D = ceil(b / K)`,
//! 3-tier liquidity quotes (`Small | Balanced | FullLoad`), and progressive `durability_ppm`
//! thresholds (`Normal | MildDegradation | CriticalWear | Exhausted` + `MaintainFactory`).

use super::economy_factory_lifecycle::{install_factory_authority, register_builder};
use crate::gameplay_state::StarterOcClaimState;
use crate::{
    Action, AgentDelegationGrantV1, BatchPreset, DomainEvent, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryDurabilityTier, FactoryProfileV1, MaterialLedgerId,
    RejectReason, Snapshot, World, WorldEventBody, builtin_factory_spec, builtin_recipe_plan,
};
use oasis7_agent_api::RecipeProfileV1;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::{
    BATCH_LADDER_ACTIVE_TAG, is_factory_durability_exhausted_rejection,
};

const STARTER_AGENT: &str = "starter-agent-0";
const SMELTER_ID: &str = "factory.smelter.mk1";
const ASSEMBLER_ID: &str = "factory.assembler.mk1";
const SMELTER_SITE: &str = "site-smelter";
const IRON_INGOT_RECIPE: &str = "recipe.smelter.iron_ingot";

fn starter_smelter_world(electricity_after_build: i64, slots: u16) -> World {
    let mut world = World::new();
    register_builder(&mut world, STARTER_AGENT);

    let mut spec = builtin_factory_spec(SMELTER_ID, SMELTER_ID).expect("builtin smelter spec");
    spec.recipe_slots = slots;
    spec.maintenance_per_tick = 0;

    // Install Assembler MK1 construction power profile without altering STARTER_AGENT's site location.
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: ASSEMBLER_ID.to_string(),
            factory_kind: ASSEMBLER_ID.to_string(),
            source_module_id: None,
            electricity_amount: 10,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .expect("install assembler construction power profile");

    install_factory_authority(&mut world, STARTER_AGENT, SMELTER_SITE, SMELTER_ID, 10);
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .expect("upsert smelter factory profile");

    let agent_ledger = MaterialLedgerId::agent(STARTER_AGENT);
    for cost in &spec.build_cost {
        world
            .set_ledger_material_balance(agent_ledger.clone(), &cost.kind, cost.amount)
            .expect("seed smelter build materials");
    }
    world
        .set_agent_resource_balance(STARTER_AGENT, ResourceKind::Electricity, 10)
        .expect("seed smelter build electricity");

    world.submit_action(Action::BuildFactory {
        builder_agent_id: STARTER_AGENT.to_string(),
        site_id: SMELTER_SITE.to_string(),
        spec,
    });
    for _ in 0..8 {
        if world.state.factories.contains_key(SMELTER_ID) {
            break;
        }
        world.step().expect("advance smelter build");
    }
    assert!(
        world.state.factories.contains_key(SMELTER_ID),
        "smelter factory must finish building within bounded ticks"
    );

    world
        .set_agent_resource_balance(
            STARTER_AGENT,
            ResourceKind::Electricity,
            electricity_after_build,
        )
        .expect("set post-build electricity");
    let site_ledger = MaterialLedgerId::site(SMELTER_SITE);
    world
        .set_ledger_material_balance(site_ledger.clone(), "iron_ore", 120)
        .expect("seed site iron_ore");
    world
        .set_ledger_material_balance(site_ledger, "carbon_fuel", 40)
        .expect("seed site carbon_fuel");
    world
}

fn install_recipe_delegation(world: &mut World, limit_units: u64) {
    world.state.starter_oc_claims.insert(
        STARTER_AGENT.to_string(),
        StarterOcClaimState {
            agent_id: STARTER_AGENT.to_string(),
            player_id: "player-starter".to_string(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    world
        .bind_cognition_runtime("world-p0-2", "main", 0, None, "pending", 0)
        .expect("bind cognition runtime");
    world
        .install_agent_delegation_grant(AgentDelegationGrantV1 {
            grant_id: "grant-smelter-recipe".to_string(),
            source_id: format!("starter_claim:{STARTER_AGENT}:0"),
            issuer_id: "player-starter".to_string(),
            owner_id: "player-starter".to_string(),
            organization_id: None,
            agent_id: STARTER_AGENT.to_string(),
            object_id: SMELTER_ID.to_string(),
            action_kinds: vec!["ScheduleRecipe".to_string()],
            revision: 1,
            period_id: "p0".to_string(),
            valid_from_tick: 0,
            valid_until_tick: 1_000,
            limit_units,
            resource_kind: "electricity".to_string(),
            revoked: false,
        })
        .expect("install delegation grant");
}

#[cfg(not(any(feature = "wasmtime", feature = "readonly-quote-wasm")))]
#[test]
fn unavailable_quote_engine_is_not_an_absent_preset() {
    let world = starter_smelter_world(106, 2);
    let snapshot = world.snapshot();
    let result = world.optional_recipe_liquidity_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE);
    assert!(matches!(
        result,
        Err(crate::WorldError::DistributedValidationFailed { reason })
            if reason == "recipe_quote_decision_unavailable"
    ));
    assert_eq!(world.snapshot(), snapshot);
}

#[cfg(any(feature = "wasmtime", feature = "readonly-quote-wasm"))]
#[test]
fn starter_three_tier_liquidity_quote_is_read_only_and_matches_frozen_execution_1_to_1() {
    // Tight 106 Electricity liquidity dilemma: FullLoad (96E) leaves 10E (enough for
    // Assembler build=10E, NOT enough for build+transfer=14E), while Small (16E -> 90E)
    // and Balanced (48E -> 58E) keep downstream build+transfer unlocked.
    let base_world = starter_smelter_world(106, 2);
    let snapshot_before = base_world.snapshot();
    let liquidity = base_world
        .builtin_recipe_liquidity_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE)
        .expect("3-tier liquidity quote without delegation grant");
    assert_eq!(base_world.snapshot(), snapshot_before);
    assert_eq!(liquidity.throughput_quantum_k, 2);
    assert_eq!(liquidity.durability_ppm, 1_000_000);
    assert_eq!(liquidity.durability_tier, FactoryDurabilityTier::Normal);
    assert_eq!(liquidity.effective_concurrent_job_slots, 2);

    let small = liquidity.preset(BatchPreset::Small);
    assert_eq!(small.batches, 2);
    assert_eq!(small.effective_duration_ticks, 1);
    assert_eq!(small.base_electricity_cost, 16);
    assert_eq!(small.durability_power_surcharge, 0);
    assert_eq!(small.total_electricity_cost, 16);
    assert_eq!(small.electricity_after, Some(90));
    assert!(small.downstream_affordability.can_afford_next_factory_build);
    assert!(small.downstream_affordability.can_afford_build_and_transfer);
    assert!(small.rejection.is_none());

    let balanced = liquidity.preset(BatchPreset::Balanced);
    assert_eq!(balanced.batches, 6);
    assert_eq!(balanced.effective_duration_ticks, 3);
    assert_eq!(balanced.total_electricity_cost, 48);
    assert_eq!(balanced.electricity_after, Some(58));
    assert!(
        balanced
            .downstream_affordability
            .can_afford_build_and_transfer
    );
    assert!(balanced.rejection.is_none());

    let full_load = liquidity.preset(BatchPreset::FullLoad);
    assert_eq!(full_load.batches, 12);
    assert_eq!(full_load.effective_duration_ticks, 6);
    assert_eq!(full_load.total_electricity_cost, 96);
    assert_eq!(full_load.electricity_after, Some(10));
    assert!(
        full_load
            .downstream_affordability
            .can_afford_next_factory_build
    );
    assert!(
        !full_load
            .downstream_affordability
            .can_afford_build_and_transfer
    );

    // Verify 1-to-1 parity between delegated preset quotes and live frozen execution
    // across starter 132 Electricity (122 remaining after 10E smelter build).
    let base_exec_world = starter_smelter_world(122, 2);
    let mut delegated_world = base_exec_world.clone();
    install_recipe_delegation(&mut delegated_world, 200);
    for (preset, expected_batches, expected_duration, expected_power, expected_ingots) in [
        (BatchPreset::Small, 2_u32, 1_u32, 16_i64, 6_i64),
        (BatchPreset::Balanced, 6_u32, 3_u32, 48_i64, 18_i64),
        (BatchPreset::FullLoad, 12_u32, 6_u32, 96_i64, 36_i64),
    ] {
        let mut exec_world = base_exec_world.clone();

        let preset_quote = delegated_world
            .builtin_recipe_quote_for_preset(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, preset)
            .expect("preset quote with delegation");
        let preview = preset_quote.preview.as_ref().expect("admitted preview");
        assert_eq!(preview.duration_ticks, expected_duration);
        assert_eq!(preview.power_required, expected_power);
        assert_eq!(preset_quote.authorization.cost_units, expected_power as u64);

        let action_id = exec_world.submit_action(preset_quote.action.clone());
        let expected_start_tick = exec_world.state.time + 1;
        exec_world.step().expect("start preset recipe");

        let started_job = exec_world
            .state
            .pending_recipe_jobs
            .get(&action_id)
            .expect("pending job frozen");
        assert_eq!(started_job.accepted_batches, expected_batches);
        assert_eq!(started_job.duration_ticks, expected_duration);
        assert_eq!(started_job.power_required, expected_power);
        assert_eq!(
            started_job.ready_at,
            expected_start_tick + u64::from(expected_duration)
        );
        assert_eq!(
            exec_world
                .agent_resource_balance(STARTER_AGENT, ResourceKind::Electricity)
                .ok(),
            preset_quote.electricity_after
        );

        for offset in 1..expected_duration {
            exec_world.step().expect("advance in-flight batch tick");
            assert!(
                exec_world
                    .state
                    .pending_recipe_jobs
                    .contains_key(&action_id),
                "preset {preset:?} must remain pending at offset {offset}/{expected_duration}"
            );
        }
        exec_world.step().expect("settle due recipe");
        assert!(
            !exec_world
                .state
                .pending_recipe_jobs
                .contains_key(&action_id)
        );
        assert_eq!(
            exec_world.ledger_material_balance(&MaterialLedgerId::site(SMELTER_SITE), "iron_ingot"),
            expected_ingots
        );
    }

    // Verify partial delegation budget (`limit_units = 60`): Small (16) and Balanced (48)
    // carry valid delegation quotes while FullLoad (96) reports delegation denial cleanly.
    let mut partial_grant_world = starter_smelter_world(122, 2);
    install_recipe_delegation(&mut partial_grant_world, 60);
    let partial_liquidity = partial_grant_world
        .builtin_recipe_liquidity_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE)
        .expect("partial budget liquidity quote");
    assert!(partial_liquidity.preset(BatchPreset::Small).quote.is_some());
    assert!(
        partial_liquidity
            .preset(BatchPreset::Balanced)
            .quote
            .is_some()
    );
    assert!(
        partial_liquidity
            .preset(BatchPreset::FullLoad)
            .quote
            .is_none()
    );
    assert!(
        partial_liquidity
            .preset(BatchPreset::FullLoad)
            .rejection
            .is_some()
    );
}

#[cfg(any(feature = "wasmtime", feature = "readonly-quote-wasm"))]
#[test]
fn downstream_quote_uses_the_snapshot_profile_across_presets() {
    let mut world = starter_smelter_world(108, 2);
    let quote = |w: &World| {
        let snapshot = w.snapshot();
        let result = w
            .optional_recipe_liquidity_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE)
            .unwrap()
            .unwrap();
        assert_eq!(w.snapshot(), snapshot);
        result
    };
    let initial = quote(&world);
    for (preset, after, both) in [
        (BatchPreset::Small, 92, true),
        (BatchPreset::Balanced, 60, true),
        (BatchPreset::FullLoad, 12, false),
    ] {
        let row = initial.preset(preset);
        let decision = row.downstream_affordability;
        assert_eq!(row.electricity_after, Some(after));
        assert_eq!(decision.next_factory_build_electricity_cost, 10);
        assert_eq!(decision.followup_transfer_reserve_electricity, 4);
        assert!(decision.can_afford_next_factory_build);
        assert!(decision.can_afford_followup_transfer);
        assert_eq!(decision.can_afford_build_and_transfer, both);
    }
    let full = |w: &World| quote(w).preset(BatchPreset::FullLoad).downstream_affordability;
    for (active, cost, expected) in [
        (true, 8, 8),
        (false, 8, 10),
        (true, -1, 10),
        (true, i64::MAX, i64::MAX),
    ] {
        let row = world
            .state
            .factory_construction_power_profiles
            .get_mut(ASSEMBLER_ID)
            .unwrap();
        row.active = active;
        row.electricity_amount = cost;
        let reply = full(&world);
        assert_eq!(reply.next_factory_build_electricity_cost, expected);
        assert_eq!(reply.can_afford_build_and_transfer, expected == 8);
    }
    world
        .state
        .factory_construction_power_profiles
        .remove(ASSEMBLER_ID);
    assert_eq!(full(&world).next_factory_build_electricity_cost, 10);
    install_recipe_delegation(&mut world, 60);
    let denied = full(&world);
    assert!(!denied.can_afford_next_factory_build);
    assert!(!denied.can_afford_followup_transfer);
    assert!(!denied.can_afford_build_and_transfer);
}

#[test]
fn durability_thresholds_enforce_surcharge_slot_clamp_exhaustion_and_maintenance_recovery() {
    let mut world = starter_smelter_world(200, 2);
    world.state.recipe_profiles.insert(
        IRON_INGOT_RECIPE.to_string(),
        RecipeProfileV1 {
            recipe_id: IRON_INGOT_RECIPE.to_string(),
            substitution_rules: Vec::new(),
            bottleneck_tags: vec![BATCH_LADDER_ACTIVE_TAG.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: Vec::new(),
        },
    );

    // 1. Boundary 500_000 (Normal: 0 surcharge) vs 499_999 (MildDegradation: +25% ceiling).
    //    Also verify legacy `builtin_recipe_quote` ALWAYS satisfies `validate_selection`
    //    even under active `BATCH_LADDER_ACTIVE_TAG` and degraded durability!
    {
        let mut delegated = world.clone();
        install_recipe_delegation(&mut delegated, 500);
        delegated
            .state
            .factories
            .get_mut(SMELTER_ID)
            .unwrap()
            .durability_ppm = 500_000;
        let q_legacy_normal = delegated
            .builtin_recipe_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 6)
            .expect("legacy quote at 500_000 ppm with batch ladder");
        assert_eq!(
            q_legacy_normal.validate_selection(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 6),
            Ok(())
        );
        assert_eq!(q_legacy_normal.preview.as_ref().unwrap().duration_ticks, 3);
        assert_eq!(q_legacy_normal.preview.as_ref().unwrap().power_required, 48);

        let q_paced_normal = delegated
            .builtin_paced_recipe_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 1)
            .expect("paced quote at 500_000 ppm");
        assert_eq!(q_paced_normal.preview.as_ref().unwrap().power_required, 8);

        delegated
            .state
            .factories
            .get_mut(SMELTER_ID)
            .unwrap()
            .durability_ppm = 499_999;
        let q_paced_mild = delegated
            .builtin_paced_recipe_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 1)
            .expect("paced quote at 499_999 ppm");
        assert_eq!(q_paced_mild.preview.as_ref().unwrap().power_required, 10);

        // Legacy v1 `builtin_recipe_quote` returns a clean domain rejection that satisfies
        // `validate_selection` instead of breaking `TaskRecipeQuoteV1::validate_against`.
        let q_legacy_mild = delegated
            .builtin_recipe_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 1)
            .expect("legacy v1 quote at 499_999 ppm");
        assert_eq!(
            q_legacy_mild.validate_selection(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 1),
            Ok(())
        );
        assert!(q_legacy_mild.rejection.is_some());
    }

    // 2. Boundary 200_000 (2 concurrent slots) vs 199_999 (CriticalWear: clamped to 1 slot).
    world
        .state
        .factories
        .get_mut(SMELTER_ID)
        .unwrap()
        .durability_ppm = 200_000;
    let mut mild_two_slots = world.clone();
    let plan_b4 = builtin_recipe_plan(IRON_INGOT_RECIPE, 4).unwrap();
    mild_two_slots.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: plan_b4.clone(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    mild_two_slots.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: plan_b4.clone(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    mild_two_slots
        .step()
        .expect("2 concurrent slots allowed at 200_000 ppm");
    assert_eq!(mild_two_slots.state.pending_recipe_jobs.len(), 2);

    // At 199_999 ppm, 1st job starts (with surcharged power 40 and duration ceil(4/2)=2),
    // while 2nd concurrent job rejects with FactoryBusy { active_jobs: 1, recipe_slots: 1 }!
    world
        .state
        .factories
        .get_mut(SMELTER_ID)
        .unwrap()
        .durability_ppm = 199_999;
    let first_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: plan_b4.clone(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    let second_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: plan_b4,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("step critical wear slot clamp");
    assert_eq!(world.state.pending_recipe_jobs.len(), 1);
    assert_eq!(
        world.state.pending_recipe_jobs[&first_id].power_required,
        40
    );
    assert_eq!(world.state.pending_recipe_jobs[&first_id].duration_ticks, 2);
    assert!(world.journal().events.iter().any(|ev| {
        matches!(
            &ev.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected {
                action_id,
                reason: RejectReason::FactoryBusy {
                    factory_id,
                    active_jobs: 1,
                    recipe_slots: 1,
                },
            }) if *action_id == second_id && factory_id == SMELTER_ID
        )
    }));
    world.step().expect("tick 1 of job");
    world.step().expect("settle job");
    assert!(world.state.pending_recipe_jobs.is_empty());

    // 3. Boundary 0 ppm: FactoryDurabilityExhausted before any material or power sink!
    world
        .state
        .factories
        .get_mut(SMELTER_ID)
        .unwrap()
        .durability_ppm = 0;
    {
        let mut delegated_zero = world.clone();
        install_recipe_delegation(&mut delegated_zero, 500);
        let q_exhausted = delegated_zero
            .builtin_recipe_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 2)
            .expect("quote at 0 ppm");
        assert_eq!(
            q_exhausted.validate_selection(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE, 2),
            Ok(())
        );
        assert_eq!(
            q_exhausted
                .rejection
                .as_ref()
                .and_then(is_factory_durability_exhausted_rejection),
            Some(SMELTER_ID)
        );
    }
    let ore_before =
        world.ledger_material_balance(&MaterialLedgerId::site(SMELTER_SITE), "iron_ore");
    let power_before = world
        .agent_resource_balance(STARTER_AGENT, ResourceKind::Electricity)
        .unwrap();
    let rejected_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: builtin_recipe_plan(IRON_INGOT_RECIPE, 2).unwrap(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("step exhausted rejection");
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site(SMELTER_SITE), "iron_ore"),
        ore_before
    );
    assert_eq!(
        world
            .agent_resource_balance(STARTER_AGENT, ResourceKind::Electricity)
            .unwrap(),
        power_before
    );
    assert!(world.journal().events.iter().any(|ev| {
        matches!(
            &ev.body,
            WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason })
                if *action_id == rejected_id
                    && is_factory_durability_exhausted_rejection(reason) == Some(SMELTER_ID)
        )
    }));

    // 4. MaintainFactory recovery ladder (25_000 ppm per hardware_part):
    //    - 1 part: 0 -> 25_000 ppm (CriticalWear: unblocks 1 slot with +25% surcharge)
    //    - +7 parts: 25_000 -> 200_000 ppm (MildDegradation: restores 2nd slot, keeps surcharge)
    //    - +12 parts: 200_000 -> 500_000 ppm (Normal: clears power surcharge to 0)
    world
        .set_ledger_material_balance(MaterialLedgerId::site(SMELTER_SITE), "hardware_part", 25)
        .expect("seed hardware_part");

    world.submit_action(Action::MaintainFactory {
        operator_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        parts: 1,
    });
    world.step().expect("maintain 0 -> 25_000 ppm");
    assert_eq!(world.state.factories[SMELTER_ID].durability_ppm, 25_000);
    let check_quote = |w: &World, tier, slots, surcharge| {
        let result = w.builtin_recipe_liquidity_quote(STARTER_AGENT, SMELTER_ID, IRON_INGOT_RECIPE);
        if cfg!(any(feature = "wasmtime", feature = "readonly-quote-wasm")) {
            let quote = result.unwrap();
            assert_eq!(quote.durability_tier, tier);
            assert_eq!(quote.effective_concurrent_job_slots, slots);
            let small = quote.preset(BatchPreset::Small);
            assert!(small.rejection.is_none());
            assert_eq!(small.durability_power_surcharge, surcharge);
        } else {
            assert!(result.is_err());
        }
    };
    check_quote(&world, FactoryDurabilityTier::CriticalWear, 1, 4);

    world.submit_action(Action::MaintainFactory {
        operator_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        parts: 7,
    });
    world.step().expect("maintain 25_000 -> 200_000 ppm");
    assert_eq!(world.state.factories[SMELTER_ID].durability_ppm, 200_000);
    check_quote(&world, FactoryDurabilityTier::MildDegradation, 2, 4);

    world.submit_action(Action::MaintainFactory {
        operator_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        parts: 12,
    });
    world.step().expect("maintain 200_000 -> 500_000 ppm");
    assert_eq!(world.state.factories[SMELTER_ID].durability_ppm, 500_000);
    check_quote(&world, FactoryDurabilityTier::Normal, 2, 0);
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_essential_recipe_stays_exempt_from_personal_power_surcharge_on_degraded_factory() {
    let (mut world, action) = crate::world_rules::essential_recipe_fixture();
    world
        .state
        .factories
        .get_mut("assembly")
        .expect("assembly factory")
        .durability_ppm = 350_000;
    let action_id = world.submit_action(action);
    world
        .step()
        .expect("essential recipe on degraded factory must not fail emergency settlement");
    assert!(
        world.state.pending_recipe_jobs.contains_key(&action_id),
        "degraded factory essential recipe must commit RecipeStarted without essential_recipe_plan_mismatch"
    );
}

#[test]
fn historical_inflight_recipe_job_preserves_frozen_ready_at_across_snapshot_and_rule_change() {
    let mut world = starter_smelter_world(200, 2);
    // Start a legacy 12-batch unpaced job (`duration_ticks = 2`, `power_required = 96`).
    let mut legacy_plan = builtin_recipe_plan(IRON_INGOT_RECIPE, 12).unwrap();
    legacy_plan.duration_ticks = 2;
    let job_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: STARTER_AGENT.to_string(),
        factory_id: SMELTER_ID.to_string(),
        recipe_id: IRON_INGOT_RECIPE.to_string(),
        plan: legacy_plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    let expected_ready_at = world.state.time + 1 + 2;
    world.step().expect("start legacy in-flight job");
    assert_eq!(
        world.state.pending_recipe_jobs[&job_id].ready_at,
        expected_ready_at
    );
    assert_eq!(world.state.pending_recipe_jobs[&job_id].power_required, 96);

    // Round-trip through Snapshot + Journal, then activate batch ladder (which would yield D=6)
    // and degrade durability to 100_000 ppm: the already-committed job must still settle at
    // its frozen `expected_ready_at` without retroactive penalty!
    let snap: Snapshot = world.snapshot();
    let journal = world.journal().clone();
    let mut restored = World::from_snapshot(snap, journal).expect("restore snapshot");
    restored.state.recipe_profiles.insert(
        IRON_INGOT_RECIPE.to_string(),
        RecipeProfileV1 {
            recipe_id: IRON_INGOT_RECIPE.to_string(),
            substitution_rules: Vec::new(),
            bottleneck_tags: vec![BATCH_LADDER_ACTIVE_TAG.to_string()],
            stage_gate: "bootstrap".to_string(),
            preferred_factory_tags: Vec::new(),
        },
    );
    restored
        .state
        .factories
        .get_mut(SMELTER_ID)
        .unwrap()
        .durability_ppm = 100_000;

    restored.step().expect("advance 1st remaining tick");
    assert!(restored.state.pending_recipe_jobs.contains_key(&job_id));
    restored.step().expect("settle at original frozen ready_at");
    assert!(!restored.state.pending_recipe_jobs.contains_key(&job_id));
    assert_eq!(
        restored.ledger_material_balance(&MaterialLedgerId::site(SMELTER_SITE), "iron_ingot"),
        36
    );
}
