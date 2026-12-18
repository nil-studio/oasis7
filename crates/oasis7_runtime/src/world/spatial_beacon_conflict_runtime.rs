//! Runtime adapter wiring for M4 spatial hazard forecast (`CrisisInstanceV2`),
//! fragment material yield & radiation decay `M`, site/`micro_depot` escrow beacons
//! (`EscrowBeaconSlot` single-fill CAS), and versioned `ConflictCheckpointSupplyPool`
//! physical logistics settlement (`#9840`, default `War=Defer` preserved).
// dark: #9840
use super::World;
use super::economy::factory_depreciation::{self, FactoryDepreciation};
use super::war_settlement::{self, WarSpoils};
use crate::{
    ActionEnvelope, CausedBy, DomainEvent, FactoryState, MaterialLedgerId, MaterialTransitPriority,
    RejectReason, WarParticipantOutcome, WorldError, WorldEvent, WorldEventBody, WorldTime,
};
use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_abi::{MaterialStack, ModuleStateUpdate};
use oasis7_world_state::state::PowerPlantTickSettlementOutcome;
use oasis7_world_state::state::colocated_handoff::{
    LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint,
};
use std::collections::{BTreeMap, BTreeSet};
const CONFLICT_CHECKPOINT_ELECTRICITY_CUSTODY_AGENT_ID: &str =
    "__runtime_conflict_checkpoint_custody__";
const CONFLICT_WINDOW_PROGRESS_STATE_KEY: &str = "m4.conflict_logistics_window_progress.v1";
fn world_error_to_reject_reason(err: WorldError) -> RejectReason {
    match err {
        WorldError::AgentNotFound { agent_id } => RejectReason::AgentNotFound { agent_id },
        other => RejectReason::RuleDenied {
            notes: vec![format!("{other:?}")],
        },
    }
}
pub(in crate::world) fn prepare_site_factory_depreciation<'a>(
    world: &World,
    factory: &'a FactoryState,
    now: WorldTime,
    active_jobs: impl FnOnce() -> i64,
) -> Option<FactoryDepreciation<'a>> {
    factory_depreciation::for_factory_in_state(&world.state, factory, now, active_jobs)
}
impl World {
    pub(in crate::world) fn prepare_site_factory_depreciation_event_bodies(
        &self,
    ) -> Vec<WorldEventBody> {
        let now = self.state.time;
        let mut prepared = Vec::new();
        let mut factories: Vec<_> = self.state.factories.values().cloned().collect();
        factories.sort_by(|lhs, rhs| lhs.factory_id.cmp(&rhs.factory_id));
        let mut active_jobs_by_factory = BTreeMap::<String, i64>::new();
        for job in self.state.pending_recipe_jobs.values() {
            active_jobs_by_factory
                .entry(job.factory_id.clone())
                .and_modify(|count| *count = count.saturating_add(1))
                .or_insert(1);
        }
        self.add_manufacturing_factory_workload(&mut active_jobs_by_factory, now);
        for factory in factories {
            let Some(change) = prepare_site_factory_depreciation(self, &factory, now, || {
                active_jobs_by_factory
                    .get(factory.factory_id.as_str())
                    .copied()
                    .unwrap_or(0)
            }) else {
                continue;
            };
            prepared.push(WorldEventBody::Domain(
                DomainEvent::FactoryDurabilityChanged {
                    factory_id: change.factory_id.to_owned(),
                    previous_durability_ppm: change.previous_durability_ppm,
                    durability_ppm: change.durability_ppm,
                    reason: change.reason.to_owned(),
                },
            ));
        }
        prepared
    }
    fn append_module_state_registry_bytes(
        &mut self,
        module_key: &str,
        trace_id: String,
        encoded: Vec<u8>,
        caused_by: Option<CausedBy>,
    ) -> Result<(), WorldError> {
        if self
            .state
            .module_states
            .get(module_key)
            .is_some_and(|prev| prev == &encoded)
        {
            return Ok(());
        }
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: module_key.to_string(),
                trace_id,
                state: encoded,
            }),
            caused_by,
        )?;
        Ok(())
    }
    pub fn bind_site_fragment_environment(
        &mut self,
        binding: SiteFragmentEnvironmentBindingV1,
    ) -> Result<(), WorldError> {
        let mut staged = self.state.clone();
        let site_id = binding.site_id.clone();
        let encoded = staged.bind_site_fragment_environment(binding)?;
        self.append_module_state_registry_bytes(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("bind-site-fragment-env-{site_id}-{}", self.state.time),
            encoded,
            None,
        )
    }
    pub fn register_mounted_sensor_pack(
        &mut self,
        slot_id: impl Into<String>,
        owner_agent_id: impl Into<String>,
        site_id: Option<String>,
    ) -> Result<(), WorldError> {
        let slot_id = slot_id.into();
        let mut staged = self.state.clone();
        let encoded = staged.register_mounted_sensor_pack(
            slot_id.clone(),
            owner_agent_id,
            site_id,
            self.state.time,
        )?;
        self.append_module_state_registry_bytes(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("mount-sensor-pack-{slot_id}-{}", self.state.time),
            encoded,
            None,
        )
    }
    pub fn register_spatial_crisis_v2(
        &mut self,
        crisis: CrisisInstanceV2,
    ) -> Result<(), WorldError> {
        let crisis_id = crisis.crisis_id.clone();
        let mut staged = self.state.clone();
        let encoded = staged.register_spatial_crisis_v2(crisis, self.state.time)?;
        self.append_module_state_registry_bytes(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("register-spatial-crisis-{crisis_id}-{}", self.state.time),
            encoded,
            None,
        )
    }
    pub fn resolve_spatial_crisis_v2(
        &mut self,
        crisis_id: &str,
        resolver_agent_id: &str,
    ) -> Result<(), WorldError> {
        let mut staged = self.state.clone();
        let encoded =
            staged.resolve_spatial_crisis_v2(crisis_id, resolver_agent_id, self.state.time)?;
        self.append_module_state_registry_bytes(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("resolve-spatial-crisis-{crisis_id}-{}", self.state.time),
            encoded,
            None,
        )
    }
    pub fn visible_spatial_crises_for_agent(
        &self,
        observer_agent_id: &str,
        base_radius_chunks: i32,
    ) -> Vec<SpatialCrisisForecastProjectionV1> {
        self.state.project_visible_spatial_crises_for_agent(
            observer_agent_id,
            self.state.time,
            base_radius_chunks,
        )
    }
    pub fn readable_site_beacons_for_agent(
        &self,
        observer_agent_id: &str,
        base_radius_chunks: i32,
    ) -> Vec<ReadableSiteBeaconProjectionV1> {
        self.state.project_readable_site_beacons_for_agent(
            observer_agent_id,
            self.state.time,
            base_radius_chunks,
        )
    }
    pub fn site_beacon_fulfilled_receipts_for_party(
        &self,
        agent_id: &str,
    ) -> Vec<SiteBeaconFulfilledReceiptV1> {
        self.state
            .site_beacon_fulfilled_receipts_for_party(agent_id)
    }
    pub fn evaluate_site_mining_recipe_output(
        &self,
        site_id: &str,
        recipe_id: &str,
        nominal_produce: &[MaterialStack],
    ) -> Vec<MaterialStack> {
        nominal_produce
            .iter()
            .map(|stack| MaterialStack {
                kind: stack.kind.clone(),
                amount: self.state.scale_site_mining_output_amount(
                    site_id,
                    recipe_id,
                    &stack.kind,
                    stack.amount,
                ),
            })
            .filter(|stack| stack.amount > 0)
            .collect()
    }
    pub fn plan_power_plant_settlement_with_spatial_crises(
        &self,
        factory_id: &str,
        event_previous_durability_ppm: i64,
        event_next_durability_ppm: i64,
        reason: &str,
    ) -> PowerPlantTickSettlementOutcome {
        self.state
            .plan_site_power_plant_settlement_with_spatial_crises(
                factory_id,
                event_previous_durability_ppm,
                event_next_durability_ppm,
                reason,
                self.state.time,
            )
    }
    pub(crate) fn apply_site_beacon_body_action(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<bool, WorldError> {
        let Some((actor_id, parsed)) = decode_site_beacon_body_action(&envelope.action) else {
            return Ok(false);
        };
        let action_id = envelope.id;
        let actor_id = actor_id.to_string();
        if !self.state.agents.contains_key(&actor_id) {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id,
                    reason: RejectReason::AgentNotFound { agent_id: actor_id },
                }),
                Some(CausedBy::Action(action_id)),
            )?;
            return Ok(true);
        }
        let command = match parsed {
            Ok(cmd) => cmd,
            Err(err) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: RejectReason::RuleDenied { notes: vec![err] },
                    }),
                    Some(CausedBy::Action(action_id)),
                )?;
                return Ok(true);
            }
        };
        let mut candidate = self.state.clone();
        match candidate.execute_site_beacon_command(action_id, &actor_id, &command, self.state.time)
        {
            Ok((_outcome, domain_events, encoded_registry)) => {
                for ev in domain_events {
                    self.append_event(
                        WorldEventBody::Domain(ev),
                        Some(CausedBy::Action(action_id)),
                    )?;
                }
                self.append_module_state_registry_bytes(
                    M4_SPATIAL_BEACON_STATE_KEY,
                    format!("action-{action_id}-site-escrow-beacon"),
                    encoded_registry,
                    Some(CausedBy::Action(action_id)),
                )?;
                Ok(true)
            }
            Err(err) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id,
                        reason: world_error_to_reject_reason(err),
                    }),
                    Some(CausedBy::Action(action_id)),
                )?;
                Ok(true)
            }
        }
    }
    pub(in crate::world) fn process_spatial_beacon_tick_lifecycle(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<(), WorldError> {
        if !self.state.has_spatial_beacon_registry() {
            return Ok(());
        }
        let now = self.state.time;
        let mut staged = self.state.clone();
        let crisis_encoded = staged.advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&crisis_encoded) {
            self.append_module_state_registry_bytes(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-spatial-crisis-advance"),
                crisis_encoded,
                None,
            )?;
            if let Some(ev) = self.journal.events.last() {
                emitted.push(ev.clone());
            }
        }
        let mut expiry_staged = self.state.clone();
        let base_action_id = (1u64 << 60) | now.saturating_mul(256);
        let (expired_receipts, refund_events, beacon_encoded) =
            expiry_staged.expire_due_site_beacons(base_action_id, now)?;
        if !expired_receipts.is_empty() {
            for ev in refund_events {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                if let Some(last) = self.journal.events.last() {
                    emitted.push(last.clone());
                }
            }
            self.append_module_state_registry_bytes(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-site-beacon-expiry"),
                beacon_encoded,
                None,
            )?;
            if let Some(last) = self.journal.events.last() {
                emitted.push(last.clone());
            }
        }
        Ok(())
    }
    pub fn set_versioned_conflict_settlement_profile(
        &mut self,
        profile: ConflictSettlementProfileV1,
    ) -> Result<(), WorldError> {
        let mut staged = self.state.clone();
        let encoded = staged.set_versioned_conflict_settlement_profile(profile)?;
        self.append_module_state_registry_bytes(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-profile-{}", self.state.time),
            encoded,
            None,
        )
    }
    pub fn active_conflict_settlement_profile(&self) -> ConflictSettlementProfileV1 {
        self.state.active_conflict_settlement_profile()
    }
    pub(in crate::world) fn is_governed_conflict_war(&self, war_id: &str) -> bool {
        self.state.has_conflict_logistics_registry()
            && self
                .state
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
            && self
                .state
                .conflict_logistics_registry()
                .is_ok_and(|reg| reg.instances.contains_key(war_id))
    }
    pub fn open_governed_conflict_for_war(
        &mut self,
        war_id: &str,
        world_branch_id: &str,
        required_hold_windows_h: u32,
        checkpoint_site_ids: &[String],
        defender_hold_threshold: u64,
    ) -> Result<GovernedConflictInstanceV1, WorldError> {
        let Some(war) = self.state.wars.get(war_id).cloned() else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("active war `{war_id}` not found"),
            });
        };
        if !war.active {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("war `{war_id}` is not active"),
            });
        }
        let mut participants = BTreeSet::new();
        for alliance_id in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
            if let Some(alliance) = self.state.alliances.get(alliance_id) {
                for m in &alliance.members {
                    participants.insert(m.clone());
                }
            }
        }
        let mut staged = self.state.clone();
        let (instance, encoded) = staged.open_governed_conflict_instance(
            war_id,
            world_branch_id,
            &war.aggressor_alliance_id,
            &war.defender_alliance_id,
            war.intensity,
            required_hold_windows_h,
            participants,
            checkpoint_site_ids,
            defender_hold_threshold,
        )?;
        self.append_module_state_registry_bytes(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("open-governed-conflict-{war_id}-{}", self.state.time),
            encoded,
            None,
        )?;
        self.record_conflict_window_settled_tick(war_id, self.state.time)?;
        Ok(instance)
    }
    fn conflict_window_settled_ticks(&self) -> BTreeMap<String, WorldTime> {
        self.state
            .module_states
            .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default()
    }
    fn record_conflict_window_settled_tick(
        &mut self,
        conflict_id: &str,
        tick: WorldTime,
    ) -> Result<(), WorldError> {
        let mut map = self.conflict_window_settled_ticks();
        map.insert(conflict_id.to_string(), tick);
        let encoded = serde_json::to_vec(&map).unwrap_or_default();
        self.append_module_state_registry_bytes(
            CONFLICT_WINDOW_PROGRESS_STATE_KEY,
            format!("conflict-window-tick-{conflict_id}-{tick}"),
            encoded,
            None,
        )
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Physical checkpoint supply delivery verifies co-location, debits physical ledgers, and records root-deduplicated arrival."
    )]
    pub fn deliver_physical_supply_to_conflict_checkpoint(
        &mut self,
        conflict_id: &str,
        checkpoint_site_id: &str,
        delivery_receipt_id: &str,
        delivering_agent_id: &str,
        from_ledger: &MaterialLedgerId,
        alloy_plate: i64,
        hardware_part: i64,
        settled_electricity: i64,
        upstream_commercial_supplier_id: Option<String>,
    ) -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, WorldError> {
        let registry = self.state.conflict_logistics_registry()?;
        let Some(instance) = registry.instances.get(conflict_id) else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!("governed conflict `{conflict_id}` not found"),
            });
        };
        let side = if self
            .state
            .alliances
            .get(&instance.aggressor_alliance_id)
            .is_some_and(|a| a.members.iter().any(|m| m == delivering_agent_id))
        {
            ConflictSideV1::Attacker
        } else if self
            .state
            .alliances
            .get(&instance.defender_alliance_id)
            .is_some_and(|a| a.members.iter().any(|m| m == delivering_agent_id))
        {
            ConflictSideV1::Defender
        } else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "agent `{delivering_agent_id}` is not a member of either warring alliance"
                ),
            });
        };
        let cp_ledger = MaterialLedgerId::site(checkpoint_site_id);
        let cp_loc = match resolve_ledger_spatial_endpoint(&self.state, &cp_ledger) {
            LedgerSpatialEndpoint::Active { location_id, .. } => location_id,
            _ => {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "checkpoint site `{checkpoint_site_id}` lacks active spatial endpoint"
                    ),
                });
            }
        };
        let src_loc = match resolve_ledger_spatial_endpoint(&self.state, from_ledger) {
            LedgerSpatialEndpoint::Active {
                location_id,
                owner_agent_id,
                authorized_agent_ids,
                ..
            } => {
                if owner_agent_id != delivering_agent_id
                    && !authorized_agent_ids
                        .iter()
                        .any(|id| id == delivering_agent_id)
                {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!(
                            "agent `{delivering_agent_id}` lacks write authority on {from_ledger:?}"
                        ),
                    });
                }
                location_id
            }
            _ => {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: format!("source ledger {from_ledger:?} lacks active spatial endpoint"),
                });
            }
        };
        let agent_loc = self
            .state
            .agent_location_authorities
            .get(delivering_agent_id)
            .filter(|a| a.active && a.effective_at <= self.state.time)
            .map(|a| a.location_id.as_str());
        if src_loc != cp_loc || agent_loc != Some(cp_loc.as_str()) {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "checkpoint delivery requires physical co-location at `{cp_loc}` (remote stock contributes 0)"
                ),
            });
        }
        if alloy_plate < 0 || hardware_part < 0 || settled_electricity < 0 {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: "checkpoint delivery amounts cannot be negative".to_string(),
            });
        }
        let Some(pool) = instance.checkpoints.get(checkpoint_site_id) else {
            return Err(WorldError::ResourceBalanceInvalid {
                reason: format!(
                    "checkpoint `{checkpoint_site_id}` not registered in conflict `{conflict_id}`"
                ),
            });
        };
        let window_index = pool.window_index;
        let mut caller_legs: Vec<(&str, CheckpointSupplyPayloadV1)> = Vec::new();
        for (tag, kind, qty) in [
            ("alloy", "alloy_plate", alloy_plate),
            ("parts", "hardware_part", hardware_part),
        ] {
            if qty > 0 {
                caller_legs.push((
                    tag,
                    CheckpointSupplyPayloadV1::SettledMaterialArrival {
                        material_kind: kind.to_string(),
                        amount: qty as u64,
                        destination_checkpoint_id: checkpoint_site_id.to_string(),
                        in_transit_unarrived: false,
                        remote_undelivered_stock: false,
                    },
                ));
            }
        }
        if settled_electricity > 0 {
            caller_legs.push((
                "elec",
                CheckpointSupplyPayloadV1::SettledCheckpointElectricity {
                    destination_checkpoint_id: checkpoint_site_id.to_string(),
                    electricity_units: settled_electricity as u64,
                    settled: true,
                },
            ));
        }
        let caller_evidences: Vec<CheckpointSupplyDeliveryEvidenceV1> = caller_legs
            .into_iter()
            .map(|(tag, payload)| CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!("{delivery_receipt_id}:{tag}"),
                world_branch_id: instance.world_branch_id.clone(),
                delivering_participant_id: delivering_agent_id.to_string(),
                side,
                payload,
                upstream_commercial_supplier_id: upstream_commercial_supplier_id.clone(),
            })
            .collect();
        let unconsumed_drone_evidences: Vec<CheckpointSupplyDeliveryEvidenceV1> = self
            .state
            .active_mounted_logistics_drone_slot_ids(delivering_agent_id, checkpoint_site_id)
            .into_iter()
            .map(|slot_id| CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!(
                    "mounted-drone:{conflict_id}:{checkpoint_site_id}:w{window_index}:slot:{slot_id}"
                ),
                world_branch_id: instance.world_branch_id.clone(),
                delivering_participant_id: delivering_agent_id.to_string(),
                side,
                payload: CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
                    slot_id,
                    host_checkpoint_id: checkpoint_site_id.to_string(),
                    active_mounted: true,
                    service_units: 1,
                },
                upstream_commercial_supplier_id: None,
            })
            .filter(|ev| {
                let d = ev.canonical_delivery_digest(checkpoint_site_id);
                !instance.consumed_delivery_digests.contains(&pack_delivery_digest_words(&d))
            })
            .collect();
        let (evidences, digest, already_consumed) = if !caller_evidences.is_empty() {
            let leg_digests: Vec<[u8; 32]> = caller_evidences
                .iter()
                .map(|e| e.canonical_delivery_digest(checkpoint_site_id))
                .collect();
            let flags: Vec<bool> = leg_digests
                .iter()
                .map(|d| {
                    instance
                        .consumed_delivery_digests
                        .contains(&pack_delivery_digest_words(d))
                })
                .collect();
            let (any_c, all_c) = (flags.iter().any(|&c| c), flags.iter().all(|&c| c));
            if any_c && !all_c {
                return Err(WorldError::ResourceBalanceInvalid {
                    reason: format!(
                        "checkpoint delivery_receipt_id `{delivery_receipt_id}` conflict: partial leg set differs from consumed receipt"
                    ),
                });
            }
            let mut all_ev = caller_evidences;
            if !all_c {
                all_ev.extend(unconsumed_drone_evidences);
            }
            (all_ev, leg_digests[0], all_c)
        } else if !unconsumed_drone_evidences.is_empty() {
            let d0 = unconsumed_drone_evidences[0].canonical_delivery_digest(checkpoint_site_id);
            (unconsumed_drone_evidences, d0, false)
        } else {
            let zero_ev = CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!("{delivery_receipt_id}:zero"),
                world_branch_id: instance.world_branch_id.clone(),
                delivering_participant_id: delivering_agent_id.to_string(),
                side,
                payload: CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock {
                    nominal_member_count: 0,
                    remote_stock_units: 0,
                },
                upstream_commercial_supplier_id,
            };
            let d0 = zero_ev.canonical_delivery_digest(checkpoint_site_id);
            (vec![zero_ev], d0, true)
        };
        let mut candidate = self.state.clone();
        let mut debit_events = Vec::new();
        if !already_consumed {
            let custody_ledger = MaterialLedgerId::site(format!(
                "__conflict_checkpoint_supply__:{conflict_id}:{checkpoint_site_id}"
            ));
            for (idx, (kind, qty)) in [
                ("alloy_plate", alloy_plate),
                ("hardware_part", hardware_part),
            ]
            .into_iter()
            .enumerate()
            {
                if qty > 0 {
                    let mut raw_tid = [0u8; 8];
                    raw_tid.copy_from_slice(&digest[..8]);
                    let tid = (u64::from_le_bytes(raw_tid) ^ (idx as u64 + 1)) | (1u64 << 62);
                    let ev = DomainEvent::MaterialTransferred {
                        transfer_id: Some(tid),
                        requester_agent_id: delivering_agent_id.to_string(),
                        from_ledger: from_ledger.clone(),
                        to_ledger: custody_ledger.clone(),
                        kind: kind.to_string(),
                        amount: qty,
                        distance_km: 0,
                        priority: MaterialTransitPriority::Urgent,
                        route_id: None,
                    };
                    candidate.apply_domain_event(&ev, self.state.time)?;
                    debit_events.push(ev);
                }
            }
            if settled_electricity > 0 {
                if !candidate
                    .agents
                    .contains_key(CONFLICT_CHECKPOINT_ELECTRICITY_CUSTODY_AGENT_ID)
                {
                    let reg = DomainEvent::AgentRegistered {
                        registration_contract_version: 0,
                        agent_id: CONFLICT_CHECKPOINT_ELECTRICITY_CUSTODY_AGENT_ID.to_string(),
                        pos: GeoPos {
                            x_cm: 0,
                            y_cm: 0,
                            z_cm: 0,
                        },
                    };
                    candidate.apply_domain_event(&reg, self.state.time)?;
                    debit_events.push(reg);
                }
                let ev = DomainEvent::ResourceTransferred {
                    from_agent_id: delivering_agent_id.to_string(),
                    to_agent_id: CONFLICT_CHECKPOINT_ELECTRICITY_CUSTODY_AGENT_ID.to_string(),
                    kind: ResourceKind::Electricity,
                    amount: settled_electricity,
                };
                candidate.apply_domain_event(&ev, self.state.time)?;
                debit_events.push(ev);
            }
        }
        let mut last_outcome =
            oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits;
        let mut encoded = Vec::new();
        for ev_item in &evidences {
            let (out, bytes) = candidate.ingest_checkpoint_supply_delivery(
                conflict_id,
                checkpoint_site_id,
                ev_item,
            )?;
            last_outcome = out;
            encoded = bytes;
        }
        let outcome = last_outcome;
        for ev in debit_events {
            self.append_event(WorldEventBody::Domain(ev), None)?;
        }
        self.append_module_state_registry_bytes(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-delivery-{conflict_id}-{delivery_receipt_id}"),
            encoded,
            None,
        )?;
        Ok(outcome)
    }
    pub fn advance_governed_conflict_checkpoint_window(
        &mut self,
        conflict_id: &str,
    ) -> Result<BTreeMap<String, CheckpointWindowStatusV1>, WorldError> {
        let mut staged = self.state.clone();
        let (outcomes, encoded) = staged.record_checkpoint_control_window(conflict_id)?;
        self.append_module_state_registry_bytes(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-window-{conflict_id}-{}", self.state.time),
            encoded,
            None,
        )?;
        self.record_conflict_window_settled_tick(conflict_id, self.state.time)?;
        Ok(outcomes)
    }
    pub(in crate::world) fn try_conclude_due_governed_conflict_wars(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Result<bool, WorldError> {
        if !self.state.has_conflict_logistics_registry()
            || !self
                .state
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
        {
            return Ok(false);
        }
        let mut handled_any = false;
        loop {
            let now = self.state.time;
            let registry = self.state.conflict_logistics_registry()?;
            let due_war = self
                .state
                .wars
                .values()
                .filter(|war| {
                    war_settlement::due(war, now) && registry.instances.contains_key(&war.war_id)
                })
                .min_by(|a, b| a.war_id.cmp(&b.war_id))
                .cloned();
            let Some(war) = due_war else {
                break;
            };
            handled_any = true;
            let last_settled = self
                .conflict_window_settled_ticks()
                .get(&war.war_id)
                .copied()
                .unwrap_or(war.declared_at);
            let mut staged = self.state.clone();
            let has_pending_deliveries = staged
                .conflict_logistics_registry()?
                .instances
                .get(&war.war_id)
                .is_some_and(|inst| {
                    inst.checkpoints
                        .values()
                        .any(|p| p.attacker_delivered_units > 0 || p.defender_delivered_units > 0)
                });
            if has_pending_deliveries || last_settled < now {
                let _ = staged.record_checkpoint_control_window(&war.war_id)?;
            }
            let (resolution, encoded) = staged.conclude_governed_conflict_instance(&war.war_id)?;
            let instance = staged
                .conflict_logistics_registry()?
                .instances
                .get(&war.war_id)
                .cloned()
                .expect("governed conflict instance exists");
            let (winner_id, loser_id, outcome_tag, agg_score, def_score) = match resolution {
                ConflictResolutionOutcomeV1::AttackerWinsControl => (
                    war.aggressor_alliance_id.clone(),
                    war.defender_alliance_id.clone(),
                    "attacker_wins_control",
                    i64::from(instance.required_hold_windows_h.max(1)) * 10,
                    0,
                ),
                ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo => (
                    war.defender_alliance_id.clone(),
                    war.aggressor_alliance_id.clone(),
                    "defender_holds_status_quo",
                    0,
                    i64::from(instance.required_hold_windows_h.max(1)) * 10,
                ),
            };
            let participant_outcomes = self.build_enrolled_governed_war_outcomes(
                &winner_id,
                &loser_id,
                war.intensity,
                &instance.enrolled_participants,
            );
            let summary = format!(
                "checkpoint_logistics_v1: outcome={outcome_tag} tenure_transferred={} enrolled_outcomes={}",
                instance.tenure_transferred,
                participant_outcomes.len()
            );
            self.append_module_state_registry_bytes(
                CONFLICT_LOGISTICS_STATE_KEY,
                format!("conclude-governed-conflict-{}-{now}", war.war_id),
                encoded,
                None,
            )?;
            if let Some(last) = self.journal.events.last() {
                emitted.push(last.clone());
            }
            self.append_event(
                WorldEventBody::Domain(DomainEvent::WarConcluded {
                    war_id: war.war_id,
                    winner_alliance_id: winner_id,
                    loser_alliance_id: loser_id,
                    aggressor_score: agg_score,
                    defender_score: def_score,
                    summary,
                    participant_outcomes,
                }),
                None,
            )?;
            if let Some(last) = self.journal.events.last() {
                emitted.push(last.clone());
            }
        }
        Ok(handled_any)
    }
    fn build_enrolled_governed_war_outcomes(
        &self,
        winner_alliance_id: &str,
        loser_alliance_id: &str,
        intensity: u32,
        enrolled_participants: &BTreeSet<String>,
    ) -> Vec<WarParticipantOutcome> {
        let filter_members = |alliance_id: &str| -> Vec<String> {
            let mut list: Vec<String> = self
                .state
                .alliances
                .get(alliance_id)
                .map(|a| {
                    a.members
                        .iter()
                        .filter(|m| enrolled_participants.contains(*m))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            list.sort();
            list
        };
        let loser_members = filter_members(loser_alliance_id);
        let winner_members = filter_members(winner_alliance_id);
        let mut outcomes = Vec::new();
        let mut spoils = WarSpoils::new(intensity);
        for member in loser_members {
            let stock = self
                .state
                .agents
                .get(member.as_str())
                .map(|cell| &cell.state.resources);
            let available = |kind| stock.map_or(0, |s| s.get(kind));
            let [electricity_delta, data_delta, reputation_delta] = spoils.record_loss(
                available(ResourceKind::Electricity),
                available(ResourceKind::Data),
            );
            outcomes.push(WarParticipantOutcome {
                agent_id: member,
                electricity_delta,
                data_delta,
                reputation_delta,
            });
        }
        spoils.split(winner_members.len());
        for member in winner_members {
            let [electricity_delta, data_delta, reputation_delta] = spoils.next_gain();
            outcomes.push(WarParticipantOutcome {
                agent_id: member,
                electricity_delta,
                data_delta,
                reputation_delta,
            });
        }
        outcomes.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        outcomes
    }
}
#[cfg(test)]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
