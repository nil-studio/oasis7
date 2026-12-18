//! Runtime adapter wiring for M4 spatial hazard forecast (`CrisisInstanceV2`),
//! fragment material yield & radiation decay `M`, site/`micro_depot` escrow beacons,
//! and versioned `ConflictCheckpointSupplyPool` physical settlement (`#9840`).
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
pub(in crate::world) const CONFLICT_WINDOW_PROGRESS_STATE_KEY: &str =
    "m4.conflict_logistics_window_progress.v1";

fn inv_err(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}
pub(in crate::world) fn world_error_to_reject_reason(err: WorldError) -> RejectReason {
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
        let mut factories: Vec<_> = self.state.factories.values().cloned().collect();
        factories.sort_by(|a, b| a.factory_id.cmp(&b.factory_id));
        let mut active_jobs = BTreeMap::<String, i64>::new();
        for job in self.state.pending_recipe_jobs.values() {
            *active_jobs.entry(job.factory_id.clone()).or_default() += 1;
        }
        self.add_manufacturing_factory_workload(&mut active_jobs, now);
        factories
            .into_iter()
            .filter_map(|f| {
                let change = prepare_site_factory_depreciation(self, &f, now, || {
                    active_jobs.get(f.factory_id.as_str()).copied().unwrap_or(0)
                })?;
                Some(WorldEventBody::Domain(
                    DomainEvent::FactoryDurabilityChanged {
                        factory_id: change.factory_id.to_owned(),
                        previous_durability_ppm: change.previous_durability_ppm,
                        durability_ppm: change.durability_ppm,
                        reason: change.reason.to_owned(),
                    },
                ))
            })
            .collect()
    }

    fn append_module_state_registry_bytes(
        &mut self,
        key: &str,
        trace_id: String,
        encoded: Vec<u8>,
        caused_by: Option<CausedBy>,
    ) -> Result<(), WorldError> {
        if self.state.module_states.get(key) == Some(&encoded) {
            return Ok(());
        }
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: key.to_string(),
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
        let (mut staged, site_id) = (self.state.clone(), binding.site_id.clone());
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
        let (slot_id, mut staged) = (slot_id.into(), self.state.clone());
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
        let (cid, mut staged) = (crisis.crisis_id.clone(), self.state.clone());
        let encoded = staged.register_spatial_crisis_v2(crisis, self.state.time)?;
        self.append_module_state_registry_bytes(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("register-spatial-crisis-{cid}-{}", self.state.time),
            encoded,
            None,
        )
    }

    pub fn resolve_spatial_crisis_v2(
        &mut self,
        crisis_id: &str,
        resolver_agent_id: &str,
    ) -> Result<(), WorldError> {
        let encoded = self.state.clone().resolve_spatial_crisis_v2(
            crisis_id,
            resolver_agent_id,
            self.state.time,
        )?;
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
            .map(|s| MaterialStack {
                kind: s.kind.clone(),
                amount: self
                    .state
                    .scale_site_mining_output_amount(site_id, recipe_id, &s.kind, s.amount),
            })
            .filter(|s| s.amount > 0)
            .collect()
    }

    pub fn plan_power_plant_settlement_with_spatial_crises(
        &self,
        factory_id: &str,
        prev_ppm: i64,
        next_ppm: i64,
        reason: &str,
    ) -> PowerPlantTickSettlementOutcome {
        self.state
            .plan_site_power_plant_settlement_with_spatial_crises(
                factory_id,
                prev_ppm,
                next_ppm,
                reason,
                self.state.time,
            )
    }

    pub(crate) fn apply_site_beacon_body_action(
        &mut self,
        envelope: &ActionEnvelope,
    ) -> Result<bool, WorldError> {
        let Some((actor, parsed)) = decode_site_beacon_body_action(&envelope.action) else {
            return Ok(false);
        };
        let (aid, actor_id) = (envelope.id, actor.to_string());
        if !self.state.agents.contains_key(&actor_id) {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id: aid,
                    reason: RejectReason::AgentNotFound { agent_id: actor_id },
                }),
                Some(CausedBy::Action(aid)),
            )?;
            return Ok(true);
        }
        let command = match parsed {
            Ok(cmd) => cmd,
            Err(note) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: RejectReason::RuleDenied { notes: vec![note] },
                    }),
                    Some(CausedBy::Action(aid)),
                )?;
                return Ok(true);
            }
        };
        let mut candidate = self.state.clone();
        match candidate.execute_site_beacon_command(aid, &actor_id, &command, self.state.time) {
            Ok((_, domain_events, encoded_registry)) => {
                for ev in domain_events {
                    self.append_event(WorldEventBody::Domain(ev), Some(CausedBy::Action(aid)))?;
                }
                self.append_event(
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.to_string(),
                        trace_id: format!("action-{aid}-site-escrow-beacon"),
                        state: encoded_registry,
                    }),
                    Some(CausedBy::Action(aid)),
                )?;
                Ok(true)
            }
            Err(err) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: world_error_to_reject_reason(err),
                    }),
                    Some(CausedBy::Action(aid)),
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
        let crisis_enc = self.state.clone().advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&crisis_enc) {
            self.append_module_state_registry_bytes(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-spatial-crisis-advance"),
                crisis_enc,
                None,
            )?;
            if let Some(ev) = self.journal.events.last() {
                emitted.push(ev.clone());
            }
        }
        let base_aid = (1u64 << 60) | now.saturating_mul(256);
        let (expired, refunds, beacon_enc) =
            self.state.clone().expire_due_site_beacons(base_aid, now)?;
        if !expired.is_empty() {
            for ev in refunds {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                if let Some(last) = self.journal.events.last() {
                    emitted.push(last.clone());
                }
            }
            self.append_module_state_registry_bytes(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-site-beacon-expiry"),
                beacon_enc,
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
        let encoded = self
            .state
            .clone()
            .set_versioned_conflict_settlement_profile(profile)?;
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
        let war = self
            .state
            .wars
            .get(war_id)
            .cloned()
            .ok_or_else(|| inv_err(format!("active war `{war_id}` not found")))?;
        if !war.active {
            return Err(inv_err(format!("war `{war_id}` is not active")));
        }
        let mut participants = BTreeSet::new();
        for aid in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
            if let Some(a) = self.state.alliances.get(aid) {
                participants.extend(a.members.iter().cloned());
            }
        }
        let (instance, encoded) = self.state.clone().open_governed_conflict_instance(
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

    fn record_conflict_window_settled_tick(
        &mut self,
        conflict_id: &str,
        tick: WorldTime,
    ) -> Result<(), WorldError> {
        let mut map: BTreeMap<String, WorldTime> = self
            .state
            .module_states
            .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        map.insert(conflict_id.to_string(), tick);
        self.append_module_state_registry_bytes(
            CONFLICT_WINDOW_PROGRESS_STATE_KEY,
            format!("conflict-window-tick-{conflict_id}-{tick}"),
            serde_json::to_vec(&map).unwrap_or_default(),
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
        let instance = registry
            .instances
            .get(conflict_id)
            .ok_or_else(|| inv_err(format!("governed conflict `{conflict_id}` not found")))?;
        let has_member = |aid: &str| {
            self.state
                .alliances
                .get(aid)
                .is_some_and(|a| a.members.iter().any(|m| m == delivering_agent_id))
        };
        let side = if has_member(&instance.aggressor_alliance_id) {
            ConflictSideV1::Attacker
        } else if has_member(&instance.defender_alliance_id) {
            ConflictSideV1::Defender
        } else {
            return Err(inv_err(format!(
                "agent `{delivering_agent_id}` is not a member of either warring alliance"
            )));
        };
        let cp_ledger = MaterialLedgerId::site(checkpoint_site_id);
        let LedgerSpatialEndpoint::Active {
            location_id: cp_loc,
            ..
        } = resolve_ledger_spatial_endpoint(&self.state, &cp_ledger)
        else {
            return Err(inv_err(format!(
                "checkpoint site `{checkpoint_site_id}` lacks active spatial endpoint"
            )));
        };
        let LedgerSpatialEndpoint::Active {
            location_id: src_loc,
            owner_agent_id,
            authorized_agent_ids,
            ..
        } = resolve_ledger_spatial_endpoint(&self.state, from_ledger)
        else {
            return Err(inv_err(format!(
                "source ledger {from_ledger:?} lacks active spatial endpoint"
            )));
        };
        if owner_agent_id != delivering_agent_id
            && !authorized_agent_ids
                .iter()
                .any(|id| id == delivering_agent_id)
        {
            return Err(inv_err(format!(
                "agent `{delivering_agent_id}` lacks write authority on {from_ledger:?}"
            )));
        }
        let agent_loc = self
            .state
            .agent_location_authorities
            .get(delivering_agent_id)
            .filter(|a| a.active && a.effective_at <= self.state.time)
            .map(|a| a.location_id.as_str());
        if src_loc != cp_loc || agent_loc != Some(cp_loc.as_str()) {
            return Err(inv_err(format!(
                "checkpoint delivery requires physical co-location at `{cp_loc}`"
            )));
        }
        if alloy_plate < 0 || hardware_part < 0 || settled_electricity < 0 {
            return Err(inv_err("checkpoint delivery amounts cannot be negative"));
        }
        let pool = instance
            .checkpoints
            .get(checkpoint_site_id)
            .ok_or_else(|| {
                inv_err(format!(
                    "checkpoint `{checkpoint_site_id}` not registered in conflict `{conflict_id}`"
                ))
            })?;
        let win_idx = pool.window_index;
        let mut caller_legs = Vec::new();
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
        let caller_evs: Vec<_> = caller_legs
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
        let drone_evs: Vec<_> = self
            .state
            .active_mounted_logistics_drone_slot_ids(delivering_agent_id, checkpoint_site_id)
            .into_iter()
            .map(|slot_id| CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!(
                    "mounted-drone:{conflict_id}:{checkpoint_site_id}:w{win_idx}:slot:{slot_id}"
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
                !instance
                    .consumed_delivery_digests
                    .contains(&pack_delivery_digest_words(&d))
            })
            .collect();
        let (evidences, digest, already_consumed) = if !caller_evs.is_empty() {
            let digests: Vec<_> = caller_evs
                .iter()
                .map(|e| e.canonical_delivery_digest(checkpoint_site_id))
                .collect();
            let flags: Vec<_> = digests
                .iter()
                .map(|d| {
                    instance
                        .consumed_delivery_digests
                        .contains(&pack_delivery_digest_words(d))
                })
                .collect();
            let (any_c, all_c) = (flags.iter().any(|&c| c), flags.iter().all(|&c| c));
            if any_c && !all_c {
                return Err(inv_err(format!(
                    "checkpoint delivery_receipt_id `{delivery_receipt_id}` conflict"
                )));
            }
            let mut all_ev = caller_evs;
            if !all_c {
                all_ev.extend(drone_evs);
            }
            (all_ev, digests[0], all_c)
        } else if !drone_evs.is_empty() {
            let d0 = drone_evs[0].canonical_delivery_digest(checkpoint_site_id);
            (drone_evs, d0, false)
        } else {
            let z = CheckpointSupplyDeliveryEvidenceV1 {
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
            let d0 = z.canonical_delivery_digest(checkpoint_site_id);
            (vec![z], d0, true)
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
                        pos: GeoPos::new(0, 0, 0),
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
        let mut outcome =
            oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits;
        let mut encoded = Vec::new();
        for ev_item in &evidences {
            (outcome, encoded) = candidate.ingest_checkpoint_supply_delivery(
                conflict_id,
                checkpoint_site_id,
                ev_item,
            )?;
        }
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
        let (outcomes, encoded) = self
            .state
            .clone()
            .record_checkpoint_control_window(conflict_id)?;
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
            let Some(war) = self
                .state
                .wars
                .values()
                .filter(|w| {
                    war_settlement::due(w, now) && registry.instances.contains_key(&w.war_id)
                })
                .min_by(|a, b| a.war_id.cmp(&b.war_id))
                .cloned()
            else {
                break;
            };
            handled_any = true;
            let c_bytes = self
                .state
                .module_states
                .get(CONFLICT_LOGISTICS_STATE_KEY)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let p_bytes = self
                .state
                .module_states
                .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
                .map(Vec::as_slice);
            let (resolution, instance, encoded) =
                oasis7_world_state::settle_governed_conflict_bytes_for_due_war(
                    c_bytes,
                    p_bytes,
                    &war.war_id,
                    war.declared_at,
                    now,
                )?
                .expect("governed conflict instance exists");
            let score = i64::from(instance.required_hold_windows_h.max(1)) * 10;
            let (winner_id, loser_id, tag, agg_score, def_score) = match resolution {
                ConflictResolutionOutcomeV1::AttackerWinsControl => (
                    war.aggressor_alliance_id.clone(),
                    war.defender_alliance_id.clone(),
                    "attacker_wins_control",
                    score,
                    0,
                ),
                ConflictResolutionOutcomeV1::DefenderHoldsStatusQuo => (
                    war.defender_alliance_id.clone(),
                    war.aggressor_alliance_id.clone(),
                    "defender_holds_status_quo",
                    0,
                    score,
                ),
            };
            let participant_outcomes = self.build_enrolled_governed_war_outcomes(
                &winner_id,
                &loser_id,
                war.intensity,
                &instance.enrolled_participants,
            );
            let summary = format!(
                "checkpoint_logistics_v1: outcome={tag} tenure_transferred={} enrolled_outcomes={}",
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
        enrolled: &BTreeSet<String>,
    ) -> Vec<WarParticipantOutcome> {
        let members = |aid: &str| {
            let mut v: Vec<String> = self
                .state
                .alliances
                .get(aid)
                .map(|a| {
                    a.members
                        .iter()
                        .filter(|m| enrolled.contains(*m))
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            v.sort();
            v
        };
        let (losers, winners) = (members(loser_alliance_id), members(winner_alliance_id));
        let mut outcomes = Vec::with_capacity(losers.len() + winners.len());
        let mut spoils = WarSpoils::new(intensity);
        for m in losers {
            let st = self.state.agents.get(&m).map(|c| &c.state.resources);
            let [ed, dd, rd] = spoils.record_loss(
                st.map_or(0, |s| s.get(ResourceKind::Electricity)),
                st.map_or(0, |s| s.get(ResourceKind::Data)),
            );
            outcomes.push(WarParticipantOutcome {
                agent_id: m,
                electricity_delta: ed,
                data_delta: dd,
                reputation_delta: rd,
            });
        }
        spoils.split(winners.len());
        for m in winners {
            let [ed, dd, rd] = spoils.next_gain();
            outcomes.push(WarParticipantOutcome {
                agent_id: m,
                electricity_delta: ed,
                data_delta: dd,
                reputation_delta: rd,
            });
        }
        outcomes.sort_by(|a, b| a.agent_id.cmp(&b.agent_id));
        outcomes
    }
}

#[cfg(test)]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
