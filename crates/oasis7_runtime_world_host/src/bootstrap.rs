//! Headless world bootstrap shared by native application hosts.
use super::gameplay_actions::{
    FACTORY_ASSEMBLER_MK1, FACTORY_SMELTER_MK1, STARTER_INDUSTRIAL_ELECTRICITY,
    formal_release_default_seed_model,
};
use crate::simulator_archive::kernel_host::WorldKernel;
pub use oasis7_agent_api::world_action::{
    STARTER_CAUSAL_HANDOFF_PROFILE_ID, StarterBootstrapLedgerMode, StarterCausalLedgerSeedPlanV1,
};
pub use oasis7_client_api::bootstrap::FORMAL_RELEASE_DEFAULT_WORLD_ID;
use oasis7_runtime::{
    Action as RuntimeAction, AgentLocationAuthorityV1, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    MaterialLedgerId, World as RuntimeWorld,
};
use oasis7_simulator::{
    ChunkRuntimeConfig, GeoPos, Location, ResourceKind, WorldConfig, WorldInitConfig, WorldModel,
    WorldScenario, build_world_model,
};
use std::collections::HashSet;
use std::path::Path;
pub const FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID: &str = "starter-agent-0";

pub fn bootstrap_runtime_world_with_chunk_runtime(
    scenario: WorldScenario,
) -> Result<(RuntimeWorld, WorldConfig, ChunkRuntimeConfig), String> {
    bootstrap_runtime_world_with_chunk_runtime_and_ledger_mode(
        scenario,
        StarterBootstrapLedgerMode::LegacyPreseeded,
    )
}

pub fn bootstrap_runtime_world_with_chunk_runtime_and_ledger_mode(
    scenario: WorldScenario,
    ledger_mode: StarterBootstrapLedgerMode,
) -> Result<(RuntimeWorld, WorldConfig, ChunkRuntimeConfig), String> {
    let config = WorldConfig::default();
    let init = WorldInitConfig::from_scenario(scenario, &config);
    let (model, _) = build_world_model(&config, &init)
        .map_err(|err| format!("runtime live bootstrap build_world_model failed: {err:?}"))?;
    let chunk_runtime = ChunkRuntimeConfig {
        world_seed: init.seed,
        asteroid_fragment_enabled: init.asteroid_fragment.enabled,
        asteroid_fragment_seed_offset: init.asteroid_fragment.seed_offset,
        min_fragment_spacing_cm: init.asteroid_fragment.min_fragment_spacing_cm,
    };
    let (world, config) = bootstrap_runtime_world_from_model_with_ledger_mode(
        config,
        &model,
        "runtime live bootstrap",
        ledger_mode,
    )?;
    Ok((world, config, chunk_runtime))
}

pub fn bootstrap_runtime_world_from_model(
    config: WorldConfig,
    model: &WorldModel,
    label: &str,
) -> Result<(RuntimeWorld, WorldConfig), String> {
    bootstrap_runtime_world_from_model_with_ledger_mode(
        config,
        model,
        label,
        StarterBootstrapLedgerMode::LegacyPreseeded,
    )
}

pub fn bootstrap_runtime_world_from_model_with_ledger_mode(
    config: WorldConfig,
    model: &WorldModel,
    label: &str,
    ledger_mode: StarterBootstrapLedgerMode,
) -> Result<(RuntimeWorld, WorldConfig), String> {
    let mut world = crate::world::new_production_hardened_with_initial_module_visuals(
        &model.module_visual_entities,
    )
    .map_err(|err| format!("{label} initialize module visuals failed: {err:?}"))?;
    world.set_resource_balance(ResourceKind::Electricity, 400);
    for (material, amount) in [
        ("structural_frame", 40),
        ("circuit_board", 4),
        ("servo_motor", 2),
        ("heat_coil", 6),
        ("refractory_brick", 8),
        ("iron_ore", 60),
        ("carbon_fuel", 20),
        ("copper_ore", 60),
        ("silicate_ore", 20),
        ("hardware_part", 40),
    ] {
        world
            .set_material_balance(material, amount)
            .map_err(|err| {
                format!(
                    "{label} set material balance failed material={} err={err:?}",
                    material
                )
            })?;
    }
    let mut seed_agents: Vec<(String, GeoPos, i64, i64)> = model
        .agents
        .iter()
        .map(|(agent_id, agent)| {
            (
                agent_id.clone(),
                agent.pos,
                agent.resources.get(ResourceKind::Electricity),
                agent.resources.get(ResourceKind::Data),
            )
        })
        .collect();
    seed_agents.sort_by(|left, right| left.0.cmp(&right.0));

    if seed_agents.is_empty() {
        seed_agents.push(("runtime-agent-0".to_string(), GeoPos::new(0, 0, 0), 32, 8));
        seed_agents.push(("runtime-agent-1".to_string(), GeoPos::new(0, 0, 0), 32, 8));
    }

    for (agent_id, pos, _, _) in &seed_agents {
        world.submit_action(RuntimeAction::RegisterAgent {
            agent_id: agent_id.clone(),
            pos: *pos,
        });
    }

    if world.pending_actions_len() > 0 {
        world
            .step()
            .map_err(|err| format!("{label} register step failed: {err:?}"))?;
    }

    for (agent_id, electricity, data) in world
        .state()
        .agents
        .keys()
        .cloned()
        .map(|agent_id| {
            let maybe_seed = seed_agents
                .iter()
                .find(|entry| entry.0 == agent_id)
                .cloned();
            match maybe_seed {
                Some((_, _, electricity, data)) => (agent_id, electricity.max(32), data.max(8)),
                None => (agent_id, 32, 8),
            }
        })
        .collect::<Vec<_>>()
    {
        world
            .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Electricity, electricity)
            .map_err(|err| {
                format!(
                    "{label} set electricity failed agent={} err={err:?}",
                    agent_id
                )
            })?;
        world
            .set_agent_resource_balance(agent_id.as_str(), ResourceKind::Data, data)
            .map_err(|err| format!("{label} set data failed agent={} err={err:?}", agent_id))?;
    }
    let authority_agents = world
        .state()
        .agents
        .keys()
        .map(|agent_id| {
            let location_id = model
                .agents
                .get(agent_id)
                .map(|agent| agent.location_id.clone())
                .unwrap_or_else(|| "runtime-bootstrap-location".to_string());
            (agent_id.clone(), location_id)
        })
        .collect::<Vec<_>>();
    install_starter_factory_authorities_with_ledger_mode(
        &mut world,
        authority_agents.as_slice(),
        label,
        ledger_mode,
    )?;
    world
        .step()
        .map_err(|err| format!("{label} resource seed consensus step failed: {err:?}"))?;

    Ok((world, config))
}

pub fn bootstrap_formal_release_runtime_world() -> Result<(RuntimeWorld, WorldConfig), String> {
    bootstrap_formal_release_runtime_world_with_ledger_mode(
        StarterBootstrapLedgerMode::LegacyPreseeded,
    )
}

pub fn bootstrap_formal_release_runtime_world_with_ledger_mode(
    ledger_mode: StarterBootstrapLedgerMode,
) -> Result<(RuntimeWorld, WorldConfig), String> {
    let (config, seed_model) = formal_release_default_seed_model()?;
    let starter_agent = seed_model
        .agents
        .get(FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID)
        .ok_or_else(|| {
            format!(
                "formal release seed model missing bootstrap agent {}",
                FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID
            )
        })?;
    let mut world = crate::world::new_production_hardened();
    world.set_resource_balance(ResourceKind::Electricity, 400);
    for (material, amount) in [
        ("structural_frame", 40),
        ("circuit_board", 4),
        ("servo_motor", 2),
        ("heat_coil", 6),
        ("refractory_brick", 8),
        ("iron_ore", 60),
        ("carbon_fuel", 20),
        ("copper_ore", 60),
        ("silicate_ore", 20),
        ("hardware_part", 40),
    ] {
        world
            .set_material_balance(material, amount)
            .map_err(|err| {
                format!(
                    "formal release bootstrap set material balance failed material={} err={err:?}",
                    material
                )
            })?;
    }
    world.submit_action(RuntimeAction::RegisterAgent {
        agent_id: FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
        pos: starter_agent.pos,
    });
    world
        .step()
        .map_err(|err| format!("formal release bootstrap register step failed: {err:?}"))?;
    world
        .set_agent_resource_balance(
            FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID,
            ResourceKind::Electricity,
            starter_agent
                .resources
                .get(ResourceKind::Electricity)
                .max(STARTER_INDUSTRIAL_ELECTRICITY),
        )
        .map_err(|err| {
            format!(
                "formal release bootstrap set electricity failed agent={} err={err:?}",
                FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID
            )
        })?;
    world
        .set_agent_resource_balance(
            FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID,
            ResourceKind::Data,
            starter_agent.resources.get(ResourceKind::Data).max(8),
        )
        .map_err(|err| {
            format!(
                "formal release bootstrap set data failed agent={} err={err:?}",
                FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID
            )
        })?;
    install_starter_factory_authorities_with_ledger_mode(
        &mut world,
        &[(
            FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
            starter_agent.location_id.clone(),
        )],
        "formal release bootstrap",
        ledger_mode,
    )?;
    world.step().map_err(|err| {
        format!("formal release bootstrap resource consensus step failed: {err:?}")
    })?;
    Ok((world, config))
}

fn install_starter_factory_authorities_with_ledger_mode(
    world: &mut RuntimeWorld,
    agents: &[(String, String)],
    label: &str,
    ledger_mode: StarterBootstrapLedgerMode,
) -> Result<(), String> {
    let seed_plan = ledger_mode.resolve_seed_plan()?;
    let Some((owner_agent_id, starter_location_id)) = agents.first() else {
        return Ok(());
    };
    let owner_power = world
        .agent_resource_balance(owner_agent_id.as_str(), ResourceKind::Electricity)
        .map_err(|err| format!("{label} read starter electricity failed: {err:?}"))?;
    if owner_power < STARTER_INDUSTRIAL_ELECTRICITY {
        world
            .set_agent_resource_balance(
                owner_agent_id.as_str(),
                ResourceKind::Electricity,
                STARTER_INDUSTRIAL_ELECTRICITY,
            )
            .map_err(|err| format!("{label} seed starter electricity failed: {err:?}"))?;
    }
    let mut anchored_locations = HashSet::new();
    for (_, location_id) in agents {
        if anchored_locations.insert(location_id.clone()) {
            world
                .set_location_anchor(LocationAnchorV1 {
                    location_id: location_id.clone(),
                    active: true,
                    authority_revision: 1,
                    effective_at: 0,
                })
                .map_err(|err| format!("{label} install location anchor failed: {err:?}"))?;
        }
    }
    for (agent_id, location_id) in agents {
        world
            .set_agent_location_authority(AgentLocationAuthorityV1 {
                agent_id: agent_id.clone(),
                location_id: location_id.clone(),
                active: true,
                authority_revision: 1,
                effective_at: world.state().time,
            })
            .map_err(|err| format!("{label} install agent location authority failed: {err:?}"))?;
    }
    let authorized_agent_ids = agents
        .iter()
        .skip(1)
        .map(|(agent_id, _)| agent_id.clone())
        .collect::<Vec<_>>();
    for site_id in [
        "site-smelter",
        "site-assembler",
        crate::gameplay_actions::SITE_MINER_MK1,
        crate::gameplay_actions::SITE_RADIATION_POWER_MK1,
        crate::gameplay_actions::SITE_THERMAL_POWER_MK1,
    ] {
        world
            .set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: site_id.to_string(),
                location_id: starter_location_id.clone(),
                owner_agent_id: owner_agent_id.clone(),
                authorized_agent_ids: authorized_agent_ids.clone(),
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: world.state().time,
            })
            .map_err(|err| format!("{label} install factory site authority failed: {err:?}"))?;
    }
    for factory_id in [FACTORY_SMELTER_MK1, FACTORY_ASSEMBLER_MK1] {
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
            .map_err(|err| {
                format!("{label} install factory construction power profile failed: {err:?}")
            })?;
    }
    for (factory_id, tier, tags) in [
        (
            FACTORY_SMELTER_MK1,
            2,
            vec!["smelter".to_string(), "thermal".to_string()],
        ),
        (
            FACTORY_ASSEMBLER_MK1,
            3,
            vec!["assembler".to_string(), "precision".to_string()],
        ),
    ] {
        world
            .upsert_factory_profile(FactoryProfileV1 {
                factory_id: factory_id.to_string(),
                tier,
                recipe_slots: 2,
                tags,
            })
            .map_err(|err| format!("{label} install factory profile failed: {err:?}"))?;
    }
    for power_profile in oasis7_runtime::default_progression_construction_power_profiles() {
        world
            .set_factory_construction_power_profile(power_profile)
            .map_err(|err| {
                format!("{label} install progression construction power profile failed: {err:?}")
            })?;
    }
    for factory_profile in oasis7_runtime::default_progression_factory_profiles() {
        world
            .upsert_factory_profile(factory_profile)
            .map_err(|err| {
                format!("{label} install progression factory profile failed: {err:?}")
            })?;
    }
    for material_profile in oasis7_runtime::default_progression_vein_material_profiles()
        .into_iter()
        .chain(oasis7_runtime::default_progression_supply_chain_material_profiles())
    {
        if !world
            .state()
            .material_profiles
            .contains_key(&material_profile.kind)
        {
            world
                .upsert_material_profile(material_profile)
                .map_err(|err| {
                    format!("{label} install progression material profile failed: {err:?}")
                })?;
        }
    }
    for recipe_profile in oasis7_runtime::default_progression_mining_recipe_profiles()
        .into_iter()
        .chain(oasis7_runtime::default_progression_supply_chain_recipe_profiles())
    {
        if !world
            .state()
            .recipe_profiles
            .contains_key(&recipe_profile.recipe_id)
        {
            world.upsert_recipe_profile(recipe_profile).map_err(|err| {
                format!("{label} install progression recipe profile failed: {err:?}")
            })?;
        }
    }
    let owner_ledger = MaterialLedgerId::agent(owner_agent_id);
    for (material, amount) in [
        // LegacyPreseeded keeps full upfront iron_ingot balances (10 on builder,
        // 8 on site-assembler) so historical production_only fixtures pass unchanged.
        // Opt-in CausalColocatedDelta withholds 3..=6 iron_ingot so first Smelter
        // output on site-smelter must be bridged via HandoffMode::DirectColocated.
        ("structural_frame", 20),
        ("heat_coil", 4),
        ("refractory_brick", 6),
        ("iron_ingot", seed_plan.builder_iron_ingot_seed),
        ("copper_wire", 8),
    ] {
        world
            .set_ledger_material_balance(owner_ledger.clone(), material, amount)
            .map_err(|err| format!("{label} seed starter build material failed: {err:?}"))?;
    }
    let smelter_ledger = MaterialLedgerId::site("site-smelter");
    for (material, amount) in [("iron_ore", 60), ("carbon_fuel", 20)] {
        world
            .set_ledger_material_balance(smelter_ledger.clone(), material, amount)
            .map_err(|err| format!("{label} seed starter recipe material failed: {err:?}"))?;
    }
    let assembler_ledger = MaterialLedgerId::site("site-assembler");
    world
        .set_ledger_material_balance(
            assembler_ledger,
            "iron_ingot",
            seed_plan.assembler_site_iron_ingot_seed,
        )
        .map_err(|err| format!("{label} seed starter assembler recipe material failed: {err:?}"))?;
    let miner_ledger = MaterialLedgerId::site(crate::gameplay_actions::SITE_MINER_MK1);
    for (vein_kind, amount) in [
        ("fragment_iron_vein", 48),
        ("fragment_copper_vein", 24),
        ("fragment_carbon_vein", 24),
        ("fragment_silicate_vein", 24),
    ] {
        world
            .set_ledger_material_balance(miner_ledger.clone(), vein_kind, amount)
            .map_err(|err| format!("{label} seed starter miner vein deposit failed: {err:?}"))?;
    }
    Ok(())
}

pub fn formal_release_default_seed_location_for_pos(pos: GeoPos) -> Option<Location> {
    let (_, model) = formal_release_default_seed_model().ok()?;
    let location_id = model
        .agents
        .values()
        .find(|agent| agent.pos == pos)
        .map(|agent| agent.location_id.clone())?;
    model.locations.get(&location_id).cloned()
}

#[cfg(test)]
mod owner_tests {
    use super::*;
    use crate::gameplay_actions::{
        ACTION_BUILD_ASSEMBLER_MK1, ACTION_BUILD_SMELTER_MK1, ACTION_SCHEDULE_ASSEMBLER_GEAR,
        ACTION_SCHEDULE_SMELTER_IRON_INGOT, build_runtime_action_from_gameplay_request,
    };
    use oasis7_proto::viewer::GameplayActionRequest;
    use oasis7_runtime::HandoffMode;

    fn starter_gameplay_action(action_id: &str) -> RuntimeAction {
        build_runtime_action_from_gameplay_request(&GameplayActionRequest {
            action_id: action_id.to_string(),
            target_agent_id: FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
            actor_agent_id: None,
            player_id: "causal-bootstrap-test".to_string(),
            public_key: None,
            auth: None,
        })
        .expect("build starter runtime action")
    }

    #[test]
    fn native_formal_release_bootstrap_installs_original_agent_and_resources() {
        let (world, _) =
            bootstrap_formal_release_runtime_world().expect("native formal-release bootstrapping");
        assert!(
            world
                .state()
                .agents
                .contains_key(FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID)
        );
        assert!(
            world.state().time >= 2,
            "both registration and resource seed steps run"
        );
        assert!(
            world
                .agent_resource_balance(
                    FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID,
                    ResourceKind::Electricity,
                )
                .expect("native registered agent resource authority")
                >= STARTER_INDUSTRIAL_ELECTRICITY
        );
        assert_eq!(
            world.ledger_material_balance(
                &MaterialLedgerId::agent(FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID),
                "iron_ingot"
            ),
            10
        );
        assert_eq!(
            world.ledger_material_balance(&MaterialLedgerId::site("site-assembler"), "iron_ingot"),
            8
        );
    }

    #[test]
    fn native_formal_seed_location_matches_registered_agent() {
        let (_, model) = formal_release_default_seed_model().expect("canonical industrial seed");
        let original = model
            .agents
            .get(FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID)
            .expect("formal bootstrap agent");
        let location = formal_release_default_seed_location_for_pos(original.pos)
            .expect("native seed location readback");
        assert_eq!(location.id, original.location_id);
    }

    #[test]
    fn starter_causal_ledger_mode_bridges_smelted_iron_via_colocated_handoff_under_full_transits() {
        let (mut world, _) = bootstrap_formal_release_runtime_world_with_ledger_mode(
            StarterBootstrapLedgerMode::causal_default(),
        )
        .expect("causal delta formal-release bootstrap");
        let builder_ledger = MaterialLedgerId::agent(FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID);
        let smelter_ledger = MaterialLedgerId::site("site-smelter");
        let assembler_ledger = MaterialLedgerId::site("site-assembler");

        assert_eq!(
            world.ledger_material_balance(&builder_ledger, "iron_ingot"),
            6
        );
        assert_eq!(
            world.ledger_material_balance(&assembler_ledger, "iron_ingot"),
            4
        );

        // Premature Assembler build before smelting must fail causally (6 < 10 iron_ingot).
        world.submit_action(starter_gameplay_action(ACTION_BUILD_ASSEMBLER_MK1));
        world.step().expect("reject premature assembler build");
        assert!(!world.has_factory(FACTORY_ASSEMBLER_MK1));
        assert!(world.state().pending_factory_builds.is_empty());

        // Build Smelter MK1 and complete first iron_ingot run into site-smelter.
        world.submit_action(starter_gameplay_action(ACTION_BUILD_SMELTER_MK1));
        world.step().expect("admit smelter build");
        world.step().expect("complete smelter build");
        assert!(world.has_factory(FACTORY_SMELTER_MK1));

        world.submit_action(starter_gameplay_action(ACTION_SCHEDULE_SMELTER_IRON_INGOT));
        world.step().expect("admit smelter iron_ingot run");
        let completed_before = world.state().industry_progress.completed_recipe_jobs;
        for _ in 0..12 {
            world.step().expect("advance smelter iron_ingot run");
            if world.state().industry_progress.completed_recipe_jobs > completed_before {
                break;
            }
        }
        assert!(world.ledger_material_balance(&smelter_ledger, "iron_ingot") >= 8);

        // Saturate global 2/2 pending transit slots with unrelated long-haul jobs.
        let remote_a = MaterialLedgerId::site("remote-outpost-a");
        let remote_b = MaterialLedgerId::site("remote-outpost-b");
        for target in [&remote_a, &remote_b] {
            world.submit_action(RuntimeAction::TransferMaterial {
                requester_agent_id: FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
                from_ledger: MaterialLedgerId::world(),
                to_ledger: target.clone(),
                kind: "hardware_part".to_string(),
                amount: 2,
                distance_km: 5_000,
                priority: None,
                route_id: None,
                route_ids: Vec::new(),
                auto_reroute: false,
            });
        }
        world.step().expect("saturate 2/2 pending transits");
        assert_eq!(world.pending_material_transits_len(), 2);

        // Co-located handoff quote and atomic execution remain feasible at 0 loss / 0 ETA.
        let builder_quote = world
            .logistics_transfer_quote(
                FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID,
                &smelter_ledger,
                &builder_ledger,
                "iron_ingot",
                4,
                0,
                None,
            )
            .expect("quote smelter -> builder colocated handoff");
        assert!(builder_quote.submission_feasible);
        assert_eq!(builder_quote.handoff_mode(), HandoffMode::DirectColocated);
        assert_eq!(builder_quote.expected_loss_amount, 0);
        assert_eq!(builder_quote.ticks_until_arrival, 0);
        assert_eq!(
            builder_quote.recommendation,
            "submit_direct_colocated_handoff"
        );

        let handoff_to_builder = world.submit_action(RuntimeAction::TransferMaterial {
            requester_agent_id: FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
            from_ledger: smelter_ledger.clone(),
            to_ledger: builder_ledger.clone(),
            kind: "iron_ingot".to_string(),
            amount: 4,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
        let handoff_to_assembler = world.submit_action(RuntimeAction::TransferMaterial {
            requester_agent_id: FORMAL_RELEASE_DEFAULT_BOOTSTRAP_AGENT_ID.to_string(),
            from_ledger: smelter_ledger.clone(),
            to_ledger: assembler_ledger.clone(),
            kind: "iron_ingot".to_string(),
            amount: 4,
            distance_km: 0,
            priority: None,
            route_id: None,
            route_ids: Vec::new(),
            auto_reroute: false,
        });
        world
            .step()
            .expect("settle colocated handoffs while 2/2 transits remain full");
        assert_eq!(world.pending_material_transits_len(), 2);
        assert_eq!(
            world.ledger_material_balance(&builder_ledger, "iron_ingot"),
            10
        );
        assert_eq!(
            world.ledger_material_balance(&assembler_ledger, "iron_ingot"),
            8
        );
        assert_eq!(
            world
                .state()
                .colocated_transfer_receipt(handoff_to_builder)
                .expect("builder colocated receipt")
                .handoff_mode,
            HandoffMode::DirectColocated
        );
        assert_eq!(
            world
                .state()
                .colocated_transfer_receipt(handoff_to_assembler)
                .expect("assembler colocated receipt")
                .target_site_id
                .as_deref(),
            Some("site-assembler")
        );

        // Assembler MK1 construction and 4-batch gear schedule now succeed causally.
        world.submit_action(starter_gameplay_action(ACTION_BUILD_ASSEMBLER_MK1));
        world.step().expect("admit assembler build after handoff");
        world
            .step()
            .expect("complete assembler build after handoff");
        assert!(world.has_factory(FACTORY_ASSEMBLER_MK1));

        world.submit_action(starter_gameplay_action(ACTION_SCHEDULE_ASSEMBLER_GEAR));
        world.step().expect("admit 4-batch gear assembly");
        assert_eq!(
            world.ledger_material_balance(&assembler_ledger, "iron_ingot"),
            0,
            "4 gear batches consume all 8 causally bridged iron_ingot units"
        );
    }
}

/// Load the generated sidecar's authoritative archive in native L4.
///
/// Preserve the original provenance-before-I/O rejection and avoid interpreting
/// checkpoint/journal bytes through the umbrella simulator.
/// Preserve the historical three-result generated-sidecar API while L4 owns
/// all archive decoding; callers needing the chunk config use the 4-tuple API.
pub fn bootstrap_generated_sidecar_runtime_world(
    generated_world_dir: &Path,
) -> Result<(RuntimeWorld, WorldConfig, WorldModel), String> {
    let (world, config, model, _) =
        bootstrap_generated_sidecar_runtime_world_with_chunk_runtime(generated_world_dir)?;
    Ok((world, config, model))
}

pub fn bootstrap_generated_sidecar_runtime_world_with_chunk_runtime(
    generated_world_dir: &Path,
) -> Result<(RuntimeWorld, WorldConfig, WorldModel, ChunkRuntimeConfig), String> {
    bootstrap_generated_sidecar_runtime_world_with_chunk_runtime_and_ledger_mode(
        generated_world_dir,
        StarterBootstrapLedgerMode::LegacyPreseeded,
    )
}

pub fn bootstrap_generated_sidecar_runtime_world_with_chunk_runtime_and_ledger_mode(
    generated_world_dir: &Path,
    ledger_mode: StarterBootstrapLedgerMode,
) -> Result<(RuntimeWorld, WorldConfig, WorldModel, ChunkRuntimeConfig), String> {
    let sidecar_dir = generated_world_dir.join("generated-scenario-world");
    let provenance_path = generated_world_dir.join("world-generation-provenance.json");
    if !provenance_path.is_file() {
        return Err(format!(
            "world provenance missing: {}",
            provenance_path.display()
        ));
    }
    let kernel = WorldKernel::load_from_dir(&sidecar_dir).map_err(|err| {
        format!(
            "runtime live generated sidecar load failed dir={} err={err:?}",
            sidecar_dir.display()
        )
    })?;
    let snapshot = kernel.snapshot();
    let chunk_runtime = snapshot.chunk_runtime.clone();
    let config = snapshot.config;
    let model = snapshot.model;
    let (world, config) = bootstrap_runtime_world_from_model_with_ledger_mode(
        config,
        &model,
        "runtime live generated sidecar",
        ledger_mode,
    )?;
    Ok((world, config, model, chunk_runtime))
}

#[cfg(test)]
mod archive_loader_tests {
    use super::*;

    struct ArchiveFixture(std::path::PathBuf);
    impl ArchiveFixture {
        fn new() -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("fixture clock")
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "oasis7-generated-sidecar-{}-{unique}",
                std::process::id()
            ));
            std::fs::create_dir(&root).expect("create original archive test directory");
            Self(root)
        }
    }
    impl Drop for ArchiveFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn generated_sidecar_native_loader_preserves_original_archive() {
        let fixture = ArchiveFixture::new();
        let config = WorldConfig::default();
        let mut init =
            WorldInitConfig::from_scenario(WorldScenario::AsteroidFragmentBootstrap, &config);
        init.seed = 91;
        let (kernel, _) = crate::simulator_archive::kernel_host::initialize_kernel(config, init)
            .expect("create original generated world");
        let original = kernel.snapshot();
        assert!(!original.model.agents.is_empty());
        kernel
            .save_to_dir(fixture.0.join("generated-scenario-world"))
            .expect("persist native snapshot and journal");
        std::fs::write(fixture.0.join("world-generation-provenance.json"), "{}")
            .expect("write required provenance marker");
        let (world, config, model, chunk_runtime) =
            bootstrap_generated_sidecar_runtime_world_with_chunk_runtime(&fixture.0)
                .expect("native archive-backed World construction");
        assert_eq!(config, original.config);
        assert_eq!(model, original.model);
        assert_eq!(chunk_runtime, original.chunk_runtime);
        assert_eq!(world.state().agents.len(), model.agents.len());
        let (legacy_world, legacy_config, legacy_model) =
            bootstrap_generated_sidecar_runtime_world(&fixture.0)
                .expect("native owner preserves original three-value API");
        assert_eq!(
            legacy_world.state().agents.len(),
            world.state().agents.len()
        );
        assert_eq!(legacy_config, config);
        assert_eq!(legacy_model, model);
        let reopened = WorldKernel::load_from_dir(fixture.0.join("generated-scenario-world"))
            .expect("bootstrap must not modify source archive");
        assert_eq!(reopened.snapshot(), original);
    }

    #[test]
    fn generated_sidecar_native_loader_rejects_corrupt_journal() {
        let fixture = ArchiveFixture::new();
        let archive = fixture.0.join("generated-scenario-world");
        WorldKernel::new()
            .save_to_dir(&archive)
            .expect("persist test archive");
        std::fs::write(fixture.0.join("world-generation-provenance.json"), "{}")
            .expect("write required provenance marker");
        std::fs::write(archive.join("journal.json"), "{").expect("corrupt original journal");
        let error = match bootstrap_generated_sidecar_runtime_world_with_chunk_runtime(&fixture.0) {
            Ok(_) => panic!("corrupt journal must not bootstrap Runtime"),
            Err(error) => error,
        };
        assert!(error.contains("runtime live generated sidecar load failed"));
    }

    #[test]
    fn generated_sidecar_rejects_missing_provenance_before_archive_open() {
        let absent = Path::new("__oasis7_native_bootstrap_absent_provenance__");
        let error = match bootstrap_generated_sidecar_runtime_world_with_chunk_runtime(absent) {
            Ok(_) => panic!("unproven archive must be rejected"),
            Err(error) => error,
        };
        assert!(error.contains("world provenance missing"));
    }
}
