//! End-to-end post-first-product mining & power generation self-sustaining loop,
//! 3-domain energy isolation, depletion stall/rejection, and snapshot/replay tests.

use super::pos;
use crate::gameplay_state::StarterOcClaimState;
use crate::{
    Action, ActionId, AgentDelegationGrantV1, AgentLocationAuthorityV1, BatchPreset, CausedBy,
    DomainEvent, FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
    FactorySiteAuthorityV1, HandoffMode, LocationAnchorV1, MaterialLedgerId, RejectReason, World,
    WorldEventBody, builtin_or_progression_factory_spec, builtin_or_progression_recipe_plan,
    default_progression_construction_power_profiles, default_progression_factory_profiles,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::{
    DEFAULT_SITE_MINER_MK1, DEFAULT_SITE_RADIATION_POWER_MK1, DEFAULT_SITE_THERMAL_POWER_MK1,
    FACTORY_KIND_MINER_MK1, FACTORY_KIND_RADIATION_POWER_MK1, FACTORY_KIND_THERMAL_POWER_MK1,
    MATERIAL_FRAGMENT_CARBON_VEIN, MATERIAL_FRAGMENT_IRON_VEIN, RECIPE_MINER_EXTRACT_CARBON_FUEL,
    RECIPE_MINER_EXTRACT_IRON_ORE,
};

const STARTER_INDUSTRIAL_ELECTRICITY: i64 = 10 + (12 * 8) + 10 + (4 * 4);

const OPERATOR: &str = "operator";
const LOC_STARTER: &str = "loc-starter";
const SITE_SMELTER: &str = "site-smelter";
const SITE_ASSEMBLER: &str = "site-assembler";
const M1_STORAGE_KEY: &str = "m1.power.storage";
const M1_STORAGE_SENTINEL: &[u8] = b"m1-storage-immutable-v1";

fn bootstrap_starter_and_progression_world() -> World {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: OPERATOR.to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register operator");

    let mut state = world.state().clone();
    state.starter_oc_claims.insert(
        OPERATOR.to_string(),
        StarterOcClaimState {
            agent_id: OPERATOR.to_string(),
            player_id: "player-operator".to_string(),
            public_key: None,
            amount: 1,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        },
    );
    state
        .module_states
        .insert(M1_STORAGE_KEY.to_string(), M1_STORAGE_SENTINEL.to_vec());
    let mut world = World::new_with_state(state);
    world
        .bind_cognition_runtime("world-p1-1-loop", "main", 0, None, "pending", 0)
        .expect("bind cognition runtime");

    for profile in crate::world::bootstrap_economy::m4_default_material_profiles() {
        world
            .upsert_material_profile(profile)
            .expect("upsert default material profile");
    }
    for profile in crate::world::bootstrap_economy::m4_default_recipe_profiles() {
        world
            .upsert_recipe_profile(profile)
            .expect("upsert default recipe profile");
    }

    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: LOC_STARTER.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .expect("install starter location anchor");
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: OPERATOR.to_string(),
            location_id: LOC_STARTER.to_string(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        })
        .expect("install operator location authority");

    for site_id in [
        SITE_SMELTER,
        SITE_ASSEMBLER,
        DEFAULT_SITE_MINER_MK1,
        DEFAULT_SITE_RADIATION_POWER_MK1,
        DEFAULT_SITE_THERMAL_POWER_MK1,
    ] {
        world
            .set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: site_id.to_string(),
                location_id: LOC_STARTER.to_string(),
                owner_agent_id: OPERATOR.to_string(),
                authorized_agent_ids: Vec::new(),
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            })
            .expect("install site authority");
    }

    for (factory_id, tier, tags) in [
        (
            "factory.smelter.mk1",
            2,
            vec!["smelter".to_string(), "thermal".to_string()],
        ),
        (
            "factory.assembler.mk1",
            3,
            vec!["assembler".to_string(), "precision".to_string()],
        ),
    ] {
        world
            .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
                factory_id: factory_id.to_string(),
                factory_kind: factory_id.to_string(),
                source_module_id: None,
                electricity_amount: 10,
                mode: FactoryConstructionPowerMode::StartOnlySink,
                authority_revision: 1,
                active: true,
            })
            .expect("install starter construction power profile");
        world
            .upsert_factory_profile(FactoryProfileV1 {
                factory_id: factory_id.to_string(),
                tier,
                recipe_slots: 2,
                tags,
            })
            .expect("install starter factory profile");
    }

    for power_profile in default_progression_construction_power_profiles() {
        world
            .set_factory_construction_power_profile(power_profile)
            .expect("install progression construction power profile");
    }
    for factory_profile in default_progression_factory_profiles() {
        world
            .upsert_factory_profile(factory_profile)
            .expect("install progression factory profile");
    }

    world
        .set_agent_resource_balance(
            OPERATOR,
            ResourceKind::Electricity,
            STARTER_INDUSTRIAL_ELECTRICITY,
        )
        .expect("seed 132 starter Electricity");

    // Seed starter kit materials for Smelter + Assembler construction (iron_ingot earned via smelting).
    let operator_ledger = MaterialLedgerId::agent(OPERATOR);
    for (material, amount) in [
        ("structural_frame", 20),
        ("heat_coil", 4),
        ("refractory_brick", 6),
        ("copper_wire", 8),
    ] {
        world
            .set_ledger_material_balance(operator_ledger.clone(), material, amount)
            .expect("seed starter construction material");
    }
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    world
        .set_ledger_material_balance(smelter_ledger.clone(), "iron_ore", 48)
        .expect("seed starter smelter iron_ore");
    world
        .set_ledger_material_balance(smelter_ledger, "carbon_fuel", 12)
        .expect("seed starter smelter carbon_fuel");

    // Finite site-fragment vein deposits on site-miner (exact bounded budget to verify extraction & depletion).
    let miner_ledger = MaterialLedgerId::site(DEFAULT_SITE_MINER_MK1);
    world
        .set_ledger_material_balance(miner_ledger.clone(), MATERIAL_FRAGMENT_IRON_VEIN, 8)
        .expect("seed finite iron vein");
    world
        .set_ledger_material_balance(miner_ledger, MATERIAL_FRAGMENT_CARBON_VEIN, 3)
        .expect("seed finite carbon vein");

    world
}

fn owner_electricity(world: &World) -> i64 {
    world.state().agents[OPERATOR]
        .state
        .resources
        .get(ResourceKind::Electricity)
}

fn assert_three_domain_energy_invariants(world: &World) {
    assert_eq!(
        world.resource_balance(ResourceKind::Electricity),
        0,
        "world/location electricity pool must remain 0"
    );
    assert_eq!(
        world
            .state()
            .module_states
            .get(M1_STORAGE_KEY)
            .map(Vec::as_slice),
        Some(M1_STORAGE_SENTINEL),
        "M1 storage module state must never implicitly change during M4 power plant settlement"
    );
}

fn action_rejected_since(
    world: &World,
    journal_offset: usize,
    action_id: ActionId,
) -> Option<RejectReason> {
    world.journal().events[journal_offset..]
        .iter()
        .find_map(|event| {
            if event.caused_by != Some(CausedBy::Action(action_id)) {
                return None;
            }
            match &event.body {
                WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                    Some(reason.clone())
                }
                _ => None,
            }
        })
}

fn colocated_transfer(
    world: &mut World,
    from: &MaterialLedgerId,
    to: &MaterialLedgerId,
    kind: &str,
    amount: i64,
) {
    let quote = world
        .logistics_transfer_quote(OPERATOR, from, to, kind, amount, 0, None)
        .expect("colocated handoff quote");
    assert!(
        quote.submission_feasible,
        "expected feasible direct handoff quote: {quote:?}"
    );
    assert_eq!(quote.handoff_mode(), HandoffMode::DirectColocated);
    let action_id = world.submit_action(Action::TransferMaterial {
        requester_agent_id: OPERATOR.to_string(),
        from_ledger: from.clone(),
        to_ledger: to.clone(),
        kind: kind.to_string(),
        amount,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let offset = world.journal().events.len();
    world.step().expect("step colocated transfer");
    assert_eq!(
        action_rejected_since(world, offset, action_id),
        None,
        "colocated transfer unexpectedly rejected"
    );
}

fn run_recipe_to_completion(world: &mut World, factory_id: &str, recipe_id: &str, batches: u32) {
    let plan = builtin_or_progression_recipe_plan(recipe_id, batches).expect("recipe plan");
    let action_id = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    let offset = world.journal().events.len();
    world.step().expect("start recipe");
    assert_eq!(
        action_rejected_since(world, offset, action_id),
        None,
        "recipe {recipe_id} unexpectedly rejected"
    );
    let mut guard = 0;
    while !world.state().pending_recipe_jobs.is_empty() {
        world.step().expect("complete recipe duration");
        guard += 1;
        assert!(guard <= 16, "recipe did not complete within 16 ticks");
    }
}

#[test]
fn starter_132_electricity_depletion_to_mining_power_self_sustaining_loop_and_snapshot_replay() {
    let mut world = bootstrap_starter_and_progression_world();
    let operator_ledger = MaterialLedgerId::agent(OPERATOR);
    let smelter_ledger = MaterialLedgerId::site(SITE_SMELTER);
    let assembler_ledger = MaterialLedgerId::site(SITE_ASSEMBLER);
    let miner_ledger = MaterialLedgerId::site(DEFAULT_SITE_MINER_MK1);
    let thermal_ledger = MaterialLedgerId::site(DEFAULT_SITE_THERMAL_POWER_MK1);

    assert_eq!(owner_electricity(&world), 132);
    assert_three_domain_energy_invariants(&world);

    // 1. Pre-first-product gating: Miner & PowerPlant quotes and builds are blocked,
    //    preserving the 0-10 minute first-product milestone without injecting power prerequisites.
    world
        .set_ledger_material_balance(operator_ledger.clone(), "iron_ingot", 8)
        .expect("temporarily seed iron_ingot to test pre-first-product gate");
    let pre_unlock_quote = world
        .builtin_factory_quote(
            OPERATOR,
            DEFAULT_SITE_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
        )
        .expect("quote radiation power before first product");
    assert!(pre_unlock_quote.preview.is_none());
    assert!(matches!(
        pre_unlock_quote.rejection,
        Some(RejectReason::RuleDenied { ref notes })
            if notes.iter().any(|n| n.contains("post-first-product progression facility"))
    ));

    let pre_offset = world.journal().events.len();
    let denied_rad = world.submit_action(Action::BuildFactory {
        builder_agent_id: OPERATOR.to_string(),
        site_id: DEFAULT_SITE_RADIATION_POWER_MK1.to_string(),
        spec: builtin_or_progression_factory_spec(
            FACTORY_KIND_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
        )
        .unwrap(),
    });
    let denied_miner = world.submit_action(Action::BuildFactory {
        builder_agent_id: OPERATOR.to_string(),
        site_id: DEFAULT_SITE_MINER_MK1.to_string(),
        spec: builtin_or_progression_factory_spec(FACTORY_KIND_MINER_MK1, FACTORY_KIND_MINER_MK1)
            .unwrap(),
    });
    world.step().expect("step pre-first-product denials");
    assert!(matches!(
        action_rejected_since(&world, pre_offset, denied_rad),
        Some(RejectReason::RuleDenied { .. })
    ));
    assert!(matches!(
        action_rejected_since(&world, pre_offset, denied_miner),
        Some(RejectReason::RuleDenied { .. })
    ));
    assert_eq!(owner_electricity(&world), 132);
    world
        .set_ledger_material_balance(operator_ledger.clone(), "iron_ingot", 0)
        .expect("clear temporary iron_ingot");

    // 2. Deplete exact 132 starter Electricity across Smelter + 12 iron_ingot batches + Assembler + 4 gear batches.
    //    10 (Smelter) + 96 (12 iron_ingot batches) + 10 (Assembler) + 16 (4 gear batches) = 132 -> 0 Electricity!
    world.submit_action(Action::BuildFactory {
        builder_agent_id: OPERATOR.to_string(),
        site_id: SITE_SMELTER.to_string(),
        spec: builtin_or_progression_factory_spec("factory.smelter.mk1", "factory.smelter.mk1")
            .unwrap(),
    });
    world.step().expect("start smelter build (-10 Electricity)");
    world.step().expect("complete smelter build");
    assert_eq!(owner_electricity(&world), 122);

    for _ in 0..3 {
        run_recipe_to_completion(
            &mut world,
            "factory.smelter.mk1",
            "recipe.smelter.iron_ingot",
            4,
        );
    }
    assert!(world.state().starter_first_product_settled());
    assert_eq!(owner_electricity(&world), 26);
    assert_eq!(
        world.ledger_material_balance(&smelter_ledger, "iron_ingot"),
        36
    );
    assert_eq!(
        world.ledger_material_balance(&smelter_ledger, "iron_ore"),
        0
    );
    assert_eq!(
        world.ledger_material_balance(&smelter_ledger, "carbon_fuel"),
        0
    );

    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &operator_ledger,
        "iron_ingot",
        10,
    );
    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &assembler_ledger,
        "iron_ingot",
        8,
    );

    world.submit_action(Action::BuildFactory {
        builder_agent_id: OPERATOR.to_string(),
        site_id: SITE_ASSEMBLER.to_string(),
        spec: builtin_or_progression_factory_spec("factory.assembler.mk1", "factory.assembler.mk1")
            .unwrap(),
    });
    world
        .step()
        .expect("start assembler build (-10 Electricity)");
    world.step().expect("complete assembler build");
    assert_eq!(owner_electricity(&world), 16);

    run_recipe_to_completion(
        &mut world,
        "factory.assembler.mk1",
        "recipe.assembler.gear",
        4,
    );
    assert_eq!(
        owner_electricity(&world),
        0,
        "starter 132 Electricity must now be completely exhausted"
    );
    assert_eq!(world.ledger_material_balance(&assembler_ledger, "gear"), 4);
    assert_eq!(
        world.ledger_material_balance(&smelter_ledger, "iron_ingot"),
        18
    );

    // 3. Recovery from 0 Electricity via Radiation Power Plant MK1 (0 construction electricity, 6 iron_ingot).
    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &operator_ledger,
        "iron_ingot",
        18,
    );
    colocated_transfer(&mut world, &assembler_ledger, &operator_ledger, "gear", 4);

    let rad_quote = world
        .builtin_factory_quote(
            OPERATOR,
            DEFAULT_SITE_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
            FACTORY_KIND_RADIATION_POWER_MK1,
        )
        .expect("quote radiation power at 0 Electricity");
    assert!(rad_quote.rejection.is_none());
    assert_eq!(rad_quote.authorization.cost_units, 0);
    assert_eq!(rad_quote.electricity_before, 0);
    assert_eq!(rad_quote.electricity_after, Some(0));

    world.submit_action(rad_quote.action);
    world
        .step()
        .expect("start radiation power build at 0 Electricity");
    assert_eq!(owner_electricity(&world), 0);
    world
        .step()
        .expect("complete radiation power build (FactoryBuilt must NOT credit Electricity)");
    assert!(
        world
            .state()
            .factories
            .contains_key(FACTORY_KIND_RADIATION_POWER_MK1)
    );
    assert_eq!(
        owner_electricity(&world),
        0,
        "FactoryBuilt activation boundary must credit 0 Electricity"
    );

    // Periodic depreciation_tick boundary credits +12 Electricity/tick strictly to owner Electricity.
    world.step().expect("periodic power tick 1");
    assert_eq!(owner_electricity(&world), 12);
    assert_three_domain_energy_invariants(&world);

    // Capture mid-loop snapshot right after first periodic credit to test snapshot+journal replay (AC 3).
    let mid_snapshot = world.snapshot();

    world.step().expect("periodic power tick 2");
    assert_eq!(owner_electricity(&world), 24);
    assert_three_domain_energy_invariants(&world);

    // 4. Build Miner MK1 (-4 Electricity, -8 iron_ingot, leaving 4 iron_ingot on operator) and extract ore + carbon fuel.
    let miner_quote = world
        .builtin_factory_quote(
            OPERATOR,
            DEFAULT_SITE_MINER_MK1,
            FACTORY_KIND_MINER_MK1,
            FACTORY_KIND_MINER_MK1,
        )
        .expect("quote Miner MK1");
    assert!(miner_quote.rejection.is_none());
    assert_eq!(miner_quote.authorization.cost_units, 4);
    world.submit_action(miner_quote.action);
    world.step().expect("start Miner MK1 build (+12 - 4)");
    world.step().expect("complete Miner MK1 build (+12)");
    assert!(world.state().factories.contains_key(FACTORY_KIND_MINER_MK1));
    assert_eq!(owner_electricity(&world), 44);

    // Verify delegation grant authorization and 3-tier liquidity quotes on progression facilities/recipes.
    let mut delegated = world.clone();
    for (grant_id, object_id, action_kind) in [
        (
            "grant-miner-recipe",
            FACTORY_KIND_MINER_MK1,
            "ScheduleRecipe",
        ),
        (
            "grant-thermal-build",
            FACTORY_KIND_THERMAL_POWER_MK1,
            "BuildFactory",
        ),
    ] {
        delegated
            .install_agent_delegation_grant(AgentDelegationGrantV1 {
                grant_id: grant_id.to_string(),
                source_id: format!("starter_claim:{OPERATOR}:0"),
                issuer_id: "player-operator".to_string(),
                owner_id: "player-operator".to_string(),
                organization_id: None,
                agent_id: OPERATOR.to_string(),
                object_id: object_id.to_string(),
                action_kinds: vec![action_kind.to_string()],
                revision: 1,
                period_id: "period-1".to_string(),
                valid_from_tick: 0,
                valid_until_tick: 10_000,
                limit_units: 1_000,
                resource_kind: "electricity".to_string(),
                revoked: false,
            })
            .expect("install progression delegation grant");
    }
    let delegated_extract = delegated
        .builtin_recipe_quote(
            OPERATOR,
            FACTORY_KIND_MINER_MK1,
            RECIPE_MINER_EXTRACT_IRON_ORE,
            1,
        )
        .expect("delegated Miner MK1 recipe quote");
    assert!(delegated_extract.rejection.is_none());
    assert_eq!(
        delegated_extract.authorization.grant_id.as_deref(),
        Some("grant-miner-recipe")
    );
    let miner_liquidity = delegated
        .builtin_recipe_liquidity_quote(
            OPERATOR,
            FACTORY_KIND_MINER_MK1,
            RECIPE_MINER_EXTRACT_IRON_ORE,
        )
        .expect("Miner MK1 3-tier liquidity quote");
    assert_eq!(miner_liquidity.throughput_quantum_k, 2);
    assert_eq!(miner_liquidity.preset(BatchPreset::Small).batches, 1);
    assert!(
        miner_liquidity
            .preset(BatchPreset::Small)
            .rejection
            .is_none()
    );
    assert_eq!(miner_liquidity.preset(BatchPreset::Balanced).batches, 2);
    assert!(
        miner_liquidity
            .preset(BatchPreset::Balanced)
            .rejection
            .is_none()
    );

    let extract_quote = world
        .builtin_recipe_quote(
            OPERATOR,
            FACTORY_KIND_MINER_MK1,
            RECIPE_MINER_EXTRACT_IRON_ORE,
            1,
        )
        .expect("quote Miner MK1 iron ore extraction");
    assert!(extract_quote.rejection.is_none());
    assert_eq!(extract_quote.authorization.cost_units, 3);

    run_recipe_to_completion(
        &mut world,
        FACTORY_KIND_MINER_MK1,
        RECIPE_MINER_EXTRACT_IRON_ORE,
        1,
    );
    run_recipe_to_completion(
        &mut world,
        FACTORY_KIND_MINER_MK1,
        RECIPE_MINER_EXTRACT_CARBON_FUEL,
        1,
    );
    assert_eq!(world.ledger_material_balance(&miner_ledger, "iron_ore"), 8);
    assert_eq!(
        world.ledger_material_balance(&miner_ledger, "carbon_fuel"),
        6
    );
    assert_eq!(
        world.ledger_material_balance(&miner_ledger, MATERIAL_FRAGMENT_IRON_VEIN),
        4
    );
    assert_eq!(
        world.ledger_material_balance(&miner_ledger, MATERIAL_FRAGMENT_CARBON_VEIN),
        0
    );

    // 5. Round-1 post-depletion DirectColocated smelting + assembly -> replenishes iron_ingot & gear!
    colocated_transfer(&mut world, &miner_ledger, &smelter_ledger, "iron_ore", 8);
    colocated_transfer(&mut world, &miner_ledger, &smelter_ledger, "carbon_fuel", 2);
    run_recipe_to_completion(
        &mut world,
        "factory.smelter.mk1",
        "recipe.smelter.iron_ingot",
        2,
    );
    assert_eq!(
        world.ledger_material_balance(&smelter_ledger, "iron_ingot"),
        6
    );

    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &operator_ledger,
        "iron_ingot",
        4,
    );
    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &assembler_ledger,
        "iron_ingot",
        2,
    );
    run_recipe_to_completion(
        &mut world,
        "factory.assembler.mk1",
        "recipe.assembler.gear",
        1,
    );
    assert_eq!(world.ledger_material_balance(&assembler_ledger, "gear"), 1);

    // 6. Build Carbon Thermal Power Plant MK1 (-6 Electricity, -8 iron_ingot, -2 gear), fuel via DirectColocated,
    //    and verify +24/tick credit when fueled followed by deterministic 0-credit stall on fuel starvation!
    colocated_transfer(&mut world, &miner_ledger, &thermal_ledger, "carbon_fuel", 2);
    let thermal_quote = world
        .builtin_factory_quote(
            OPERATOR,
            DEFAULT_SITE_THERMAL_POWER_MK1,
            FACTORY_KIND_THERMAL_POWER_MK1,
            FACTORY_KIND_THERMAL_POWER_MK1,
        )
        .expect("quote Thermal Power Plant MK1");
    assert!(thermal_quote.rejection.is_none());
    assert_eq!(thermal_quote.authorization.cost_units, 6);
    world.submit_action(thermal_quote.action);
    world.step().expect("start Thermal Power Plant MK1 build");
    world
        .step()
        .expect("complete Thermal Power Plant MK1 build");
    assert!(
        world
            .state()
            .factories
            .contains_key(FACTORY_KIND_THERMAL_POWER_MK1)
    );

    let before_fueled_ticks = owner_electricity(&world);
    world
        .step()
        .expect("fueled tick 1 (+12 radiation + 24 thermal)");
    assert_eq!(owner_electricity(&world), before_fueled_ticks + 36);
    assert_eq!(
        world.ledger_material_balance(&thermal_ledger, "carbon_fuel"),
        1
    );

    world
        .step()
        .expect("fueled tick 2 (+12 radiation + 24 thermal)");
    assert_eq!(owner_electricity(&world), before_fueled_ticks + 72);
    assert_eq!(
        world.ledger_material_balance(&thermal_ledger, "carbon_fuel"),
        0
    );

    // Next tick: carbon_fuel is 0 -> Thermal stalls cleanly (+0, no negative inventory); Radiation still credits +12.
    world
        .step()
        .expect("fuel-starved tick (+12 radiation + 0 stalled thermal)");
    assert_eq!(owner_electricity(&world), before_fueled_ticks + 84);
    assert_eq!(
        world.ledger_material_balance(&thermal_ledger, "carbon_fuel"),
        0
    );
    assert_three_domain_energy_invariants(&world);

    // 7. Extract final 4 fragment_iron_vein -> verify depleted vein deterministically rejects further mining,
    //    then complete Round-2 post-depletion DirectColocated smelting + assembly with positive net Electricity!
    run_recipe_to_completion(
        &mut world,
        FACTORY_KIND_MINER_MK1,
        RECIPE_MINER_EXTRACT_IRON_ORE,
        1,
    );
    assert_eq!(
        world.ledger_material_balance(&miner_ledger, MATERIAL_FRAGMENT_IRON_VEIN),
        0
    );

    let depleted_quote = world
        .builtin_recipe_quote(
            OPERATOR,
            FACTORY_KIND_MINER_MK1,
            RECIPE_MINER_EXTRACT_IRON_ORE,
            1,
        )
        .expect("quote depleted iron vein extraction");
    assert!(matches!(
        depleted_quote.rejection,
        Some(RejectReason::InsufficientMaterial {
            ref material_kind,
            requested: 4,
            available: 0,
        }) if material_kind == MATERIAL_FRAGMENT_IRON_VEIN
    ));

    let depleted_offset = world.journal().events.len();
    let depleted_action = world.submit_action(Action::ScheduleRecipe {
        requester_agent_id: OPERATOR.to_string(),
        factory_id: FACTORY_KIND_MINER_MK1.to_string(),
        recipe_id: RECIPE_MINER_EXTRACT_IRON_ORE.to_string(),
        plan: builtin_or_progression_recipe_plan(RECIPE_MINER_EXTRACT_IRON_ORE, 1).unwrap(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    });
    world.step().expect("reject depleted vein extraction");
    assert!(matches!(
        action_rejected_since(&world, depleted_offset, depleted_action),
        Some(RejectReason::InsufficientMaterial {
            ref material_kind,
            requested: 4,
            available: 0,
        }) if material_kind == MATERIAL_FRAGMENT_IRON_VEIN
    ));

    // Round-2 post-depletion smelting + assembly from newly mined iron_ore & remaining carbon_fuel.
    colocated_transfer(&mut world, &miner_ledger, &smelter_ledger, "iron_ore", 8);
    colocated_transfer(&mut world, &miner_ledger, &smelter_ledger, "carbon_fuel", 2);
    run_recipe_to_completion(
        &mut world,
        "factory.smelter.mk1",
        "recipe.smelter.iron_ingot",
        2,
    );
    colocated_transfer(
        &mut world,
        &smelter_ledger,
        &assembler_ledger,
        "iron_ingot",
        6,
    );
    run_recipe_to_completion(
        &mut world,
        "factory.assembler.mk1",
        "recipe.assembler.gear",
        3,
    );

    assert_eq!(world.ledger_material_balance(&assembler_ledger, "gear"), 4);
    let final_electricity = owner_electricity(&world);
    assert!(
        final_electricity > STARTER_INDUSTRIAL_ELECTRICITY,
        "self-sustaining loop must maintain positive net owner Electricity: {final_electricity}"
    );
    assert_three_domain_energy_invariants(&world);

    let projection = world.state().owner_energy_loop_projection(OPERATOR);
    assert!(projection.first_product_settled);
    assert_eq!(projection.owner_electricity_balance, final_electricity);
    assert_eq!(projection.active_power_plant_count, 1); // Radiation active
    assert_eq!(projection.stalled_power_plant_count, 1); // Thermal starved of carbon_fuel
    assert_eq!(projection.active_miner_count, 1);
    assert_eq!(projection.gross_generation_per_tick, 12);
    assert!(projection.positive_net_self_sustaining);

    // 8. AC 3: Snapshot restore + journal replay from BOTH mid-loop and final snapshots must never double-credit!
    let full_journal = world.journal().clone();
    let replayed_from_mid = World::from_snapshot(mid_snapshot, full_journal.clone())
        .expect("replay from mid-loop snapshot");
    assert_eq!(owner_electricity(&replayed_from_mid), final_electricity);
    assert_eq!(
        replayed_from_mid.ledger_material_balance(&thermal_ledger, "carbon_fuel"),
        0
    );
    assert_eq!(
        replayed_from_mid.ledger_material_balance(&assembler_ledger, "gear"),
        4
    );
    assert_three_domain_energy_invariants(&replayed_from_mid);

    let final_snapshot = world.snapshot();
    let restored_final =
        World::from_snapshot(final_snapshot, full_journal).expect("restore from final snapshot");
    assert_eq!(owner_electricity(&restored_final), final_electricity);
    assert_three_domain_energy_invariants(&restored_final);
}
