//! Runtime adapter wiring for M4 spatial hazard forecast (`CrisisInstanceV2`),
//! fragment material yield & radiation decay `M`, site/`micro_depot` escrow beacons,
//! and versioned `ConflictCheckpointSupplyPool` physical settlement (`#9840`).
// dark: #9840
use super::World;
use super::economy::factory_depreciation::{self, FactoryDepreciation};
use super::war_settlement::{self, WarSpoils};
use crate::{
    ActionEnvelope, CausedBy, DomainEvent, FactoryState, MaterialLedgerId, MaterialTransitPriority,
    RejectReason, WarParticipantOutcome, WarState, WorldError, WorldEvent, WorldEventBody,
    WorldTime,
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

const CUSTODY_AGENT: &str = "__runtime_conflict_checkpoint_custody__";
pub(in crate::world) const CONFLICT_WINDOW_PROGRESS_STATE_KEY: &str =
    "m4.conflict_logistics_window_progress.v1";

fn inv(reason: impl Into<String>) -> WorldError {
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

pub(in crate::world) fn build_governed_war_concluded_event<E>(
    war: &WarState,
    res: ConflictResolutionOutcomeV1,
    inst: &GovernedConflictInstanceV1,
    mut members_of: impl FnMut(&str) -> Result<Vec<String>, E>,
    mut stock_of: impl FnMut(&str) -> Result<(i64, i64), E>,
) -> Result<DomainEvent, E> {
    let score = i64::from(inst.required_hold_windows_h.max(1)) * 10;
    let (win_id, lose_id, tag, agg_s, def_s) = match res {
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
    let mut filter_sorted = |aid: &str| -> Result<Vec<String>, E> {
        let mut v: Vec<String> = members_of(aid)?
            .into_iter()
            .filter(|m| inst.enrolled_participants.contains(m))
            .collect();
        v.sort();
        Ok(v)
    };
    let (losers, winners) = (filter_sorted(&lose_id)?, filter_sorted(&win_id)?);
    let mut outcomes = Vec::with_capacity(losers.len() + winners.len());
    let mut spoils = WarSpoils::new(war.intensity);
    for m in losers {
        let (el, da) = stock_of(&m)?;
        let [ed, dd, rd] = spoils.record_loss(el, da);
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
    let summary = format!(
        "checkpoint_logistics_v1: outcome={tag} tenure_transferred={} enrolled_outcomes={}",
        inst.tenure_transferred,
        outcomes.len()
    );
    Ok(DomainEvent::WarConcluded {
        war_id: war.war_id.clone(),
        winner_alliance_id: win_id,
        loser_alliance_id: lose_id,
        aggressor_score: agg_s,
        defender_score: def_s,
        summary,
        participant_outcomes: outcomes,
    })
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
                let c = prepare_site_factory_depreciation(self, &f, now, || {
                    active_jobs.get(f.factory_id.as_str()).copied().unwrap_or(0)
                })?;
                Some(WorldEventBody::Domain(
                    DomainEvent::FactoryDurabilityChanged {
                        factory_id: c.factory_id.to_owned(),
                        previous_durability_ppm: c.previous_durability_ppm,
                        durability_ppm: c.durability_ppm,
                        reason: c.reason.to_owned(),
                    },
                ))
            })
            .collect()
    }

    fn append_reg(
        &mut self,
        key: &str,
        trace_id: String,
        state: Vec<u8>,
        cause: Option<CausedBy>,
    ) -> Result<(), WorldError> {
        if self.state.module_states.get(key) == Some(&state) {
            return Ok(());
        }
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: key.into(),
                trace_id,
                state,
            }),
            cause,
        )?;
        Ok(())
    }

    pub fn bind_site_fragment_environment(
        &mut self,
        binding: SiteFragmentEnvironmentBindingV1,
    ) -> Result<(), WorldError> {
        let (mut s, id) = (self.state.clone(), binding.site_id.clone());
        let enc = s.bind_site_fragment_environment(binding)?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("bind-site-fragment-env-{id}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn register_mounted_sensor_pack(
        &mut self,
        slot_id: impl Into<String>,
        owner: impl Into<String>,
        site: Option<String>,
    ) -> Result<(), WorldError> {
        let slot_id = slot_id.into();
        let enc = self.state.clone().register_mounted_sensor_pack(
            slot_id.clone(),
            owner,
            site,
            self.state.time,
        )?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("mount-sensor-pack-{slot_id}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn register_spatial_crisis_v2(
        &mut self,
        crisis: CrisisInstanceV2,
    ) -> Result<(), WorldError> {
        let cid = crisis.crisis_id.clone();
        let enc = self
            .state
            .clone()
            .register_spatial_crisis_v2(crisis, self.state.time)?;
        self.append_reg(
            M4_SPATIAL_BEACON_STATE_KEY,
            format!("register-spatial-crisis-{cid}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn visible_spatial_crises_for_agent(
        &self,
        agent: &str,
        rad: i32,
    ) -> Vec<SpatialCrisisForecastProjectionV1> {
        self.state
            .project_visible_spatial_crises_for_agent(agent, self.state.time, rad)
    }

    pub fn readable_site_beacons_for_agent(
        &self,
        agent: &str,
        rad: i32,
    ) -> Vec<ReadableSiteBeaconProjectionV1> {
        self.state
            .project_readable_site_beacons_for_agent(agent, self.state.time, rad)
    }

    pub fn site_beacon_fulfilled_receipts_for_party(
        &self,
        agent: &str,
    ) -> Vec<SiteBeaconFulfilledReceiptV1> {
        self.state.site_beacon_fulfilled_receipts_for_party(agent)
    }

    pub fn evaluate_site_mining_recipe_output(
        &self,
        site: &str,
        recipe: &str,
        prod: &[MaterialStack],
    ) -> Vec<MaterialStack> {
        prod.iter()
            .map(|s| {
                MaterialStack::new(
                    &s.kind,
                    self.state
                        .scale_site_mining_output_amount(site, recipe, &s.kind, s.amount),
                )
            })
            .filter(|s| s.amount > 0)
            .collect()
    }

    pub fn plan_power_plant_settlement_with_spatial_crises(
        &self,
        fid: &str,
        prev: i64,
        next: i64,
        reason: &str,
    ) -> PowerPlantTickSettlementOutcome {
        self.state
            .plan_site_power_plant_settlement_with_spatial_crises(
                fid,
                prev,
                next,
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
        let (aid, actor_id, cause) = (
            envelope.id,
            actor.to_string(),
            Some(CausedBy::Action(envelope.id)),
        );
        if !self.state.agents.contains_key(&actor_id) {
            self.append_event(
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    action_id: aid,
                    reason: RejectReason::AgentNotFound { agent_id: actor_id },
                }),
                cause,
            )?;
            return Ok(true);
        }
        let cmd = match parsed {
            Ok(c) => c,
            Err(n) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: RejectReason::RuleDenied { notes: vec![n] },
                    }),
                    cause,
                )?;
                return Ok(true);
            }
        };
        match self
            .state
            .clone()
            .execute_site_beacon_command(aid, &actor_id, &cmd, self.state.time)
        {
            Ok((_, evs, state)) => {
                for ev in evs {
                    self.append_event(WorldEventBody::Domain(ev), cause.clone())?;
                }
                self.append_event(
                    WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                        module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                        trace_id: format!("action-{aid}-site-escrow-beacon"),
                        state,
                    }),
                    cause,
                )?;
                Ok(true)
            }
            Err(e) => {
                self.append_event(
                    WorldEventBody::Domain(DomainEvent::ActionRejected {
                        action_id: aid,
                        reason: world_error_to_reject_reason(e),
                    }),
                    cause,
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
        let c_enc = self.state.clone().advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&c_enc) {
            self.append_reg(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-spatial-crisis-advance"),
                c_enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
        }
        let (expired, refunds, b_enc) = self
            .state
            .clone()
            .expire_due_site_beacons((1u64 << 60) | now.saturating_mul(256), now)?;
        if !expired.is_empty() {
            for ev in refunds {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                emitted.extend(self.journal.events.last().cloned());
            }
            self.append_reg(
                M4_SPATIAL_BEACON_STATE_KEY,
                format!("tick-{now}-site-beacon-expiry"),
                b_enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
        }
        Ok(())
    }

    pub fn set_versioned_conflict_settlement_profile(
        &mut self,
        p: ConflictSettlementProfileV1,
    ) -> Result<(), WorldError> {
        let enc = self
            .state
            .clone()
            .set_versioned_conflict_settlement_profile(p)?;
        self.append_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-profile-{}", self.state.time),
            enc,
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
                .is_ok_and(|r| r.instances.contains_key(war_id))
    }

    pub fn open_governed_conflict_for_war(
        &mut self,
        war_id: &str,
        branch: &str,
        hold_h: u32,
        cps: &[String],
        thresh: u64,
    ) -> Result<GovernedConflictInstanceV1, WorldError> {
        let war = self
            .state
            .wars
            .get(war_id)
            .cloned()
            .filter(|w| w.active)
            .ok_or_else(|| inv(format!("active war `{war_id}` not found")))?;
        let mut parts = BTreeSet::new();
        for aid in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
            if let Some(a) = self.state.alliances.get(aid) {
                parts.extend(a.members.iter().cloned());
            }
        }
        let (inst, enc) = self.state.clone().open_governed_conflict_instance(
            war_id,
            branch,
            &war.aggressor_alliance_id,
            &war.defender_alliance_id,
            war.intensity,
            hold_h,
            parts,
            cps,
            thresh,
        )?;
        self.append_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("open-governed-conflict-{war_id}-{}", self.state.time),
            enc,
            None,
        )?;
        self.record_window_tick(war_id, self.state.time)?;
        Ok(inst)
    }

    fn record_window_tick(&mut self, cid: &str, tick: WorldTime) -> Result<(), WorldError> {
        let mut m: BTreeMap<String, WorldTime> = self
            .state
            .module_states
            .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
            .and_then(|b| serde_json::from_slice(b).ok())
            .unwrap_or_default();
        m.insert(cid.into(), tick);
        self.append_reg(
            CONFLICT_WINDOW_PROGRESS_STATE_KEY,
            format!("conflict-window-tick-{cid}-{tick}"),
            serde_json::to_vec(&m).unwrap_or_default(),
            None,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Verifies co-location, debits physical ledgers, and records root-deduplicated checkpoint arrival."
    )]
    pub fn deliver_physical_supply_to_conflict_checkpoint(
        &mut self,
        cid: &str,
        cp_id: &str,
        rcpt_id: &str,
        agent: &str,
        from_ledger: &MaterialLedgerId,
        alloy: i64,
        parts: i64,
        elec: i64,
        supplier: Option<String>,
    ) -> Result<oasis7_world_state::CheckpointSupplyIngestOutcomeV1, WorldError> {
        let reg = self.state.conflict_logistics_registry()?;
        let inst = reg
            .instances
            .get(cid)
            .ok_or_else(|| inv(format!("governed conflict `{cid}` not found")))?;
        let in_all = |aid: &str| {
            self.state
                .alliances
                .get(aid)
                .is_some_and(|a| a.members.iter().any(|m| m == agent))
        };
        let side = if in_all(&inst.aggressor_alliance_id) {
            ConflictSideV1::Attacker
        } else if in_all(&inst.defender_alliance_id) {
            ConflictSideV1::Defender
        } else {
            return Err(inv(format!("agent `{agent}` not in warring alliances")));
        };
        let LedgerSpatialEndpoint::Active {
            location_id: cp_loc,
            ..
        } = resolve_ledger_spatial_endpoint(&self.state, &MaterialLedgerId::site(cp_id))
        else {
            return Err(inv("checkpoint lacks spatial endpoint"));
        };
        let LedgerSpatialEndpoint::Active {
            location_id: src_loc,
            owner_agent_id,
            authorized_agent_ids,
            ..
        } = resolve_ledger_spatial_endpoint(&self.state, from_ledger)
        else {
            return Err(inv("source ledger lacks spatial endpoint"));
        };
        if owner_agent_id != agent && !authorized_agent_ids.iter().any(|id| id == agent) {
            return Err(inv("missing source ledger write authority"));
        }
        let aloc = self
            .state
            .agent_location_authorities
            .get(agent)
            .filter(|a| a.active && a.effective_at <= self.state.time)
            .map(|a| a.location_id.as_str());
        if src_loc != cp_loc || aloc != Some(cp_loc.as_str()) || alloy < 0 || parts < 0 || elec < 0
        {
            return Err(inv("checkpoint delivery co-location or amount invalid"));
        }
        let win_idx = inst
            .checkpoints
            .get(cp_id)
            .ok_or_else(|| inv("unregistered checkpoint"))?
            .window_index;
        let mut legs = Vec::new();
        for (tag, k, q) in [
            ("alloy", "alloy_plate", alloy),
            ("parts", "hardware_part", parts),
        ] {
            if q > 0 {
                legs.push((
                    tag,
                    CheckpointSupplyPayloadV1::SettledMaterialArrival {
                        material_kind: k.into(),
                        amount: q as u64,
                        destination_checkpoint_id: cp_id.into(),
                        in_transit_unarrived: false,
                        remote_undelivered_stock: false,
                    },
                ));
            }
        }
        if elec > 0 {
            legs.push((
                "elec",
                CheckpointSupplyPayloadV1::SettledCheckpointElectricity {
                    destination_checkpoint_id: cp_id.into(),
                    electricity_units: elec as u64,
                    settled: true,
                },
            ));
        }
        let caller_evs: Vec<_> = legs
            .into_iter()
            .map(|(tag, payload)| CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!("{rcpt_id}:{tag}"),
                world_branch_id: inst.world_branch_id.clone(),
                delivering_participant_id: agent.into(),
                side,
                payload,
                upstream_commercial_supplier_id: supplier.clone(),
            })
            .collect();
        let drone_evs: Vec<_> = self
            .state
            .active_mounted_logistics_drone_slot_ids(agent, cp_id)
            .into_iter()
            .map(|slot_id| CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!(
                    "mounted-drone:{cid}:{cp_id}:w{win_idx}:slot:{slot_id}"
                ),
                world_branch_id: inst.world_branch_id.clone(),
                delivering_participant_id: agent.into(),
                side,
                payload: CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
                    slot_id,
                    host_checkpoint_id: cp_id.into(),
                    active_mounted: true,
                    service_units: 1,
                },
                upstream_commercial_supplier_id: None,
            })
            .filter(|ev| {
                !inst
                    .consumed_delivery_digests
                    .contains(&pack_delivery_digest_words(
                        &ev.canonical_delivery_digest(cp_id),
                    ))
            })
            .collect();
        let (evs, digest, consumed) = if !caller_evs.is_empty() {
            let ds: Vec<_> = caller_evs
                .iter()
                .map(|e| e.canonical_delivery_digest(cp_id))
                .collect();
            let fs: Vec<_> = ds
                .iter()
                .map(|d| {
                    inst.consumed_delivery_digests
                        .contains(&pack_delivery_digest_words(d))
                })
                .collect();
            let (any_c, all_c) = (fs.iter().any(|&c| c), fs.iter().all(|&c| c));
            if any_c && !all_c {
                return Err(inv("partial leg receipt conflict"));
            }
            let mut v = caller_evs;
            if !all_c {
                v.extend(drone_evs);
            }
            (v, ds[0], all_c)
        } else if !drone_evs.is_empty() {
            let d0 = drone_evs[0].canonical_delivery_digest(cp_id);
            (drone_evs, d0, false)
        } else {
            let z = CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id: format!("{rcpt_id}:zero"),
                world_branch_id: inst.world_branch_id.clone(),
                delivering_participant_id: agent.into(),
                side,
                payload: CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock {
                    nominal_member_count: 0,
                    remote_stock_units: 0,
                },
                upstream_commercial_supplier_id: supplier,
            };
            let d0 = z.canonical_delivery_digest(cp_id);
            (vec![z], d0, true)
        };
        let (mut cand, mut debits) = (self.state.clone(), Vec::new());
        if !consumed {
            let custody =
                MaterialLedgerId::site(format!("__conflict_checkpoint_supply__:{cid}:{cp_id}"));
            for (idx, (k, q)) in [("alloy_plate", alloy), ("hardware_part", parts)]
                .into_iter()
                .enumerate()
            {
                if q > 0 {
                    let mut raw = [0u8; 8];
                    raw.copy_from_slice(&digest[..8]);
                    let tid = (u64::from_le_bytes(raw) ^ (idx as u64 + 1)) | (1u64 << 62);
                    let ev = DomainEvent::MaterialTransferred {
                        transfer_id: Some(tid),
                        requester_agent_id: agent.into(),
                        from_ledger: from_ledger.clone(),
                        to_ledger: custody.clone(),
                        kind: k.into(),
                        amount: q,
                        distance_km: 0,
                        priority: MaterialTransitPriority::Urgent,
                        route_id: None,
                    };
                    cand.apply_domain_event(&ev, self.state.time)?;
                    debits.push(ev);
                }
            }
            if elec > 0 {
                if !cand.agents.contains_key(CUSTODY_AGENT) {
                    let reg_ev = DomainEvent::AgentRegistered {
                        registration_contract_version: 0,
                        agent_id: CUSTODY_AGENT.into(),
                        pos: GeoPos::new(0, 0, 0),
                    };
                    cand.apply_domain_event(&reg_ev, self.state.time)?;
                    debits.push(reg_ev);
                }
                let ev = DomainEvent::ResourceTransferred {
                    from_agent_id: agent.into(),
                    to_agent_id: CUSTODY_AGENT.into(),
                    kind: ResourceKind::Electricity,
                    amount: elec,
                };
                cand.apply_domain_event(&ev, self.state.time)?;
                debits.push(ev);
            }
        }
        let (mut out, mut enc) = (
            oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits,
            Vec::new(),
        );
        for item in &evs {
            (out, enc) = cand.ingest_checkpoint_supply_delivery(cid, cp_id, item)?;
        }
        for ev in debits {
            self.append_event(WorldEventBody::Domain(ev), None)?;
        }
        self.append_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-delivery-{cid}-{rcpt_id}"),
            enc,
            None,
        )?;
        Ok(out)
    }

    pub fn advance_governed_conflict_checkpoint_window(
        &mut self,
        cid: &str,
    ) -> Result<BTreeMap<String, CheckpointWindowStatusV1>, WorldError> {
        let (outcomes, enc) = self.state.clone().record_checkpoint_control_window(cid)?;
        self.append_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-window-{cid}-{}", self.state.time),
            enc,
            None,
        )?;
        self.record_window_tick(cid, self.state.time)?;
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
        let mut handled = false;
        loop {
            let (now, reg) = (self.state.time, self.state.conflict_logistics_registry()?);
            let Some(war) = self
                .state
                .wars
                .values()
                .filter(|w| war_settlement::due(w, now) && reg.instances.contains_key(&w.war_id))
                .min_by(|a, b| a.war_id.cmp(&b.war_id))
                .cloned()
            else {
                break;
            };
            handled = true;
            let cb = self
                .state
                .module_states
                .get(CONFLICT_LOGISTICS_STATE_KEY)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            let pb = self
                .state
                .module_states
                .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
                .map(Vec::as_slice);
            let (res, inst, enc) = oasis7_world_state::settle_governed_conflict_bytes_for_due_war(
                cb,
                pb,
                &war.war_id,
                war.declared_at,
                now,
            )?
            .expect("governed conflict");
            let war_ev = build_governed_war_concluded_event::<std::convert::Infallible>(
                &war,
                res,
                &inst,
                |aid| {
                    Ok(self
                        .state
                        .alliances
                        .get(aid)
                        .map(|a| a.members.clone())
                        .unwrap_or_default())
                },
                |m| {
                    let s = self.state.agents.get(m).map(|c| &c.state.resources);
                    Ok((
                        s.map_or(0, |r| r.get(ResourceKind::Electricity)),
                        s.map_or(0, |r| r.get(ResourceKind::Data)),
                    ))
                },
            )
            .unwrap();
            self.append_reg(
                CONFLICT_LOGISTICS_STATE_KEY,
                format!("conclude-governed-conflict-{}-{now}", war.war_id),
                enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
            self.append_event(WorldEventBody::Domain(war_ev), None)?;
            emitted.extend(self.journal.events.last().cloned());
        }
        Ok(handled)
    }
}

#[cfg(test)]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
