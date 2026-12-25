//! Authoritative `MountedCapabilitySlot` mounting/wear-out state machine,
//! `OutputContainerSpec` main/byproduct backpressure admission prechecks, and
//! conservation-verified `ClearByproductToSink` / `BackfillSlagSubgrade`
//! dual-clearance reducers (`§6.9`, `REQ-WR-PE-001`).

use oasis7_agent_api::world_action::{
    CapabilityBackpressureRegistryV1, CapabilityCommissionedReceiptV1, CapabilityHostTarget,
    CapabilityItemKind, DEFAULT_SENSOR_PACK_BONUS_TTL_TICKS, DEFAULT_TRANSIT_PROFILE_HARD_CAP,
    DroneServiceWearReceiptV1, M4_CAPABILITY_BACKPRESSURE_STATE_KEY, MICRO_DEPOT_DEFAULT_DATA_COST,
    MICRO_DEPOT_FACTORY_CORE_REQUIRED, MODULE_RACK_EXPANDED_CONCURRENT_JOBS,
    MicroDepotDeployedReceiptV1, MicroDepotDeploymentReadinessV1, MountedCapabilitySlot,
    MountedCapabilityStatus, OutputContainerSpec, SourceAssessmentFreshnessViewV1,
    commissioned_capability_sink_ledger,
};

use super::colocated_handoff::{LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint};
use super::industry_transition::PreparedMaterialTransfer;
use super::*;
use crate::world::pure_helpers::MATERIAL_TRANSFER_MAX_INFLIGHT;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ResolvedSpatialScope {
    pub(super) location_id: String,
    pub(super) site_id: Option<String>,
    pub(super) owner_agent_id: String,
    pub(super) authorized_agent_ids: Vec<String>,
}

impl ResolvedSpatialScope {
    fn allows_write_by(&self, agent_id: &str) -> bool {
        self.owner_agent_id == agent_id
            || self
                .authorized_agent_ids
                .iter()
                .any(|candidate| candidate == agent_id)
    }
}

pub(super) fn ledger_balance(state: &WorldState, ledger: &MaterialLedgerId, kind: &str) -> i64 {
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

pub(super) fn deterministic_sub_transfer_id(
    base_action_id: ActionId,
    domain_salt: u64,
    request_id: &str,
) -> ActionId {
    let mut hash = blake3::Hasher::new();
    hash.update(b"oasis7.m4.capability_backpressure.transfer_id.v1:");
    hash.update(&base_action_id.to_le_bytes());
    hash.update(&domain_salt.to_le_bytes());
    hash.update(request_id.as_bytes());
    let bytes = hash.finalize();
    let mut raw = [0u8; 8];
    raw.copy_from_slice(&bytes.as_bytes()[..8]);
    u64::from_le_bytes(raw) | (1u64 << 62)
}

pub(super) fn resolve_ledger_scope_for_write(
    state: &WorldState,
    operator_agent_id: &str,
    ledger: &MaterialLedgerId,
) -> Result<ResolvedSpatialScope, String> {
    match resolve_ledger_spatial_endpoint(state, ledger) {
        LedgerSpatialEndpoint::Active {
            location_id,
            site_id,
            owner_agent_id,
            authorized_agent_ids,
        } => {
            let scope = ResolvedSpatialScope {
                location_id,
                site_id,
                owner_agent_id,
                authorized_agent_ids,
            };
            if !scope.allows_write_by(operator_agent_id) {
                return Err(format!(
                    "operator {operator_agent_id} lacks write authority on ledger {ledger:?}"
                ));
            }
            Ok(scope)
        }
        LedgerSpatialEndpoint::Inactive { reason } => Err(format!(
            "ledger {ledger:?} spatial authority inactive: {reason}"
        )),
        LedgerSpatialEndpoint::Unconfigured => Err(format!(
            "ledger {ledger:?} has no active spatial authority configured"
        )),
    }
}

pub(super) fn resolve_host_target_scope_for_write(
    state: &WorldState,
    operator_agent_id: &str,
    host_target: &CapabilityHostTarget,
) -> Result<ResolvedSpatialScope, String> {
    match host_target {
        CapabilityHostTarget::Site { site_id } => resolve_ledger_scope_for_write(
            state,
            operator_agent_id,
            &MaterialLedgerId::site(site_id),
        ),
        CapabilityHostTarget::Agent { agent_id } => {
            if !state.agents.contains_key(agent_id) {
                return Err(format!("host target agent not found: {agent_id}"));
            }
            resolve_ledger_scope_for_write(
                state,
                operator_agent_id,
                &MaterialLedgerId::agent(agent_id),
            )
        }
        CapabilityHostTarget::Factory { factory_id } => {
            if state.retired_factory_ids.contains(factory_id) {
                return Err(format!("host target factory is retired: {factory_id}"));
            }
            let Some(factory) = state.factories.get(factory_id) else {
                return Err(format!("host target factory not found: {factory_id}"));
            };
            let mut scope = resolve_ledger_scope_for_write(
                state,
                operator_agent_id,
                &MaterialLedgerId::factory(factory_id),
            )?;
            if scope.site_id.is_none() && !factory.site_id.trim().is_empty() {
                scope.site_id = Some(factory.site_id.clone());
            }
            Ok(scope)
        }
        CapabilityHostTarget::LogisticsRoute { route_id } => {
            let Some(route) = state.logistics_routes.get(route_id) else {
                return Err(format!("host target logistics route not found: {route_id}"));
            };
            if !route.available {
                return Err(format!(
                    "host target logistics route unavailable: {route_id}"
                ));
            }
            let mut origin_scope =
                resolve_ledger_scope_for_write(state, operator_agent_id, &route.from_ledger)?;
            if !route.owner_agent_id.trim().is_empty() && route.owner_agent_id != operator_agent_id
            {
                let also_route_authorized = origin_scope.allows_write_by(operator_agent_id)
                    && origin_scope.owner_agent_id == route.owner_agent_id;
                if !also_route_authorized {
                    return Err(format!(
                        "operator {operator_agent_id} lacks write authority on route {route_id}"
                    ));
                }
                origin_scope.owner_agent_id = route.owner_agent_id.clone();
            }
            Ok(origin_scope)
        }
    }
}

fn drone_slot_matches_transit(
    state: &WorldState,
    slot: &MountedCapabilitySlot,
    requester_agent_id: &str,
    from_ledger: &MaterialLedgerId,
    route_id: Option<&str>,
    route_ids: &[String],
) -> bool {
    if slot.kind != CapabilityItemKind::LogisticsDrone || !slot.is_active() {
        return false;
    }
    match &slot.host_target {
        CapabilityHostTarget::LogisticsRoute {
            route_id: slot_route,
        } => {
            route_id == Some(slot_route.as_str())
                || route_ids.iter().any(|candidate| candidate == slot_route)
        }
        CapabilityHostTarget::Agent { agent_id } => agent_id == requester_agent_id,
        CapabilityHostTarget::Site { site_id } => match from_ledger {
            MaterialLedgerId::Site(from_site) => from_site == site_id,
            MaterialLedgerId::Factory(factory_id) => state
                .factories
                .get(factory_id)
                .is_some_and(|factory| &factory.site_id == site_id),
            MaterialLedgerId::Agent(agent_id) => {
                let agent_loc = state
                    .agent_location_authorities
                    .get(agent_id)
                    .filter(|auth| auth.active)
                    .map(|auth| auth.location_id.as_str());
                let site_loc = state
                    .factory_site_authorities
                    .get(site_id)
                    .filter(|auth| auth.active)
                    .map(|auth| auth.location_id.as_str());
                agent_loc.is_some() && agent_loc == site_loc && slot.owner_id == requester_agent_id
            }
            MaterialLedgerId::World => slot.owner_id == requester_agent_id,
        },
        CapabilityHostTarget::Factory { .. } => false,
    }
}

fn sensor_slot_matches_scope(
    state: &WorldState,
    slot: &MountedCapabilitySlot,
    observer_agent_id: &str,
    target_scope_id: &str,
) -> bool {
    if slot.kind != CapabilityItemKind::SensorPack || !slot.is_active() {
        return false;
    }
    match &slot.host_target {
        CapabilityHostTarget::Agent { agent_id } => agent_id == observer_agent_id,
        CapabilityHostTarget::Site { site_id } => {
            if site_id == target_scope_id {
                return true;
            }
            state
                .factory_site_authorities
                .get(site_id)
                .filter(|auth| auth.active)
                .is_some_and(|auth| auth.location_id == target_scope_id)
        }
        CapabilityHostTarget::Factory { factory_id } => {
            if factory_id == target_scope_id {
                return true;
            }
            state.factories.get(factory_id).is_some_and(|factory| {
                factory.site_id == target_scope_id
                    || factory.site_location_id.as_deref() == Some(target_scope_id)
            })
        }
        CapabilityHostTarget::LogisticsRoute { .. } => false,
    }
}

impl WorldState {
    /// Decode the persisted [`CapabilityBackpressureRegistryV1`] from `module_states`,
    /// returning an empty default registry on legacy snapshots without the entry.
    pub fn capability_backpressure_registry(
        &self,
    ) -> Result<CapabilityBackpressureRegistryV1, WorldError> {
        let Some(bytes) = self.module_states.get(M4_CAPABILITY_BACKPRESSURE_STATE_KEY) else {
            return Ok(CapabilityBackpressureRegistryV1::default());
        };
        CapabilityBackpressureRegistryV1::decode_bytes(bytes)
            .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })
    }

    /// Persist [`CapabilityBackpressureRegistryV1`] into `module_states` and return
    /// the canonical serialized bytes (also used by `WorldEventBody::ModuleStateUpdated`).
    pub fn store_capability_backpressure_registry(
        &mut self,
        registry: &CapabilityBackpressureRegistryV1,
    ) -> Vec<u8> {
        let encoded = registry.encode_bytes();
        self.module_states.insert(
            M4_CAPABILITY_BACKPRESSURE_STATE_KEY.to_string(),
            encoded.clone(),
        );
        encoded
    }

    /// Configure or replace an explicit [`OutputContainerSpec`] on `factory_id`.
    pub fn set_factory_output_container_spec(
        &mut self,
        factory_id: &str,
        spec: OutputContainerSpec,
    ) -> Result<Vec<u8>, WorldError> {
        if factory_id.trim().is_empty() {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "output container factory_id cannot be empty".into(),
            });
        }
        if spec.max_distinct_slots == 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "output container max_distinct_slots must be >= 1 for factory {factory_id}"
                ),
            });
        }
        let mut registry = self.capability_backpressure_registry()?;
        registry
            .output_container_specs
            .insert(factory_id.to_string(), spec);
        Ok(self.store_capability_backpressure_registry(&registry))
    }

    /// Return all active mounted `LogisticsDrone` slots applicable to a transit request.
    ///
    /// Unmounted `logistics_drone` integers sitting in `material_ledgers` are completely ignored.
    pub fn active_mounted_drones_for_transit(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
    ) -> Vec<MountedCapabilitySlot> {
        let Ok(registry) = self.capability_backpressure_registry() else {
            return Vec::new();
        };
        registry
            .mounted_slots
            .values()
            .filter(|slot| {
                drone_slot_matches_transit(
                    self,
                    slot,
                    requester_agent_id,
                    from_ledger,
                    route_id,
                    &[],
                )
            })
            .cloned()
            .collect()
    }

    /// Effective concurrent material transit cap (`min(profile_hard_cap, base_cap + active_mounted_drones)`).
    ///
    /// Holding `logistics_drone = 5` unmounted in `material_ledgers` yields `0` bonus (`cap == 2`).
    pub fn effective_material_transit_cap(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
        profile_hard_cap: usize,
    ) -> usize {
        let active_drones = self
            .active_mounted_drones_for_transit(requester_agent_id, from_ledger, route_id)
            .len();
        let hard_cap = profile_hard_cap.max(MATERIAL_TRANSFER_MAX_INFLIGHT);
        MATERIAL_TRANSFER_MAX_INFLIGHT
            .saturating_add(active_drones)
            .min(hard_cap)
    }

    /// Effective concurrent transit cap under [`DEFAULT_TRANSIT_PROFILE_HARD_CAP`].
    pub fn effective_default_material_transit_cap(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
    ) -> usize {
        self.effective_default_material_transit_cap_for_routes(
            requester_agent_id,
            from_ledger,
            route_id,
            &[],
        )
    }

    /// Effective concurrent transit cap matching either legacy `route_id` or multi-hop `route_ids`.
    pub fn effective_default_material_transit_cap_for_routes(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
        route_ids: &[String],
    ) -> usize {
        let active_drones = self.count_active_mounted_drones_for_routes(
            requester_agent_id,
            from_ledger,
            route_id,
            route_ids,
        );
        let hard_cap = DEFAULT_TRANSIT_PROFILE_HARD_CAP.max(MATERIAL_TRANSFER_MAX_INFLIGHT);
        MATERIAL_TRANSFER_MAX_INFLIGHT
            .saturating_add(active_drones)
            .min(hard_cap)
    }

    /// Zero-allocation variant accepting a route-ID predicate closure.
    pub fn effective_default_material_transit_cap_with_route_matcher(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
        mut route_matches: impl FnMut(&str) -> bool,
    ) -> usize {
        let Ok(registry) = self.capability_backpressure_registry() else {
            return MATERIAL_TRANSFER_MAX_INFLIGHT;
        };
        let active_drones = registry
            .mounted_slots
            .values()
            .filter(|slot| {
                if slot.kind != CapabilityItemKind::LogisticsDrone || !slot.is_active() {
                    return false;
                }
                match &slot.host_target {
                    CapabilityHostTarget::LogisticsRoute {
                        route_id: slot_route,
                    } => {
                        route_id == Some(slot_route.as_str()) || route_matches(slot_route.as_str())
                    }
                    _ => drone_slot_matches_transit(
                        self,
                        slot,
                        requester_agent_id,
                        from_ledger,
                        route_id,
                        &[],
                    ),
                }
            })
            .count();
        let hard_cap = DEFAULT_TRANSIT_PROFILE_HARD_CAP.max(MATERIAL_TRANSFER_MAX_INFLIGHT);
        MATERIAL_TRANSFER_MAX_INFLIGHT
            .saturating_add(active_drones)
            .min(hard_cap)
    }

    /// Count active mounted `LogisticsDrone` slots matching a transit's agent, source ledger, or routes.
    pub fn count_active_mounted_drones_for_routes(
        &self,
        requester_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        route_id: Option<&str>,
        route_ids: &[String],
    ) -> usize {
        let Ok(registry) = self.capability_backpressure_registry() else {
            return 0;
        };
        registry
            .mounted_slots
            .values()
            .filter(|slot| {
                drone_slot_matches_transit(
                    self,
                    slot,
                    requester_agent_id,
                    from_ledger,
                    route_id,
                    route_ids,
                )
            })
            .count()
    }

    /// Consume `1` `remaining_service_units` on an applicable active mounted `LogisticsDrone`
    /// upon completed distance-bearing transit delivery (`distance_km > 0`), auto-retiring the
    /// slot when `remaining_service_units` reaches `0`.
    ///
    /// Idempotent by `transit.job_id` across snapshot restore and tail replay.
    pub fn consume_mounted_drone_service_unit_for_transit(
        &mut self,
        transit: &MaterialTransitJobState,
        now: WorldTime,
    ) -> Result<Option<(DroneServiceWearReceiptV1, Vec<u8>)>, WorldError> {
        if transit.distance_km <= 0 {
            return Ok(None);
        }
        let mut registry = self.capability_backpressure_registry()?;
        if let Some(existing) = registry.drone_wear_receipts.get(&transit.job_id).cloned() {
            let encoded = registry.encode_bytes();
            return Ok(Some((existing, encoded)));
        }
        let selected_slot_id = registry
            .mounted_slots
            .iter()
            .find(|(_, slot)| {
                drone_slot_matches_transit(
                    self,
                    slot,
                    &transit.requester_agent_id,
                    &transit.from_ledger,
                    transit.route_id.as_deref(),
                    &transit.route_ids,
                )
            })
            .map(|(slot_id, _)| slot_id.clone());
        let Some(slot_id) = selected_slot_id else {
            return Ok(None);
        };
        let slot = registry
            .mounted_slots
            .get_mut(&slot_id)
            .expect("selected mounted drone slot");
        let before = slot.remaining_service_units;
        let after = before.saturating_sub(1);
        slot.remaining_service_units = after;
        let retired = after == 0;
        if retired {
            slot.status = MountedCapabilityStatus::Retired {
                retired_at_tick: now,
                reason: format!("service_units_exhausted_on_transit:{}", transit.job_id),
            };
        }
        let receipt = DroneServiceWearReceiptV1 {
            transit_job_id: transit.job_id,
            slot_id,
            remaining_service_units_before: before,
            remaining_service_units_after: after,
            retired,
            settled_at_tick: now,
        };
        registry
            .drone_wear_receipts
            .insert(transit.job_id, receipt.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok(Some((receipt, encoded)))
    }

    /// Evaluate `source_assessment` freshness TTL and spatial hazard forecast read
    /// eligibility (`§6.9.1`). Unmounted `sensor_pack` inventory yields zero bonus.
    pub fn evaluate_source_assessment_freshness(
        &self,
        observer_agent_id: &str,
        target_scope_id: &str,
        assessed_tick: u64,
        base_ttl_ticks: u64,
    ) -> SourceAssessmentFreshnessViewV1 {
        let active_sensor_pack_slots = self
            .capability_backpressure_registry()
            .map(|registry| {
                registry
                    .mounted_slots
                    .values()
                    .filter(|slot| {
                        sensor_slot_matches_scope(self, slot, observer_agent_id, target_scope_id)
                    })
                    .count()
            })
            .unwrap_or(0);
        let sensor_bonus_ttl_ticks = if active_sensor_pack_slots > 0 {
            DEFAULT_SENSOR_PACK_BONUS_TTL_TICKS
        } else {
            0
        };
        let fresh_until_tick = assessed_tick
            .saturating_add(base_ttl_ticks)
            .saturating_add(sensor_bonus_ttl_ticks);
        SourceAssessmentFreshnessViewV1 {
            observer_agent_id: observer_agent_id.to_string(),
            target_scope_id: target_scope_id.to_string(),
            assessed_tick,
            base_ttl_ticks,
            sensor_bonus_ttl_ticks,
            fresh_until_tick,
            is_fresh_at_current_tick: self.time <= fresh_until_tick,
            active_sensor_pack_slots,
            hazard_forecast_eligible: active_sensor_pack_slots > 0,
        }
    }

    /// Whether `observer_agent_id` is authorized to read `CrisisInstanceV2` forecast
    /// window projections for `target_scope_id` (`within_base_radius || mounted SensorPack`).
    pub fn is_hazard_forecast_readable(
        &self,
        observer_agent_id: &str,
        target_scope_id: &str,
        within_base_radius: bool,
    ) -> bool {
        if within_base_radius {
            return true;
        }
        self.evaluate_source_assessment_freshness(observer_agent_id, target_scope_id, self.time, 0)
            .hazard_forecast_eligible
    }

    /// Effective concurrent recipe job slots for `factory_id`, applying an active
    /// mounted `ModuleRack` (`1 -> 2`) while ignoring unmounted `module_rack` inventory.
    /// Conservation-safe staging ledger for mid-flight shrunk output container buffers.
    pub fn factory_output_buffer_ledger(factory_id: &str) -> MaterialLedgerId {
        MaterialLedgerId::site(format!("output-buffer:{factory_id}"))
    }

    /// Whether `ledger` is a reserved internal M4 capability/backpressure system ledger
    /// (`output-buffer:<factory_id>`, `__m4_commissioned_capability_sink__`,
    /// `waste-sink:<site_id>`, or `subgrade-sink:<site_id>`).
    pub fn is_reserved_capability_backpressure_ledger(ledger: &MaterialLedgerId) -> bool {
        let MaterialLedgerId::Site(site_id) = ledger else {
            return false;
        };
        site_id == oasis7_agent_api::world_action::COMMISSIONED_CAPABILITY_SINK_SITE_ID
            || site_id.starts_with("output-buffer:")
            || site_id.starts_with(oasis7_agent_api::world_action::WASTE_SINK_SITE_PREFIX)
            || site_id.starts_with(oasis7_agent_api::world_action::SUBGRADE_SINK_SITE_PREFIX)
            || site_id.starts_with(
                oasis7_agent_api::spatial_beacon::ESCROW_BEACON_MATERIAL_CUSTODY_PREFIX,
            )
            || site_id.starts_with("__conflict_checkpoint_supply__:")
    }

    /// Check whether any factory currently holds overflow outputs in `buffer_held_outputs`.
    pub fn has_any_held_factory_outputs(&self) -> bool {
        if !self
            .module_states
            .contains_key(M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            return false;
        }
        self.capability_backpressure_registry()
            .is_ok_and(|reg| !reg.buffer_held_outputs.is_empty())
    }

    /// Check whether any factory currently holds overflow outputs targeting `ledger`.
    pub fn has_held_factory_outputs_for_ledger(&self, ledger: &MaterialLedgerId) -> bool {
        if !self
            .module_states
            .contains_key(M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            return false;
        }
        self.capability_backpressure_registry().is_ok_and(|reg| {
            reg.buffer_held_outputs
                .values()
                .any(|held| &held.output_ledger == ledger)
        })
    }

    /// Check whether `factory_id` has an explicit [`OutputContainerSpec`] configured.
    pub fn has_factory_output_container_spec(&self, factory_id: &str) -> bool {
        if !self
            .module_states
            .contains_key(M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            return false;
        }
        self.capability_backpressure_registry()
            .is_ok_and(|reg| reg.output_container_specs.contains_key(factory_id))
    }

    /// Verify that `operator_agent_id` holds write authority to configure `factory_id`'s container.
    pub fn authorize_factory_output_container_update(
        &self,
        operator_agent_id: &str,
        factory_id: &str,
    ) -> Result<(), WorldError> {
        resolve_host_target_scope_for_write(
            self,
            operator_agent_id,
            &CapabilityHostTarget::Factory {
                factory_id: factory_id.to_string(),
            },
        )
        .map(|_| ())
        .map_err(|reason| WorldError::ResourceBalanceInvalid { reason })
    }

    pub fn effective_factory_concurrent_job_slots(&self, factory_id: &str) -> u16 {
        let Some(factory) = self.factories.get(factory_id) else {
            return 0;
        };
        self.effective_factory_concurrent_job_slots_for_base(factory_id, factory.spec.recipe_slots)
    }

    /// Effective concurrent recipe job slots given a preloaded `base_slots` count.
    pub fn effective_factory_concurrent_job_slots_for_base(
        &self,
        factory_id: &str,
        base_slots: u16,
    ) -> u16 {
        if base_slots == 0 {
            return 0;
        }
        if !self
            .module_states
            .contains_key(M4_CAPABILITY_BACKPRESSURE_STATE_KEY)
        {
            return base_slots;
        }
        let has_mounted_rack = self
            .capability_backpressure_registry()
            .map(|registry| {
                registry.mounted_slots.values().any(|slot| {
                    slot.kind == CapabilityItemKind::ModuleRack
                        && slot.is_active()
                        && matches!(
                            &slot.host_target,
                            CapabilityHostTarget::Factory {
                                factory_id: slot_factory_id
                            } if slot_factory_id == factory_id
                        )
                })
            })
            .unwrap_or(false);
        if has_mounted_rack {
            base_slots.max(MODULE_RACK_EXPANDED_CONCURRENT_JOBS)
        } else {
            base_slots
        }
    }

    /// Validate joint `FactoryCore` BOM + `Data` prerequisite for `micro_depot` deployment.
    ///
    /// Never substitutes `FactoryCore` for `Data` or waives `upkeep`.
    pub fn validate_micro_depot_deployment_prerequisites(
        &self,
        operator_agent_id: &str,
        site_id: &str,
        consume_ledger: &MaterialLedgerId,
        required_data_cost: i64,
    ) -> MicroDepotDeploymentReadinessV1 {
        let effective_data_required = if required_data_cost <= 0 {
            MICRO_DEPOT_DEFAULT_DATA_COST
        } else {
            required_data_cost
        };
        let data_available = self
            .agents
            .get(operator_agent_id)
            .map(|cell| cell.state.resources.get(ResourceKind::Data))
            .unwrap_or(0);
        let factory_core_in_ledger = ledger_balance(
            self,
            consume_ledger,
            CapabilityItemKind::FactoryCore.material_kind(),
        );
        let active_mounted_factory_core_slots = self
            .capability_backpressure_registry()
            .map(|registry| {
                registry
                    .mounted_slots
                    .values()
                    .filter(|slot| {
                        slot.kind == CapabilityItemKind::FactoryCore
                            && slot.is_active()
                            && matches!(
                                &slot.host_target,
                                CapabilityHostTarget::Site {
                                    site_id: target_site
                                } if target_site == site_id
                            )
                    })
                    .count()
            })
            .unwrap_or(0);

        let mut location_id = None;
        let mut blocking_reason = None;

        if !self.agents.contains_key(operator_agent_id) {
            blocking_reason = Some(format!("operator agent not found: {operator_agent_id}"));
        } else {
            match (
                resolve_ledger_scope_for_write(self, operator_agent_id, consume_ledger),
                resolve_host_target_scope_for_write(
                    self,
                    operator_agent_id,
                    &CapabilityHostTarget::Site {
                        site_id: site_id.to_string(),
                    },
                ),
            ) {
                (Ok(consume_scope), Ok(site_scope)) => {
                    location_id = Some(site_scope.location_id.clone());
                    if consume_scope.location_id != site_scope.location_id {
                        blocking_reason = Some(format!(
                            "consume_ledger ({}) is not co-located with site {} ({})",
                            consume_scope.location_id, site_id, site_scope.location_id
                        ));
                    }
                }
                (Err(err), _) | (_, Err(err)) => {
                    blocking_reason = Some(err);
                }
            }
        }

        if blocking_reason.is_none()
            && active_mounted_factory_core_slots == 0
            && factory_core_in_ledger < MICRO_DEPOT_FACTORY_CORE_REQUIRED
        {
            blocking_reason = Some(format!(
                "micro_depot requires {} factory_core (mounted or in co-located consume_ledger), available={}",
                MICRO_DEPOT_FACTORY_CORE_REQUIRED, factory_core_in_ledger
            ));
        }
        if blocking_reason.is_none() && data_available < effective_data_required {
            blocking_reason = Some(format!(
                "micro_depot requires {} Data alongside factory_core (never waived), available={}",
                effective_data_required, data_available
            ));
        }

        MicroDepotDeploymentReadinessV1 {
            operator_agent_id: operator_agent_id.to_string(),
            site_id: site_id.to_string(),
            location_id,
            consume_ledger: consume_ledger.clone(),
            factory_core_in_ledger,
            active_mounted_factory_core_slots,
            factory_core_required: MICRO_DEPOT_FACTORY_CORE_REQUIRED,
            data_available,
            data_required: effective_data_required,
            upkeep_exempt: false,
            can_deploy: blocking_reason.is_none(),
            blocking_reason,
        }
    }

    /// Execute atomic single-transaction `CommissionCapability`:
    /// verifies write authority and co-location between `consume_ledger` and `host_target`,
    /// enforces target slot capacity and compatibility, atomically deducts `1` physical item
    /// into [`commissioned_capability_sink_ledger`], installs [`MountedCapabilitySlot`],
    /// and records an idempotent [`CapabilityCommissionedReceiptV1`].
    #[expect(
        clippy::too_many_arguments,
        reason = "Atomic capability commissioning binds the full request identity and target tuple."
    )]
    pub fn execute_commission_capability(
        &mut self,
        action_id: ActionId,
        request_id: &str,
        operator_agent_id: &str,
        consume_ledger: &MaterialLedgerId,
        host_target: &CapabilityHostTarget,
        kind: CapabilityItemKind,
        service_units_override: Option<u32>,
        now: WorldTime,
    ) -> Result<(CapabilityCommissionedReceiptV1, DomainEvent, Vec<u8>), WorldError> {
        let invalid = |reason: String| WorldError::ResourceBalanceInvalid { reason };
        if request_id.trim().is_empty() {
            return Err(invalid(
                "commission_capability request_id cannot be empty".into(),
            ));
        }
        let mut registry = self.capability_backpressure_registry()?;
        let requested_service_units =
            service_units_override.unwrap_or_else(|| kind.default_service_units());
        if let Some(existing) = registry.commissioned_receipts.get(request_id).cloned() {
            let matches = existing.operator_agent_id == operator_agent_id
                && existing.consume_ledger == *consume_ledger
                && existing.host_target == *host_target
                && existing.kind == kind
                && existing.remaining_service_units == requested_service_units;
            if !matches {
                return Err(invalid(format!(
                    "commission_capability request_id conflict: {request_id}"
                )));
            }
            let event = DomainEvent::MaterialTransferred {
                transfer_id: Some(existing.transfer_id),
                requester_agent_id: existing.operator_agent_id.clone(),
                from_ledger: existing.consume_ledger.clone(),
                to_ledger: commissioned_capability_sink_ledger(),
                kind: existing.consumed_material_kind.clone(),
                amount: existing.consumed_amount,
                distance_km: 0,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            };
            let encoded = registry.encode_bytes();
            return Ok((existing, event, encoded));
        }

        if !self.agents.contains_key(operator_agent_id) {
            return Err(WorldError::AgentNotFound {
                agent_id: operator_agent_id.to_string(),
            });
        }
        if !host_target.accepts_item_kind(kind) {
            return Err(invalid(format!(
                "capability item {:?} cannot be mounted on target {:?}",
                kind, host_target
            )));
        }
        let consume_scope = resolve_ledger_scope_for_write(self, operator_agent_id, consume_ledger)
            .map_err(invalid)?;
        let target_scope =
            resolve_host_target_scope_for_write(self, operator_agent_id, host_target)
                .map_err(invalid)?;
        if consume_scope.location_id != target_scope.location_id {
            return Err(invalid(format!(
                "commission_capability requires co-location: consume_ledger={} vs host_target={}",
                consume_scope.location_id, target_scope.location_id
            )));
        }

        let active_same_kind_on_target = registry
            .mounted_slots
            .values()
            .filter(|slot| {
                slot.is_active() && slot.kind == kind && &slot.host_target == host_target
            })
            .count();
        let max_slots = host_target.max_active_slots_for_kind(kind);
        if active_same_kind_on_target >= max_slots {
            return Err(invalid(format!(
                "mounted capability slot cap reached on {}: active={active_same_kind_on_target} max={max_slots}",
                host_target.canonical_target_key()
            )));
        }

        let remaining_service_units =
            service_units_override.unwrap_or_else(|| kind.default_service_units());
        if remaining_service_units == 0 {
            return Err(invalid(
                "commission_capability service_units must be >= 1".into(),
            ));
        }

        let material_kind = kind.material_kind();
        let available = ledger_balance(self, consume_ledger, material_kind);
        if available < 1 {
            return Err(invalid(format!(
                "insufficient `{material_kind}` in consume_ledger: need=1 available={available}"
            )));
        }

        let transfer_id = deterministic_sub_transfer_id(action_id, 0xC011_CA90, request_id);
        let transfer_event = DomainEvent::MaterialTransferred {
            transfer_id: Some(transfer_id),
            requester_agent_id: operator_agent_id.to_string(),
            from_ledger: consume_ledger.clone(),
            to_ledger: commissioned_capability_sink_ledger(),
            kind: material_kind.to_string(),
            amount: 1,
            distance_km: 0,
            priority: MaterialTransitPriority::Standard,
            route_id: None,
        };
        let prepared_transfer = PreparedMaterialTransfer::prepare(self, &transfer_event, now)?;

        registry.next_slot_ordinal = registry.next_slot_ordinal.saturating_add(1);
        let slot_id = format!(
            "cap-slot-{}-{}-{}",
            kind.material_kind(),
            registry.next_slot_ordinal,
            action_id
        );
        let receipt_id = format!("cap-commissioned:{request_id}");
        let slot = MountedCapabilitySlot {
            slot_id: slot_id.clone(),
            owner_id: target_scope.owner_agent_id.clone(),
            host_target: host_target.clone(),
            kind,
            status: MountedCapabilityStatus::Active,
            remaining_service_units,
            commissioned_at_tick: now,
            source_receipt_id: receipt_id.clone(),
        };
        let receipt = CapabilityCommissionedReceiptV1 {
            receipt_id,
            request_id: request_id.to_string(),
            transfer_id,
            slot_id: slot_id.clone(),
            owner_id: target_scope.owner_agent_id,
            operator_agent_id: operator_agent_id.to_string(),
            consume_ledger: consume_ledger.clone(),
            host_target: host_target.clone(),
            kind,
            consumed_material_kind: material_kind.to_string(),
            consumed_amount: 1,
            remaining_service_units,
            location_id: target_scope.location_id,
            commissioned_at_tick: now,
        };

        // Install atomic state transition after all validations succeeded.
        prepared_transfer.install(self);
        registry.mounted_slots.insert(slot_id, slot);
        registry
            .commissioned_receipts
            .insert(request_id.to_string(), receipt.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((receipt, transfer_event, encoded))
    }

    /// Execute atomic `micro_depot` deployment jointly consuming `1` `FactoryCore`
    /// (from an active mounted `FactoryCore` slot at `site_id`, or directly from
    /// co-located `consume_ledger`) AND `Data` (`data_cost > 0`, never waived).
    #[expect(
        clippy::too_many_arguments,
        reason = "Joint BOM + Data micro_depot deployment binds facility, site, and request identities."
    )]
    pub fn execute_deploy_micro_depot_with_factory_core(
        &mut self,
        action_id: ActionId,
        request_id: &str,
        facility_id: &str,
        operator_agent_id: &str,
        site_id: &str,
        consume_ledger: &MaterialLedgerId,
        data_cost_override: Option<i64>,
        now: WorldTime,
    ) -> Result<(MicroDepotDeployedReceiptV1, Option<DomainEvent>, Vec<u8>), WorldError> {
        let invalid = |reason: String| WorldError::ResourceBalanceInvalid { reason };
        if request_id.trim().is_empty() || facility_id.trim().is_empty() {
            return Err(invalid(
                "micro_depot request_id and facility_id must be non-empty".into(),
            ));
        }
        let mut registry = self.capability_backpressure_registry()?;
        let requested_data_cost = data_cost_override.unwrap_or(MICRO_DEPOT_DEFAULT_DATA_COST);
        if let Some(existing) = registry.micro_depot_receipts.get(request_id).cloned() {
            let matches = existing.facility_id == facility_id
                && existing.operator_agent_id == operator_agent_id
                && existing.site_id == site_id
                && existing.consume_ledger == *consume_ledger
                && existing.data_cost_paid == requested_data_cost;
            if !matches {
                return Err(invalid(format!(
                    "micro_depot request_id conflict: {request_id}"
                )));
            }
            let encoded = registry.encode_bytes();
            return Ok((existing, None, encoded));
        }

        let data_cost = data_cost_override.unwrap_or(MICRO_DEPOT_DEFAULT_DATA_COST);
        if data_cost <= 0 {
            return Err(invalid(format!(
                "micro_depot Data cost cannot be waived (got {data_cost})"
            )));
        }
        let readiness = self.validate_micro_depot_deployment_prerequisites(
            operator_agent_id,
            site_id,
            consume_ledger,
            data_cost,
        );
        if !readiness.can_deploy {
            return Err(invalid(readiness.blocking_reason.unwrap_or_else(|| {
                "micro_depot deployment prerequisites unmet".into()
            })));
        }
        let site_scope = resolve_host_target_scope_for_write(
            self,
            operator_agent_id,
            &CapabilityHostTarget::Site {
                site_id: site_id.to_string(),
            },
        )
        .map_err(invalid)?;

        // Prefer consuming an active mounted FactoryCore slot at site_id; otherwise
        // atomically transfer 1 factory_core from co-located consume_ledger.
        let mounted_slot_id = registry
            .mounted_slots
            .iter()
            .find(|(_, slot)| {
                slot.kind == CapabilityItemKind::FactoryCore
                    && slot.is_active()
                    && matches!(
                        &slot.host_target,
                        CapabilityHostTarget::Site {
                            site_id: target_site
                        } if target_site == site_id
                    )
            })
            .map(|(slot_id, _)| slot_id.clone());

        let (prepared_transfer, transfer_event, consumed_from_ledger) = if mounted_slot_id.is_some()
        {
            (None, None, 0)
        } else {
            let transfer_id = deterministic_sub_transfer_id(action_id, 0xFC02_DE90, request_id);
            let event = DomainEvent::MaterialTransferred {
                transfer_id: Some(transfer_id),
                requester_agent_id: operator_agent_id.to_string(),
                from_ledger: consume_ledger.clone(),
                to_ledger: commissioned_capability_sink_ledger(),
                kind: CapabilityItemKind::FactoryCore.material_kind().to_string(),
                amount: MICRO_DEPOT_FACTORY_CORE_REQUIRED,
                distance_km: 0,
                priority: MaterialTransitPriority::Standard,
                route_id: None,
            };
            let prepared = PreparedMaterialTransfer::prepare(self, &event, now)?;
            (
                Some(prepared),
                Some(event),
                MICRO_DEPOT_FACTORY_CORE_REQUIRED,
            )
        };

        let mut updated_operator = self
            .agents
            .get(operator_agent_id)
            .expect("verified operator agent")
            .clone();
        updated_operator
            .state
            .resources
            .remove(ResourceKind::Data, data_cost)
            .map_err(|err| invalid(format!("micro_depot Data debit failed: {err:?}")))?;
        updated_operator.last_active = now;
        let next_treasury_data = self
            .resources
            .get(&ResourceKind::Data)
            .copied()
            .unwrap_or(0)
            .checked_add(data_cost)
            .ok_or_else(|| invalid("world treasury data overflow".into()))?;

        if let Some(prepared) = prepared_transfer {
            prepared.install(self);
        }
        if let Some(ref slot_id) = mounted_slot_id
            && let Some(slot) = registry.mounted_slots.get_mut(slot_id)
        {
            slot.remaining_service_units = 0;
            slot.status = MountedCapabilityStatus::Retired {
                retired_at_tick: now,
                reason: format!("bound_to_micro_depot:{facility_id}"),
            };
        }
        self.agents
            .insert(operator_agent_id.to_string(), updated_operator);
        self.resources
            .insert(ResourceKind::Data, next_treasury_data);

        let receipt = MicroDepotDeployedReceiptV1 {
            receipt_id: format!("micro-depot:{request_id}"),
            request_id: request_id.to_string(),
            facility_id: facility_id.to_string(),
            site_id: site_id.to_string(),
            location_id: site_scope.location_id,
            owner_id: site_scope.owner_agent_id,
            operator_agent_id: operator_agent_id.to_string(),
            consume_ledger: consume_ledger.clone(),
            consumed_mounted_slot_id: mounted_slot_id,
            factory_core_consumed_from_ledger: consumed_from_ledger,
            data_cost_paid: data_cost,
            upkeep_required: true,
            deployed_at_tick: now,
        };
        registry
            .micro_depot_receipts
            .insert(request_id.to_string(), receipt.clone());
        let encoded = self.store_capability_backpressure_registry(&registry);
        Ok((receipt, transfer_event, encoded))
    }
}

#[path = "capability_backpressure_output.rs"]
mod output;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_backpressure_tests.rs"]
mod tests;
