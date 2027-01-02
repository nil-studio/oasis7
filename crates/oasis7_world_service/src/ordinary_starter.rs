//! Explicit fresh-world finite public inventory; no participant receives assets here.
use oasis7_agent_api::spatial_beacon::{
    FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION as MANIFEST_VER,
    FragmentMaterialKind::{self, Carbon, Metal, Silicate},
    M4_SPATIAL_BEACON_STATE_KEY, SiteFragmentEnvironmentBindingV1,
};
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, ORDINARY_STARTER_FACTORY_KIND as SMELTER_KIND,
    ORDINARY_STARTER_PROFILE_ID, OrdinaryStarterSlotInputV1, ResourceKind,
};
use oasis7_agent_api::world_geometry::ChunkCoord;
use oasis7_agent_api::world_quote::{
    FACTORY_KIND_MINER_MK1 as MINER_KIND, FACTORY_KIND_RADIATION_POWER_MK1 as RAD_KIND,
    FACTORY_KIND_THERMAL_POWER_MK1 as THERMAL_KIND, MATERIAL_FRAGMENT_CARBON_VEIN as CV,
    MATERIAL_FRAGMENT_COPPER_VEIN as UV, MATERIAL_FRAGMENT_IRON_VEIN as IV,
    MATERIAL_FRAGMENT_SILICATE_VEIN as SV, builtin_or_progression_factory_spec,
    progression_factory_construction_electricity_cost as pwr_cost,
};
use oasis7_runtime::{
    DomainEvent, FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
    FactorySiteAuthorityV1, LocationAnchorV1, STARTER_ASSEMBLER_FACTORY_ID as ASSEMBLER_KIND,
    World, WorldEvent, WorldEventBody, default_progression_mining_recipe_profiles,
    default_progression_supply_chain_material_profiles,
    default_progression_supply_chain_recipe_profiles, default_progression_vein_material_profiles,
};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SubsurfaceDiscoveryRuleVersionV1,
    derive_subsurface_discovery_slot,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[cfg(test)]
mod legacy_claim_tests;
#[cfg(test)]
mod supply_chain_flywheel_tests;

pub const SUPPLIER_ID: &str = "ordinary-starter-supplier-v1";
pub const LOCATION_ID: &str = "ordinary-starter-yard-v1";
pub const CIVIC_MICRO_DEPOT_SITE_ID: &str = "civic-micro-depot-0";
pub const SLOT_COUNT: usize = 128;
pub const SLOTS_PER_RING: usize = 32;
pub const INPUT_BATCHES: u32 = 5;
const CONSTRUCTION_POWER: i64 = 10;

pub fn parcel_facility_id(role: &str, index: usize) -> String {
    format!("ordinary-starter-{role}-{index}")
}

pub fn parcel_ring(index: usize) -> usize {
    (index.saturating_sub(1) / SLOTS_PER_RING + 1).min(SLOT_COUNT / SLOTS_PER_RING)
}

pub fn parcel_biome(index: usize) -> (FragmentMaterialKind, ChunkCoord, [(&'static str, i64); 4]) {
    let ring = parcel_ring(index);
    let slot_in_ring = index.saturating_sub(1) % SLOTS_PER_RING + 1;
    let x = i32::try_from(slot_in_ring).unwrap_or(i32::MAX);
    let y_base = i32::try_from((ring - 1) * 8).unwrap_or(0);
    let c = |dy| ChunkCoord {
        x,
        y: y_base + dy,
        z: 0,
    };
    let scale = |amt: i64| amt * (3 + ring as i64) / 4;
    match index % 3 {
        1 => (
            Metal,
            c(1),
            [
                (IV, scale(240)),
                (CV, scale(80)),
                (UV, scale(20)),
                (SV, scale(20)),
            ],
        ),
        2 => (
            Carbon,
            c(3),
            [
                (CV, scale(240)),
                (IV, scale(120)),
                (UV, scale(40)),
                (SV, scale(40)),
            ],
        ),
        _ => (
            Silicate,
            c(5),
            [
                (UV, scale(200)),
                (IV, scale(100)),
                (CV, scale(80)),
                (SV, scale(220)),
            ],
        ),
    }
}

/// The initializer commits to this implementation through its owning crate,
/// without reading another package's source tree directly.
pub fn initializer_source_bytes() -> &'static [u8] {
    include_bytes!("ordinary_starter.rs")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OrdinaryStarterPoolV1 {
    pub profile_id: String,
    pub supplier_agent_id: String,
    pub location_id: String,
    pub slots: Vec<OrdinaryStarterSlotInputV1>,
    pub supplier_materials: BTreeMap<String, i64>,
    pub supplier_electricity: i64,
}

/// Called only while assembling a new genesis artifact. Repeated initialization
/// fails; replenishment is not a side effect of joining, reading, or claiming.
pub fn initialize(world: &mut World) -> Result<OrdinaryStarterPoolV1, String> {
    if world.state().agents.contains_key(SUPPLIER_ID)
        || world.state().location_anchors.contains_key(LOCATION_ID)
        || world
            .state()
            .factory_site_authorities
            .contains_key(CIVIC_MICRO_DEPOT_SITE_ID)
        || !world
            .capability_revocation_state()
            .participants
            .bindings
            .is_empty()
    {
        return Err("ordinary starter requires a fresh unclaimed public pool".into());
    }
    world.submit_action(Action::RegisterAgent {
        agent_id: SUPPLIER_ID.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world
        .step()
        .map_err(|error| format!("starter supplier registration: {error:?}"))?;
    for p in default_progression_vein_material_profiles()
        .into_iter()
        .chain(default_progression_supply_chain_material_profiles())
    {
        if !world.state().material_profiles.contains_key(&p.kind) {
            world
                .upsert_material_profile(p)
                .map_err(|e| format!("{e:?}"))?;
        }
    }
    for p in default_progression_mining_recipe_profiles()
        .into_iter()
        .chain(default_progression_supply_chain_recipe_profiles())
    {
        if !world.state().recipe_profiles.contains_key(&p.recipe_id) {
            world
                .upsert_recipe_profile(p)
                .map_err(|e| format!("{e:?}"))?;
        }
    }
    let cost = |k| pwr_cost(k).ok_or("starter progression construction power unavailable");
    let facilities = [
        ("smelter", SMELTER_KIND, CONSTRUCTION_POWER),
        ("rad-power", RAD_KIND, cost(RAD_KIND)?),
        ("miner", MINER_KIND, cost(MINER_KIND)?),
        ("thermal-power", THERMAL_KIND, cost(THERMAL_KIND)?),
        ("assembler", ASSEMBLER_KIND, CONSTRUCTION_POWER),
    ];
    let mut slots = Vec::with_capacity(SLOT_COUNT);
    for index in 1..=SLOT_COUNT {
        let input = OrdinaryStarterSlotInputV1 {
            slot_id: format!("ordinary-starter-slot-{index}"),
            site_id: format!("ordinary-starter-site-{index}"),
            factory_id: format!("ordinary-starter-smelter-{index}"),
        };
        let (_, _, veins) = parcel_biome(index);
        let site_l = MaterialLedgerId::site(&input.site_id);
        for (vk, amt) in veins {
            world
                .set_ledger_material_balance(site_l.clone(), vk, amt)
                .map_err(|e| format!("{e:?}"))?;
        }
        for (role, kind, _) in facilities {
            let factory_id = parcel_facility_id(role, index);
            let spec = builtin_or_progression_factory_spec(kind, &factory_id)
                .ok_or("starter canonical factory unavailable")?;
            world
                .upsert_factory_profile(FactoryProfileV1 {
                    factory_id,
                    tier: spec.tier,
                    recipe_slots: spec.recipe_slots,
                    tags: spec.tags,
                })
                .map_err(|error| format!("starter factory profile: {error:?}"))?;
        }
        slots.push(input);
    }
    let (materials, recipe_electricity, _) = world
        .state()
        .ordinary_starter_package_for_batches(INPUT_BATCHES)
        .map_err(|error| format!("starter complete recipe inputs: {error:?}"))?;
    let count = i64::try_from(SLOT_COUNT).map_err(|_| "starter slot count overflow")?;
    let mut supplier_materials = BTreeMap::new();
    for (material, per_claim) in materials {
        let total = per_claim
            .checked_mul(count)
            .ok_or("starter material total overflow")?;
        world
            .set_ledger_material_balance(MaterialLedgerId::agent(SUPPLIER_ID), &material, total)
            .map_err(|error| format!("starter supplier material: {error:?}"))?;
        supplier_materials.insert(material, total);
    }
    let supplier_electricity = recipe_electricity
        .checked_add(CONSTRUCTION_POWER)
        .and_then(|per_claim| per_claim.checked_mul(count))
        .ok_or("starter electricity total overflow")?;
    world
        .set_agent_resource_balance(SUPPLIER_ID, ResourceKind::Electricity, supplier_electricity)
        .map_err(|error| format!("starter supplier electricity: {error:?}"))?;
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: LOCATION_ID.into(),
            active: true,
            authority_revision: 1,
            effective_at: world.state().time,
        })
        .map_err(|error| format!("starter public location: {error:?}"))?;

    let mut snap = world.snapshot();
    if world.chain_resource_manifest().world_id == "unbound" {
        snap.chain_resource_manifest = world.chain_resource_manifest().clone();
        snap.latest_chain_resource_delta = None;
    }
    let now = snap.state.time;
    let mut journal = world.journal().clone();
    let mut next_id = snap.last_event_id;
    let mut push_tail = |body: WorldEventBody| -> Result<(), String> {
        next_id = next_id
            .checked_add(1)
            .ok_or("starter genesis event id overflow")?;
        journal.events.push(WorldEvent {
            id: next_id,
            time: now,
            caused_by: None,
            body,
        });
        Ok(())
    };
    let mut spatial = snap
        .state
        .spatial_beacon_registry()
        .map_err(|e| format!("starter spatial registry: {e:?}"))?;
    let mut subsurface = snap
        .state
        .subsurface_discovery_registry()
        .map_err(|e| format!("starter subsurface registry: {e:?}"))?;
    let subsurface_rv = match subsurface.rule_version {
        active @ SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 { .. } => Some(active),
        SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled if MANIFEST_VER >= 2 => Some(
            SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
                rule_manifest_version: MANIFEST_VER,
            },
        ),
        SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled => None,
    };
    let site_seed = |site_id: &str, ver: u32| {
        let mut h = blake3::Hasher::new();
        h.update(b"oasis7.m4.subsurface_discovery.site_seed.v1:");
        h.update(&ver.to_le_bytes());
        h.update(site_id.as_bytes());
        u64::from_le_bytes(h.finalize().as_bytes()[..8].try_into().unwrap_or_default())
    };
    push_tail(WorldEventBody::Domain(
        DomainEvent::FactorySiteAuthorityUpdated {
            authority: FactorySiteAuthorityV1 {
                site_id: CIVIC_MICRO_DEPOT_SITE_ID.into(),
                location_id: LOCATION_ID.into(),
                owner_agent_id: SUPPLIER_ID.into(),
                authorized_agent_ids: vec![SUPPLIER_ID.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: now,
            },
        },
    ))?;
    spatial.site_environments.insert(
        CIVIC_MICRO_DEPOT_SITE_ID.into(),
        SiteFragmentEnvironmentBindingV1 {
            site_id: CIVIC_MICRO_DEPOT_SITE_ID.into(),
            location_id: LOCATION_ID.into(),
            fragment_id: Some("civic-micro-depot-fragment-0".into()),
            material: Metal,
            chunk_coord: ChunkCoord { x: 0, y: 0, z: 0 },
            is_micro_depot: true,
            manifest_version: MANIFEST_VER,
        },
    );
    if let Some(rv) = subsurface_rv
        && !subsurface.slots.contains_key(CIVIC_MICRO_DEPOT_SITE_ID)
        && let Some(sub_slot) = derive_subsurface_discovery_slot(
            site_seed(
                CIVIC_MICRO_DEPOT_SITE_ID,
                rv.active_manifest_version().unwrap_or(MANIFEST_VER),
            ),
            CIVIC_MICRO_DEPOT_SITE_ID,
            Metal,
            rv,
        )
    {
        subsurface
            .slots
            .insert(CIVIC_MICRO_DEPOT_SITE_ID.into(), sub_slot);
    }
    for (index, input) in slots.iter().enumerate() {
        let parcel_idx = index + 1;
        push_tail(WorldEventBody::Domain(
            DomainEvent::FactorySiteAuthorityUpdated {
                authority: FactorySiteAuthorityV1 {
                    site_id: input.site_id.clone(),
                    location_id: LOCATION_ID.into(),
                    owner_agent_id: SUPPLIER_ID.into(),
                    authorized_agent_ids: vec![SUPPLIER_ID.into()],
                    chunk_ready: true,
                    active: true,
                    authority_revision: 1,
                    registered_at: now,
                },
            },
        ))?;
        let (material, chunk_coord, _) = parcel_biome(parcel_idx);
        spatial.site_environments.insert(
            input.site_id.clone(),
            SiteFragmentEnvironmentBindingV1 {
                site_id: input.site_id.clone(),
                location_id: LOCATION_ID.into(),
                fragment_id: Some(format!("ordinary-starter-fragment-{parcel_idx}")),
                material,
                chunk_coord,
                is_micro_depot: false,
                manifest_version: MANIFEST_VER,
            },
        );
        if let Some(rv) = subsurface_rv
            && !subsurface.slots.contains_key(&input.site_id)
            && let Some(sub_slot) = derive_subsurface_discovery_slot(
                site_seed(
                    &input.site_id,
                    rv.active_manifest_version().unwrap_or(MANIFEST_VER),
                ),
                &input.site_id,
                material,
                rv,
            )
        {
            subsurface.slots.insert(input.site_id.clone(), sub_slot);
        }
        for (role, kind, electricity_amount) in facilities {
            push_tail(WorldEventBody::Domain(
                DomainEvent::FactoryConstructionPowerProfileUpdated {
                    profile: FactoryConstructionPowerProfileV1 {
                        factory_id: parcel_facility_id(role, parcel_idx),
                        factory_kind: kind.into(),
                        source_module_id: None,
                        electricity_amount,
                        mode: FactoryConstructionPowerMode::StartOnlySink,
                        authority_revision: 1,
                        active: true,
                    },
                },
            ))?;
        }
    }
    let mut spatial_scratch = snap.state.clone();
    let spatial_bytes = spatial_scratch.store_spatial_beacon_registry(&spatial);
    push_tail(WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
        module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
        trace_id: format!("bind-site-fragment-env-frontier-batch-{now}"),
        state: spatial_bytes,
    }))?;
    if let Some(rv) = subsurface_rv {
        subsurface.rule_version = rv;
        push_tail(WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: M4_SUBSURFACE_DISCOVERY_STATE_KEY.into(),
            trace_id: format!("subsurface-seed-frontier-batch-{now}"),
            state: subsurface.encode_bytes(),
        }))?;
    }
    *world = if let Some(auth) = world.devlocal_participant_authority().cloned() {
        World::from_snapshot_with_devlocal_participant_authority(snap, journal, auth)
    } else {
        World::from_snapshot_with_release_security_policy(
            snap,
            journal,
            world.release_security_policy().clone(),
        )
    }
    .map_err(|error| format!("starter genesis batch replay: {error:?}"))?;
    world
        .step()
        .map_err(|error| format!("starter inventory boundary: {error:?}"))?;
    Ok(OrdinaryStarterPoolV1 {
        profile_id: ORDINARY_STARTER_PROFILE_ID.into(),
        supplier_agent_id: SUPPLIER_ID.into(),
        location_id: LOCATION_ID.into(),
        slots,
        supplier_materials,
        supplier_electricity,
    })
}

/// Publication follows genesis identity derivation, avoiding a self-referential
/// genesis hash. Both the finite inventory and this fixed rule are committed by
/// the explicit initializer before any participant can enter.
pub fn publish(world: &mut World, pool: &OrdinaryStarterPoolV1) -> Result<(), String> {
    if pool.profile_id != ORDINARY_STARTER_PROFILE_ID
        || pool.supplier_agent_id != SUPPLIER_ID
        || pool.location_id != LOCATION_ID
        || pool.slots.len() != SLOT_COUNT
    {
        return Err("ordinary starter initialization profile mismatch".into());
    }
    let binding = world
        .ordinary_starter_status(None)
        .world_binding
        .ok_or("ordinary starter requires a bound world genesis")?;
    let offer = world
        .state()
        .ordinary_starter_offer_with_batches(
            ORDINARY_STARTER_PROFILE_ID,
            SUPPLIER_ID,
            &binding,
            &pool.slots,
            INPUT_BATCHES,
            world.state().time,
        )
        .map_err(|error| format!("starter offer preparation: {error:?}"))?;
    world
        .publish_ordinary_starter_offer(offer)
        .map_err(|error| format!("starter offer publication: {error:?}"))?;
    world
        .step()
        .map_err(|error| format!("starter publication boundary: {error:?}"))?;
    Ok(())
}
