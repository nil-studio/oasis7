//! Authoritative `WorldState` reducers and read projections for:
//! 1. Asteroid `FragmentMaterialKind` yield & radiation durability decay `M` lookup (`§6.11.1`);
//! 2. Spatially anchored `CrisisInstanceV2` with `lead_ticks` zero-loss forecast,
//!    base-radius vs mounted-`SensorPack` visibility gating, and active-window
//!    route-loss / power-attenuation modifiers (`§6.11.2`);
//! 3. Bounded site/`micro_depot` `EscrowBeaconSlot` single-fill CAS settlement (`§6.11.3`);
//! 4. Versioned `ConflictCheckpointSupplyPool` (`<= 4 KiB` / `<= 128 KiB`) physical
//!    sustainment, `DefenderHoldsStatusQuo`, and non-participant isolation (`§5.9`).
// dark: #9840
pub use oasis7_agent_api::conflict_logistics::*;
pub use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_geometry::{
    CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM, ChunkCoord,
};
use serde::Deserialize;

use crate::error::WorldError;
use crate::state::WorldState;
use crate::state::colocated_handoff::{LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint};
use crate::types::{ActionId, MaterialLedgerId, WorldTime};

pub mod checkpoint_pool;
pub mod escrow_beacon;

pub use checkpoint_pool::*;
pub use escrow_beacon::*;

const CAPABILITY_BACKPRESSURE_MODULE_KEY: &str = "m4.capability_backpressure.v1";

#[derive(Debug, Deserialize)]
struct CompatCapabilityRegistryView {
    #[serde(default)]
    mounted_slots: std::collections::BTreeMap<String, CompatMountedSlotView>,
}

#[derive(Debug, Deserialize)]
struct CompatMountedSlotView {
    owner_id: String,
    host_target: serde_json::Value,
    kind: String,
    #[serde(default)]
    status: serde_json::Value,
    #[serde(default)]
    remaining_service_units: u32,
}

impl CompatMountedSlotView {
    fn is_active(&self) -> bool {
        if self.remaining_service_units == 0 {
            return false;
        }
        match self.status.get("state").and_then(|v| v.as_str()) {
            Some("active") => true,
            Some(_) => false,
            None => self.status.as_str() == Some("active") || self.status.is_null(),
        }
    }
    fn matches_observer_sensor(&self, state: &WorldState, observer_agent_id: &str) -> bool {
        if self.kind != "sensor_pack" || !self.is_active() {
            return false;
        }
        let target_kind = self
            .host_target
            .get("target_kind")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        match target_kind {
            "agent" => {
                self.host_target.get("agent_id").and_then(|v| v.as_str()) == Some(observer_agent_id)
            }
            "site" => {
                if self.owner_id == observer_agent_id {
                    return true;
                }
                let Some(site_id) = self.host_target.get("site_id").and_then(|v| v.as_str()) else {
                    return false;
                };
                state
                    .factory_site_authorities
                    .get(site_id)
                    .is_some_and(|auth| {
                        auth.active
                            && (auth.owner_agent_id == observer_agent_id
                                || auth
                                    .authorized_agent_ids
                                    .iter()
                                    .any(|id| id == observer_agent_id))
                    })
            }
            "factory" => {
                if self.owner_id == observer_agent_id {
                    return true;
                }
                let Some(factory_id) = self.host_target.get("factory_id").and_then(|v| v.as_str())
                else {
                    return false;
                };
                state
                    .factories
                    .get(factory_id)
                    .is_some_and(|f| f.builder_agent_id == observer_agent_id)
            }
            _ => false,
        }
    }
    fn matches_checkpoint_logistics_drone(
        &self,
        state: &WorldState,
        participant_agent_id: &str,
        checkpoint_site_id: &str,
    ) -> bool {
        if self.kind != "logistics_drone"
            || !self.is_active()
            || self.owner_id != participant_agent_id
        {
            return false;
        }
        let Some(cp_loc) = state
            .factory_site_authorities
            .get(checkpoint_site_id)
            .filter(|a| a.active)
            .map(|a| a.location_id.as_str())
        else {
            return false;
        };
        match self.host_target.get("target_kind").and_then(|v| v.as_str()).unwrap_or_default() {
            "site" => self.host_target.get("site_id").and_then(|v| v.as_str()) == Some(checkpoint_site_id),
            "factory" => self.host_target.get("factory_id").and_then(|v| v.as_str()).and_then(|id| state.factories.get(id)).is_some_and(|f| f.site_id == checkpoint_site_id),
            "agent" => self.host_target.get("agent_id").and_then(|v| v.as_str()) == Some(participant_agent_id)
                && state.agent_location_authorities.get(participant_agent_id).is_some_and(|a| a.active && a.effective_at <= state.time && a.location_id == cp_loc),
            "logistics_route" => self.host_target.get("route_id").or_else(|| self.host_target.get("logistics_route_id")).and_then(|v| v.as_str()).and_then(|id| state.logistics_routes.get(id)).is_some_and(|r| {
                r.available && matches!(resolve_ledger_spatial_endpoint(state, &r.to_ledger), LedgerSpatialEndpoint::Active { location_id, .. } if location_id == cp_loc)
            }),
            _ => false,
        }
    }
}

pub(crate) fn invalid_state(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

pub(crate) fn ledger_material_balance(
    state: &WorldState,
    ledger: &MaterialLedgerId,
    kind: &str,
) -> i64 {
    let row = if ledger == &MaterialLedgerId::World {
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .filter(|balances| !balances.is_empty())
            .or(Some(&state.materials))
    } else {
        state.material_ledgers.get(ledger)
    };
    row.and_then(|balances| balances.get(kind))
        .copied()
        .unwrap_or(0)
}

pub(crate) fn deterministic_beacon_transfer_id(
    base_action_id: ActionId,
    domain_salt: u64,
    request_id: &str,
) -> ActionId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.m4.spatial_beacon_transfer_id.v1:");
    hasher.update(&base_action_id.to_le_bytes());
    hasher.update(&domain_salt.to_le_bytes());
    hasher.update(request_id.as_bytes());
    let digest = hasher.finalize();
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&digest.as_bytes()[..8]);
    u64::from_le_bytes(raw) | (1u64 << 61)
}

pub(crate) fn chunk_from_geo_pos(pos: oasis7_agent_api::world_action::GeoPos) -> ChunkCoord {
    ChunkCoord {
        x: pos.x_cm.div_euclid(CHUNK_SIZE_X_CM) as i32,
        y: pos.y_cm.div_euclid(CHUNK_SIZE_Y_CM) as i32,
        z: pos.z_cm.div_euclid(CHUNK_SIZE_Z_CM) as i32,
    }
}

pub(crate) fn chebyshev_chunk_distance(a: ChunkCoord, b: ChunkCoord) -> i32 {
    let dx = (a.x as i64 - b.x as i64).abs();
    let dy = (a.y as i64 - b.y as i64).abs();
    let dz = (a.z as i64 - b.z as i64).abs();
    dx.max(dy).max(dz).min(i32::MAX as i64) as i32
}

impl WorldState {
    pub fn spatial_beacon_registry(&self) -> Result<SpatialBeaconRegistryV1, WorldError> {
        let Some(bytes) = self.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) else {
            return Ok(SpatialBeaconRegistryV1::default());
        };
        SpatialBeaconRegistryV1::decode_bytes(bytes).map_err(invalid_state)
    }
    pub fn store_spatial_beacon_registry(&mut self, registry: &SpatialBeaconRegistryV1) -> Vec<u8> {
        let encoded = registry.encode_bytes();
        self.module_states
            .insert(M4_SPATIAL_BEACON_STATE_KEY.to_string(), encoded.clone());
        encoded
    }
    pub fn conflict_logistics_registry(&self) -> Result<ConflictLogisticsRegistryV1, WorldError> {
        let Some(bytes) = self.module_states.get(CONFLICT_LOGISTICS_STATE_KEY) else {
            return Ok(ConflictLogisticsRegistryV1::default());
        };
        ConflictLogisticsRegistryV1::decode_bytes(bytes).map_err(invalid_state)
    }
    pub fn store_conflict_logistics_registry(
        &mut self,
        registry: &ConflictLogisticsRegistryV1,
    ) -> Vec<u8> {
        let encoded = registry.encode_bytes();
        self.module_states
            .insert(CONFLICT_LOGISTICS_STATE_KEY.to_string(), encoded.clone());
        encoded
    }
    pub fn bind_site_fragment_environment(
        &mut self,
        binding: SiteFragmentEnvironmentBindingV1,
    ) -> Result<Vec<u8>, WorldError> {
        if binding.site_id.trim().is_empty() || binding.location_id.trim().is_empty() {
            return Err(invalid_state(
                "site_id and location_id must be non-empty for fragment environment binding",
            ));
        }
        let mut registry = self.spatial_beacon_registry()?;
        registry
            .site_environments
            .insert(binding.site_id.clone(), binding);
        Ok(self.store_spatial_beacon_registry(&registry))
    }
    pub fn site_fragment_industrial_profile(
        &self,
        site_id: &str,
    ) -> FragmentMaterialIndustrialProfileV1 {
        let material = self
            .spatial_beacon_registry()
            .ok()
            .and_then(|reg| reg.site_environments.get(site_id).map(|b| b.material))
            .unwrap_or(FragmentMaterialKind::Silicate);
        fragment_material_industrial_profile(material)
    }
    pub fn site_ore_yield_bps(&self, site_id: &str, kind_or_recipe: &str) -> u32 {
        let material = self
            .spatial_beacon_registry()
            .ok()
            .and_then(|reg| reg.site_environments.get(site_id).map(|b| b.material))
            .unwrap_or(FragmentMaterialKind::Silicate);
        ore_yield_bps_for_fragment_material(material, kind_or_recipe)
    }
    pub fn site_periodic_ambient_decay_ppm(&self, site_id: &str, now: WorldTime) -> i64 {
        let (material, site_chunk) = self
            .spatial_beacon_registry()
            .ok()
            .and_then(|reg| {
                reg.site_environments
                    .get(site_id)
                    .map(|b| (b.material, Some(b.chunk_coord)))
            })
            .unwrap_or((FragmentMaterialKind::Silicate, None));
        let base_ppm = material.periodic_ambient_decay_ppm();
        let Some(chunk) = site_chunk else {
            return base_ppm;
        };
        let wear_bps = self.active_chunk_wear_multiplier_bps(chunk, now);
        ((base_ppm as i128)
            .saturating_mul(wear_bps as i128)
            .saturating_add(9_999)
            / 10_000)
            .clamp(base_ppm as i128, 1_000_000) as i64
    }
    pub fn register_mounted_sensor_pack(
        &mut self,
        slot_id: impl Into<String>,
        owner_agent_id: impl Into<String>,
        site_id: Option<String>,
        now: WorldTime,
    ) -> Result<Vec<u8>, WorldError> {
        let slot_id = slot_id.into();
        let owner_agent_id = owner_agent_id.into();
        if slot_id.trim().is_empty() || owner_agent_id.trim().is_empty() {
            return Err(invalid_state(
                "mounted sensor_pack slot_id and owner_agent_id must be non-empty",
            ));
        }
        let mut registry = self.spatial_beacon_registry()?;
        registry.mounted_sensor_packs.insert(
            slot_id.clone(),
            MountedSensorCapabilityRecordV1 {
                slot_id,
                owner_agent_id,
                site_id,
                active: true,
                commissioned_at_tick: now,
            },
        );
        Ok(self.store_spatial_beacon_registry(&registry))
    }
    pub fn observer_has_active_mounted_sensor_pack(&self, observer_agent_id: &str) -> bool {
        if let Ok(reg) = self.spatial_beacon_registry()
            && reg
                .mounted_sensor_packs
                .values()
                .any(|slot| slot.active && slot.owner_agent_id == observer_agent_id)
        {
            return true;
        }
        if let Some(bytes) = self.module_states.get(CAPABILITY_BACKPRESSURE_MODULE_KEY)
            && !bytes.is_empty()
            && let Ok(cap_reg) = serde_json::from_slice::<CompatCapabilityRegistryView>(bytes)
                .or_else(|_| serde_cbor::from_slice::<CompatCapabilityRegistryView>(bytes))
            && cap_reg
                .mounted_slots
                .values()
                .any(|slot| slot.matches_observer_sensor(self, observer_agent_id))
        {
            return true;
        }
        false
    }
    pub fn register_spatial_crisis_v2(
        &mut self,
        mut crisis: CrisisInstanceV2,
        now: WorldTime,
    ) -> Result<Vec<u8>, WorldError> {
        let validated = CrisisInstanceV2::new_checked(
            crisis.crisis_id.clone(),
            crisis.kind.clone(),
            crisis.severity,
            crisis.anchor.clone(),
            crisis.forecast_tick,
            crisis.min_lead_ticks,
            crisis.active_from_tick,
            crisis.active_until_tick,
            crisis.modifier,
            now,
        )
        .map_err(invalid_state)?;
        crisis.status = validated.status;
        crisis.min_lead_ticks = validated.min_lead_ticks;
        let mut registry = self.spatial_beacon_registry()?;
        if registry.spatial_crises_v2.contains_key(&crisis.crisis_id) {
            return Err(invalid_state(format!(
                "spatial crisis `{}` already exists",
                crisis.crisis_id
            )));
        }
        registry
            .spatial_crises_v2
            .insert(crisis.crisis_id.clone(), crisis);
        Ok(self.store_spatial_beacon_registry(&registry))
    }
    pub fn advance_spatial_crises_to_tick(
        &mut self,
        now: WorldTime,
    ) -> Result<Vec<u8>, WorldError> {
        let mut registry = self.spatial_beacon_registry()?;
        for crisis in registry.spatial_crises_v2.values_mut() {
            crisis.status = crisis.phase_at_tick(now);
        }
        Ok(self.store_spatial_beacon_registry(&registry))
    }
    pub fn resolve_spatial_crisis_v2(
        &mut self,
        crisis_id: &str,
        resolver_agent_id: &str,
        now: WorldTime,
    ) -> Result<Vec<u8>, WorldError> {
        let mut registry = self.spatial_beacon_registry()?;
        let Some(crisis) = registry.spatial_crises_v2.get_mut(crisis_id) else {
            return Err(invalid_state(format!(
                "spatial crisis `{crisis_id}` not found"
            )));
        };
        crisis.status = SpatialCrisisStatusV2::Resolved;
        crisis.resolved_by_agent_id = Some(resolver_agent_id.to_string());
        crisis.resolved_at_tick = Some(now);
        Ok(self.store_spatial_beacon_registry(&registry))
    }
    fn observer_chunks_and_locations(
        &self,
        observer_agent_id: &str,
        registry: &SpatialBeaconRegistryV1,
    ) -> (Vec<ChunkCoord>, Vec<String>, Vec<String>) {
        let mut chunks = Vec::new();
        let mut locations = Vec::new();
        let mut sites = Vec::new();
        if let Some(auth) = self
            .agent_location_authorities
            .get(observer_agent_id)
            .filter(|a| a.active && a.effective_at <= self.time)
        {
            locations.push(auth.location_id.clone());
        }
        if let Some(cell) = self.agents.get(observer_agent_id) {
            chunks.push(chunk_from_geo_pos(cell.state.pos));
        }
        for (site_id, auth) in &self.factory_site_authorities {
            if auth.active
                && (auth.owner_agent_id == observer_agent_id
                    || auth
                        .authorized_agent_ids
                        .iter()
                        .any(|id| id == observer_agent_id))
            {
                sites.push(site_id.clone());
                if !locations.contains(&auth.location_id) {
                    locations.push(auth.location_id.clone());
                }
            }
        }
        for env in registry.site_environments.values() {
            if (sites.contains(&env.site_id) || locations.contains(&env.location_id))
                && !chunks.contains(&env.chunk_coord)
            {
                chunks.push(env.chunk_coord);
            }
        }
        (chunks, locations, sites)
    }
    fn anchor_within_base_observation_radius(
        &self,
        anchor: &SpatialCrisisAnchor,
        observer_chunks: &[ChunkCoord],
        observer_locations: &[String],
        base_radius_chunks: i32,
    ) -> bool {
        match anchor {
            SpatialCrisisAnchor::Chunk(target_chunk) => observer_chunks
                .iter()
                .any(|c| chebyshev_chunk_distance(*c, *target_chunk) <= base_radius_chunks.max(0)),
            SpatialCrisisAnchor::LogisticsEdge(edge_id) => {
                let Some(route) = self.logistics_routes.get(edge_id) else {
                    return false;
                };
                for ledger in [&route.from_ledger, &route.to_ledger] {
                    if let LedgerSpatialEndpoint::Active { location_id, .. } =
                        resolve_ledger_spatial_endpoint(self, ledger)
                        && observer_locations.contains(&location_id)
                    {
                        return true;
                    }
                }
                false
            }
        }
    }
    pub fn project_visible_spatial_crises_for_agent(
        &self,
        observer_agent_id: &str,
        now: WorldTime,
        base_radius_chunks: i32,
    ) -> Vec<SpatialCrisisForecastProjectionV1> {
        let Ok(registry) = self.spatial_beacon_registry() else {
            return Vec::new();
        };
        let has_sensor_pack = self.observer_has_active_mounted_sensor_pack(observer_agent_id);
        let (observer_chunks, observer_locations, observer_sites) =
            self.observer_chunks_and_locations(observer_agent_id, &registry);
        let mut spare_hardware_parts = ledger_material_balance(
            self,
            &MaterialLedgerId::agent(observer_agent_id),
            "hardware_part",
        );
        for site_id in &observer_sites {
            spare_hardware_parts = spare_hardware_parts.saturating_add(ledger_material_balance(
                self,
                &MaterialLedgerId::site(site_id),
                "hardware_part",
            ));
        }
        let owner_electricity = self
            .agents
            .get(observer_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
            .unwrap_or(0);
        let mut out = Vec::new();
        for crisis in registry.spatial_crises_v2.values() {
            let phase = crisis.phase_at_tick(now);
            if !matches!(
                phase,
                SpatialCrisisStatusV2::Forecast | SpatialCrisisStatusV2::Active
            ) {
                continue;
            }
            let in_base_radius = self.anchor_within_base_observation_radius(
                &crisis.anchor,
                &observer_chunks,
                &observer_locations,
                base_radius_chunks,
            );
            let visibility_source = if in_base_radius {
                CrisisForecastVisibilitySource::BaseObservationRadius
            } else if has_sensor_pack {
                CrisisForecastVisibilitySource::MountedSensorPack
            } else {
                continue;
            };
            let duration = crisis
                .active_until_tick
                .saturating_sub(crisis.active_from_tick);
            let recommended_parts = i64::from(crisis.severity.max(1));
            let recommended_elec = (duration as i64).saturating_mul(2).max(6);
            let covers =
                spare_hardware_parts >= recommended_parts && owner_electricity >= recommended_elec;
            let recommended_action = if covers {
                "local_reserve_sufficient_hold_or_reroute".to_string()
            } else if spare_hardware_parts < recommended_parts {
                "stock_hardware_part_at_site_or_micro_depot".to_string()
            } else {
                "preserve_safety_electricity_margin_or_reroute".to_string()
            };
            out.push(SpatialCrisisForecastProjectionV1 {
                crisis_id: crisis.crisis_id.clone(),
                kind: crisis.kind.clone(),
                severity: crisis.severity,
                anchor: crisis.anchor.clone(),
                phase,
                forecast_tick: crisis.forecast_tick,
                active_from_tick: crisis.active_from_tick,
                active_until_tick: crisis.active_until_tick,
                remaining_lead_ticks: crisis.remaining_lead_ticks(now),
                expected_active_duration_ticks: duration,
                future_or_active_modifier: crisis.modifier,
                current_tick_inflicts_loss: matches!(phase, SpatialCrisisStatusV2::Active),
                visibility_source,
                local_stop_loss_preflight: LocalStopLossPreflightV1 {
                    hardware_parts_available: spare_hardware_parts,
                    hardware_parts_recommended: recommended_parts,
                    owner_electricity_available: owner_electricity,
                    safety_electricity_recommended: recommended_elec,
                    covers_impact_window: covers,
                    recommended_action,
                },
            });
        }
        out
    }
    fn active_chunk_wear_multiplier_bps(&self, chunk: ChunkCoord, now: WorldTime) -> u32 {
        let Ok(registry) = self.spatial_beacon_registry() else {
            return 10_000;
        };
        let mut max_bps = 10_000u32;
        for crisis in registry.spatial_crises_v2.values() {
            if matches!(crisis.anchor, SpatialCrisisAnchor::Chunk(c) if c == chunk) {
                let eff = crisis.effective_modifier_at_tick(now);
                max_bps = max_bps.max(eff.ambient_wear_multiplier_bps);
            }
        }
        max_bps
    }
    pub fn effective_transit_loss_bps_with_spatial_crises(
        &self,
        base_loss_bps: i64,
        distance_km: i64,
        route_ids: &[String],
        endpoint_chunks: &[ChunkCoord],
        now: WorldTime,
    ) -> i64 {
        if distance_km <= 0 {
            return base_loss_bps.max(0);
        }
        let Ok(registry) = self.spatial_beacon_registry() else {
            return base_loss_bps.max(0);
        };
        let mut mult_bps = 10_000u64;
        let mut surcharge_per_km = 0u64;
        for crisis in registry.spatial_crises_v2.values() {
            let eff = crisis.effective_modifier_at_tick(now);
            if eff == CrisisRuleModifier::identity() {
                continue;
            }
            let touches = match &crisis.anchor {
                SpatialCrisisAnchor::LogisticsEdge(edge_id) => {
                    route_ids.iter().any(|rid| rid == edge_id)
                }
                SpatialCrisisAnchor::Chunk(chunk) => endpoint_chunks.contains(chunk),
            };
            if touches {
                mult_bps = mult_bps.max(u64::from(eff.route_loss_multiplier_bps));
                surcharge_per_km =
                    surcharge_per_km.saturating_add(u64::from(eff.route_loss_surcharge_bps_per_km));
            }
        }
        let scaled = (base_loss_bps.max(0) as i128)
            .saturating_mul(mult_bps as i128)
            .saturating_add(9_999)
            / 10_000;
        let surcharge = (distance_km as i128).saturating_mul(surcharge_per_km as i128);
        scaled.saturating_add(surcharge).clamp(0, 10_000) as i64
    }
    pub fn effective_power_output_with_spatial_crises(
        &self,
        site_id: &str,
        gross_output_per_tick: i64,
        now: WorldTime,
    ) -> i64 {
        if gross_output_per_tick <= 0 {
            return 0;
        }
        let Ok(registry) = self.spatial_beacon_registry() else {
            return gross_output_per_tick;
        };
        let Some(site_chunk) = registry
            .site_environments
            .get(site_id)
            .map(|env| env.chunk_coord)
        else {
            return gross_output_per_tick;
        };
        let mut max_attenuation_bps = 0u32;
        for crisis in registry.spatial_crises_v2.values() {
            if matches!(crisis.anchor, SpatialCrisisAnchor::Chunk(c) if c == site_chunk) {
                let eff = crisis.effective_modifier_at_tick(now);
                max_attenuation_bps = max_attenuation_bps.max(eff.power_attenuation_bps);
            }
        }
        if max_attenuation_bps == 0 {
            return gross_output_per_tick;
        }
        let keep_bps = 10_000u32.saturating_sub(max_attenuation_bps.min(10_000));
        ((gross_output_per_tick as i128).saturating_mul(keep_bps as i128) / 10_000)
            .clamp(0, gross_output_per_tick as i128) as i64
    }
    pub fn has_spatial_beacon_registry(&self) -> bool {
        self.module_states.contains_key(M4_SPATIAL_BEACON_STATE_KEY)
    }
    pub fn has_conflict_logistics_registry(&self) -> bool {
        self.module_states
            .contains_key(CONFLICT_LOGISTICS_STATE_KEY)
    }
    pub fn site_ambient_wear_factor_bps(&self, site_id: &str, now: WorldTime) -> u32 {
        if !self.has_spatial_beacon_registry() {
            return 10_000;
        }
        let Ok(registry) = self.spatial_beacon_registry() else {
            return 10_000;
        };
        let Some(binding) = registry.site_environments.get(site_id) else {
            return 10_000;
        };
        let m = binding.material.ambient_decay_multiplier_m();
        let crisis_wear_bps = self.active_chunk_wear_multiplier_bps(binding.chunk_coord, now);
        m.saturating_mul(crisis_wear_bps).max(10_000)
    }
    pub fn ledger_spatial_chunk(&self, ledger: &MaterialLedgerId) -> Option<ChunkCoord> {
        let registry = self.spatial_beacon_registry().ok()?;
        match ledger {
            MaterialLedgerId::Site(site_id) => registry
                .site_environments
                .get(site_id)
                .map(|b| b.chunk_coord),
            MaterialLedgerId::Factory(factory_id) => self
                .factories
                .get(factory_id)
                .and_then(|f| registry.site_environments.get(&f.site_id))
                .map(|b| b.chunk_coord),
            MaterialLedgerId::Agent(agent_id) => {
                if let Some(auth) = self
                    .agent_location_authorities
                    .get(agent_id)
                    .filter(|a| a.active && a.effective_at <= self.time)
                    && let Some(env) = registry
                        .site_environments
                        .values()
                        .find(|b| b.location_id == auth.location_id)
                {
                    return Some(env.chunk_coord);
                }
                self.agents
                    .get(agent_id)
                    .map(|cell| chunk_from_geo_pos(cell.state.pos))
            }
            MaterialLedgerId::World => None,
        }
    }
    pub fn effective_transit_loss_bps_per_km_for_transfer(
        &self,
        base_loss_bps_per_km: i64,
        from_ledger: &MaterialLedgerId,
        to_ledger: &MaterialLedgerId,
        route_ids: &[String],
        now: WorldTime,
    ) -> i64 {
        let base = base_loss_bps_per_km.max(0);
        if !self.has_spatial_beacon_registry() {
            return base;
        }
        let Ok(registry) = self.spatial_beacon_registry() else {
            return base;
        };
        if registry.spatial_crises_v2.is_empty() {
            return base;
        }
        let mut endpoint_chunks = Vec::with_capacity(2);
        for ledger in [from_ledger, to_ledger] {
            if let Some(chunk) = self.ledger_spatial_chunk(ledger)
                && !endpoint_chunks.contains(&chunk)
            {
                endpoint_chunks.push(chunk);
            }
        }
        let mut mult_bps = 10_000u64;
        let mut surcharge_per_km = 0u64;
        for crisis in registry.spatial_crises_v2.values() {
            let eff = crisis.effective_modifier_at_tick(now);
            if eff == CrisisRuleModifier::identity() {
                continue;
            }
            let touches = match &crisis.anchor {
                SpatialCrisisAnchor::LogisticsEdge(edge_id) => {
                    route_ids.iter().any(|rid| rid == edge_id)
                }
                SpatialCrisisAnchor::Chunk(chunk) => endpoint_chunks.contains(chunk),
            };
            if touches {
                mult_bps = mult_bps.max(u64::from(eff.route_loss_multiplier_bps));
                surcharge_per_km =
                    surcharge_per_km.saturating_add(u64::from(eff.route_loss_surcharge_bps_per_km));
            }
        }
        let scaled = ((base as i128)
            .saturating_mul(mult_bps as i128)
            .saturating_add(9_999))
            / 10_000;
        scaled
            .saturating_add(surcharge_per_km as i128)
            .clamp(0, 10_000) as i64
    }
    pub fn scale_site_mining_output_amount(
        &self,
        site_id: &str,
        recipe_id: &str,
        kind: &str,
        nominal_amount: i64,
    ) -> i64 {
        if nominal_amount <= 0 || !self.has_spatial_beacon_registry() {
            return nominal_amount;
        }
        let known_ore = matches!(
            kind,
            "iron_ore"
                | "copper_ore"
                | "silicate_ore"
                | "carbon_fuel"
                | "water_ice_fuel"
                | "resin_precursor"
        );
        if !known_ore && !recipe_id.contains("miner.extract_") {
            return nominal_amount;
        }
        let Ok(registry) = self.spatial_beacon_registry() else {
            return nominal_amount;
        };
        let Some(binding) = registry.site_environments.get(site_id) else {
            return nominal_amount;
        };
        let yield_bps = ore_yield_bps_for_fragment_material(
            binding.material,
            if known_ore { kind } else { recipe_id },
        );
        ((nominal_amount as i128).saturating_mul(yield_bps as i128) / 10_000) as i64
    }
    pub fn plan_site_power_plant_settlement_with_spatial_crises(
        &self,
        factory_id: &str,
        event_previous_durability_ppm: i64,
        event_next_durability_ppm: i64,
        reason: &str,
        now: WorldTime,
    ) -> crate::state::PowerPlantTickSettlementOutcome {
        let Some(factory) = self.factories.get(factory_id) else {
            return crate::state::PowerPlantTickSettlementOutcome::NotPowerPlant;
        };
        let owner_elec = self
            .agents
            .get(&factory.builder_agent_id)
            .map(|c| c.state.resources.get(ResourceKind::Electricity));
        let fuel_avail =
            oasis7_agent_api::world_quote::power_plant_generation_profile_for_spec(&factory.spec)
                .and_then(|p| p.fuel_input_per_tick)
                .map(|f| ledger_material_balance(self, &factory.input_ledger, &f.kind))
                .unwrap_or(0);
        let base = crate::state::plan_power_plant_periodic_settlement_from_parts(
            factory,
            factory.durability_ppm,
            event_previous_durability_ppm,
            event_next_durability_ppm,
            reason,
            owner_elec,
            fuel_avail,
        );
        let crate::state::PowerPlantTickSettlementOutcome::Credited(mut credit) = base else {
            return base;
        };
        let attenuated = self.effective_power_output_with_spatial_crises(
            &factory.site_id,
            credit.electricity_credited,
            now,
        );
        let Ok(after) = oasis7_agent_api::world_resource::checked_resource_add_v1(
            ResourceKind::Electricity,
            credit.electricity_before,
            attenuated,
        ) else {
            return crate::state::PowerPlantTickSettlementOutcome::StalledElectricityOverflow {
                owner_agent_id: credit.owner_agent_id,
                electricity_before: credit.electricity_before,
                attempted_credit: attenuated,
            };
        };
        credit.electricity_credited = attenuated;
        credit.electricity_after = after;
        crate::state::PowerPlantTickSettlementOutcome::Credited(credit)
    }
    pub fn active_mounted_logistics_drone_slot_ids(
        &self,
        participant_agent_id: &str,
        checkpoint_site_id: &str,
    ) -> Vec<String> {
        let Some(bytes) = self.module_states.get(CAPABILITY_BACKPRESSURE_MODULE_KEY) else {
            return Vec::new();
        };
        if bytes.is_empty() {
            return Vec::new();
        }
        let Ok(cap_reg) = serde_json::from_slice::<CompatCapabilityRegistryView>(bytes)
            .or_else(|_| serde_cbor::from_slice::<CompatCapabilityRegistryView>(bytes))
        else {
            return Vec::new();
        };
        cap_reg
            .mounted_slots
            .iter()
            .filter(|(_, slot)| {
                slot.matches_checkpoint_logistics_drone(
                    self,
                    participant_agent_id,
                    checkpoint_site_id,
                )
            })
            .map(|(slot_id, _)| slot_id.clone())
            .collect()
    }
    pub fn count_active_mounted_logistics_drone_units(
        &self,
        participant_agent_id: &str,
        checkpoint_site_id: &str,
    ) -> u32 {
        self.active_mounted_logistics_drone_slot_ids(participant_agent_id, checkpoint_site_id)
            .len() as u32
    }
}

#[cfg(test)]
mod tests;

pub fn settle_governed_conflict_bytes_for_due_war(
    conflict_bytes: &[u8],
    progress_bytes: Option<&[u8]>,
    war_id: &str,
    declared_at: WorldTime,
    now: WorldTime,
) -> Result<
    Option<(
        ConflictResolutionOutcomeV1,
        GovernedConflictInstanceV1,
        Vec<u8>,
    )>,
    WorldError,
> {
    if conflict_bytes.is_empty() {
        return Ok(None);
    }
    let mut tmp = WorldState::default();
    tmp.module_states.insert(
        CONFLICT_LOGISTICS_STATE_KEY.to_string(),
        conflict_bytes.to_vec(),
    );
    if !tmp
        .active_conflict_settlement_profile()
        .is_checkpoint_logistics_v1()
    {
        return Ok(None);
    }
    let reg = tmp.conflict_logistics_registry()?;
    let Some(inst) = reg.instances.get(war_id) else {
        return Ok(None);
    };
    let has_pending = inst
        .checkpoints
        .values()
        .any(|p| p.attacker_delivered_units > 0 || p.defender_delivered_units > 0);
    let last_settled = progress_bytes
        .and_then(|b| serde_json::from_slice::<BTreeMap<String, WorldTime>>(b).ok())
        .and_then(|m| m.get(war_id).copied())
        .unwrap_or(declared_at);
    if has_pending || last_settled < now {
        let _ = tmp.record_checkpoint_control_window(war_id)?;
    }
    let (resolution, encoded) = tmp.conclude_governed_conflict_instance(war_id)?;
    let concluded = tmp
        .conflict_logistics_registry()?
        .instances
        .get(war_id)
        .cloned()
        .ok_or_else(|| WorldError::ResourceBalanceInvalid {
            reason: format!("concluded governed conflict `{war_id}` missing"),
        })?;
    Ok(Some((resolution, concluded, encoded)))
}
