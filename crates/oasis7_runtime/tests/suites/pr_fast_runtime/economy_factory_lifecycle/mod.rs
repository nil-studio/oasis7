use super::pos;
use crate::{
    Action, AgentLocationAuthorityV1, DomainEvent, FactoryConstructionPowerMode,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
    MaterialLedgerId, RejectReason, World, WorldError, WorldEventBody,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::{FactoryModuleSpec, MaterialStack, RecipeExecutionPlan};

pub(super) fn factory_spec(
    factory_id: &str,
    build_time_ticks: u32,
    recipe_slots: u16,
    maintenance_per_tick: i64,
) -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: factory_id.to_string(),
        display_name: "Lifecycle Factory".to_string(),
        tier: 1,
        tags: vec!["lifecycle".to_string()],
        build_cost: vec![
            MaterialStack::new("steel_plate", 10),
            MaterialStack::new("circuit_board", 2),
        ],
        build_time_ticks,
        base_power_draw: 5,
        recipe_slots,
        throughput_bps: 10_000,
        maintenance_per_tick,
    }
}

pub(super) fn register_builder(world: &mut World, agent_id: &str) {
    world.submit_action(Action::RegisterAgent {
        agent_id: agent_id.to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register builder");
}

pub(super) fn install_factory_authority(
    world: &mut World,
    builder_agent_id: &str,
    site_id: &str,
    factory_id: &str,
    construction_power: i64,
) {
    let location_id = format!("location-{site_id}");
    if !world.state().location_anchors.contains_key(&location_id) {
        world
            .set_location_anchor(LocationAnchorV1 {
                location_id: location_id.clone(),
                active: true,
                authority_revision: 1,
                effective_at: 0,
            })
            .expect("install location anchor");
    }
    let location_revision = world
        .state()
        .agent_location_authorities
        .get(builder_agent_id)
        .map_or(1, |authority| {
            authority.authority_revision.saturating_add(1)
        });
    world
        .set_agent_location_authority(AgentLocationAuthorityV1 {
            agent_id: builder_agent_id.to_string(),
            location_id: location_id.clone(),
            active: true,
            authority_revision: location_revision,
            effective_at: 0,
        })
        .expect("install agent location authority");
    let site_revision = world
        .state()
        .factory_site_authorities
        .get(site_id)
        .map_or(1, |authority| {
            authority.authority_revision.saturating_add(1)
        });
    world
        .set_factory_site_authority(FactorySiteAuthorityV1 {
            site_id: site_id.to_string(),
            location_id,
            owner_agent_id: builder_agent_id.to_string(),
            authorized_agent_ids: Vec::new(),
            chunk_ready: true,
            active: true,
            authority_revision: site_revision,
            registered_at: 0,
        })
        .expect("install factory site authority");
    world
        .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
            factory_id: factory_id.to_string(),
            factory_kind: "lifecycle".to_string(),
            source_module_id: None,
            electricity_amount: construction_power,
            mode: FactoryConstructionPowerMode::StartOnlySink,
            authority_revision: 1,
            active: true,
        })
        .expect("install construction power profile");
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: factory_id.to_string(),
            tier: 1,
            recipe_slots: 1,
            tags: vec!["lifecycle".to_string()],
        })
        .expect("install factory capability profile");
}

fn build_factory_ready(
    world: &mut World,
    builder_agent_id: &str,
    site_id: &str,
    spec: FactoryModuleSpec,
) {
    let builder_ledger = MaterialLedgerId::agent(builder_agent_id);
    for stack in &spec.build_cost {
        world
            .set_ledger_material_balance(builder_ledger.clone(), stack.kind.as_str(), stack.amount)
            .expect("seed builder construction material");
    }
    const CONSTRUCTION_POWER: i64 = 10;
    world
        .set_agent_resource_balance(
            builder_agent_id,
            ResourceKind::Electricity,
            CONSTRUCTION_POWER,
        )
        .expect("seed builder construction power");
    install_factory_authority(
        world,
        builder_agent_id,
        site_id,
        spec.factory_id.as_str(),
        CONSTRUCTION_POWER,
    );
    world
        .upsert_factory_profile(FactoryProfileV1 {
            factory_id: spec.factory_id.clone(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags.clone(),
        })
        .expect("install exact factory capability profile");
    world.submit_action(Action::BuildFactory {
        builder_agent_id: builder_agent_id.to_string(),
        site_id: site_id.to_string(),
        spec,
    });
    world.step().expect("start build");
    world.step().expect("complete build");
}

mod depreciation_and_maintenance;
mod receipts;
mod recycle_tests;
mod site_material_authority;
