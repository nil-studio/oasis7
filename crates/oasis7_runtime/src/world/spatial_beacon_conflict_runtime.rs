use super::World;
use super::war_settlement::{self, WarSpoils};
use crate::{
    ActionEnvelope, CausedBy, DomainEvent, MaterialLedgerId, MaterialTransitPriority, RejectReason,
    WarParticipantOutcome, WarState, WorldError, WorldEvent, WorldEventBody, WorldTime,
};
use oasis7_agent_api::MaterialStack;
use oasis7_agent_api::conflict_logistics::*;
use oasis7_agent_api::spatial_beacon::*;
use oasis7_agent_api::world_action::{GeoPos, ResourceKind};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::state::colocated_handoff::{
    LedgerSpatialEndpoint, resolve_ledger_spatial_endpoint,
};
use std::collections::{BTreeMap, BTreeSet};

const CUSTODY_AGENT: &str = "__runtime_conflict_checkpoint_custody__";
pub(in crate::world) const CONFLICT_WINDOW_PROGRESS_STATE_KEY: &str =
    "m4.conflict_logistics_window_progress.v1";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(in crate::world) struct ConflictWindowProgressEntryV1 {
    pub next_open_tick: WorldTime,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_delivery_tick: Option<WorldTime>,
}

fn inv(reason: impl Into<String>) -> WorldError {
    WorldError::ResourceBalanceInvalid {
        reason: reason.into(),
    }
}

pub(in crate::world) fn build_governed_war_concluded_event<E>(
    war: &WarState,
    res: ConflictResolutionOutcomeV1,
    inst: &GovernedConflictInstanceV1,
    mut members_of: impl FnMut(&str) -> Result<Vec<String>, E>,
    mut stock_of: impl FnMut(&str) -> Result<(i64, i64), E>,
) -> Result<DomainEvent, E> {
    let score = i64::from(inst.required_hold_windows_h.max(1)) * 10;
    let att_wins = matches!(res, ConflictResolutionOutcomeV1::AttackerWinsControl);
    let (win_id, lose_id) = if att_wins {
        (
            war.aggressor_alliance_id.clone(),
            war.defender_alliance_id.clone(),
        )
    } else {
        (
            war.defender_alliance_id.clone(),
            war.aggressor_alliance_id.clone(),
        )
    };
    let (tag, agg_s, def_s) = if att_wins {
        ("attacker_wins_control", score, 0)
    } else {
        ("defender_holds_status_quo", 0, score)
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
type Res<T> = Result<T, WorldError>;
pub(in crate::world) fn world_error_to_reject_reason(err: WorldError) -> RejectReason {
    match err {
        WorldError::AgentNotFound { agent_id } => RejectReason::AgentNotFound { agent_id },
        other => RejectReason::RuleDenied {
            notes: vec![format!("{other:?}")],
        },
    }
}
impl World {
    fn append_reg(&mut self, trace_id: String, state: Vec<u8>, c: Option<CausedBy>) -> Res<()> {
        let k = M4_SPATIAL_BEACON_STATE_KEY;
        if c.is_none() && self.state.module_states.get(k) == Some(&state) {
            return Ok(());
        }
        let u = ModuleStateUpdate {
            module_id: k.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), c)
            .map(|_| ())
    }
    pub fn bind_site_fragment_environment(
        &mut self,
        b: SiteFragmentEnvironmentBindingV1,
    ) -> Res<()> {
        let (id, mat, mv, t) = (
            b.site_id.clone(),
            b.material,
            b.manifest_version,
            self.state.time,
        );
        let enc = self.state.clone().bind_site_fragment_environment(b)?;
        self.append_reg(format!("bind-site-fragment-env-{id}-{t}"), enc, None)?;
        let _ = self.seed_subsurface_slot_if_active_journaled(&id, mat, mv)?;
        Ok(())
    }
    pub fn register_mounted_sensor_pack(
        &mut self,
        sl: impl Into<String>,
        ow: impl Into<String>,
        st: Option<String>,
    ) -> Res<()> {
        let (sl, t) = (sl.into(), self.state.time);
        let enc = self
            .state
            .clone()
            .register_mounted_sensor_pack(sl.clone(), ow, st, t)?;
        self.append_reg(format!("mount-sensor-pack-{sl}-{t}"), enc, None)
    }
    pub fn register_spatial_crisis_v2(&mut self, c: CrisisInstanceV2) -> Res<()> {
        let (cid, t) = (c.crisis_id.clone(), self.state.time);
        let enc = self.state.clone().register_spatial_crisis_v2(c, t)?;
        self.append_reg(format!("register-spatial-crisis-{cid}-{t}"), enc, None)
    }
    pub fn evaluate_site_mining_recipe_output(
        &self,
        s: &str,
        r: &str,
        prod: &[MaterialStack],
    ) -> Vec<MaterialStack> {
        prod.iter()
            .map(|m| {
                MaterialStack::new(
                    &m.kind,
                    self.state
                        .scale_site_mining_output_amount(s, r, &m.kind, m.amount),
                )
            })
            .filter(|m| m.amount > 0)
            .collect()
    }
    fn rej_hot(&mut self, action_id: u64, reason: RejectReason, c: Option<CausedBy>) -> Res<bool> {
        let b = WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason });
        self.append_event(b, c).map(|_| true)
    }
    pub(crate) fn apply_site_beacon_body_action(&mut self, env: &ActionEnvelope) -> Res<bool> {
        let Some((agent_id, parsed)) = decode_site_beacon_body_action(&env.action) else {
            return Ok(false);
        };
        let (aid, c) = (env.id, Some(CausedBy::Action(env.id)));
        if !self.state.agents.contains_key(agent_id) {
            let reason = RejectReason::AgentNotFound {
                agent_id: agent_id.into(),
            };
            return self.rej_hot(aid, reason, c);
        }
        let cmd = match parsed {
            Ok(cmd) => cmd,
            Err(m) => return self.rej_hot(aid, RejectReason::RuleDenied { notes: vec![m] }, c),
        };
        match self
            .state
            .clone()
            .execute_site_beacon_command(aid, agent_id, &cmd, self.state.time)
        {
            Ok((_, evs, state)) => {
                for ev in evs {
                    self.append_event(WorldEventBody::Domain(ev), c.clone())?;
                }
                self.append_reg(format!("action-{aid}-site-escrow-beacon"), state, c)
                    .map(|_| true)
            }
            Err(e) => self.rej_hot(aid, world_error_to_reject_reason(e), c),
        }
    }
    pub(in crate::world) fn process_spatial_beacon_tick_lifecycle(
        &mut self,
        out: &mut Vec<WorldEvent>,
    ) -> Res<()> {
        if !self.state.has_spatial_beacon_registry() {
            return Ok(());
        }
        let now = self.state.time;
        let c_enc = self.state.clone().advance_spatial_crises_to_tick(now)?;
        if self.state.module_states.get(M4_SPATIAL_BEACON_STATE_KEY) != Some(&c_enc) {
            self.append_reg(format!("tick-{now}-spatial-crisis-advance"), c_enc, None)?;
            out.extend(self.journal.events.last().cloned());
        }
        let base_id = (1u64 << 60) | now.saturating_mul(256);
        let (exp, refunds, b_enc) = self.state.clone().expire_due_site_beacons(base_id, now)?;
        if !exp.is_empty() {
            for ev in refunds {
                self.append_event(WorldEventBody::Domain(ev), None)?;
                out.extend(self.journal.events.last().cloned());
            }
            self.append_reg(format!("tick-{now}-site-beacon-expiry"), b_enc, None)?;
            out.extend(self.journal.events.last().cloned());
        }
        Ok(())
    }
    fn append_key_reg(
        &mut self,
        key: &str,
        trace_id: String,
        state: Vec<u8>,
        c: Option<CausedBy>,
    ) -> Res<()> {
        if c.is_none() && self.state.module_states.get(key) == Some(&state) {
            return Ok(());
        }
        let u = ModuleStateUpdate {
            module_id: key.into(),
            trace_id,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), c)
            .map(|_| ())
    }

    pub fn set_versioned_conflict_settlement_profile(
        &mut self,
        p: ConflictSettlementProfileV1,
    ) -> Res<()> {
        let enc = self
            .state
            .clone()
            .set_versioned_conflict_settlement_profile(p)?;
        self.append_key_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-profile-{}", self.state.time),
            enc,
            None,
        )
    }

    fn governed_war_participants(&self, war: &WarState) -> Option<BTreeSet<String>> {
        let mut parts = BTreeSet::new();
        for aid in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
            if let Some(a) = self.state.alliances.get(aid) {
                parts.extend(a.members.iter().cloned());
            }
        }
        (!parts.is_empty() && parts.len() <= MAX_CONFLICT_PARTICIPANTS_PER_INSTANCE)
            .then_some(parts)
    }

    pub(in crate::world) fn is_governed_conflict_war(&self, war_id: &str) -> bool {
        let s = &self.state;
        if !s.has_conflict_logistics_registry()
            || !s
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
        {
            return false;
        }
        s.conflict_logistics_registry()
            .is_ok_and(|r| r.instances.contains_key(war_id))
            || s.wars
                .get(war_id)
                .is_some_and(|w| self.governed_war_participants(w).is_some())
    }

    fn read_conflict_progress_map(&self) -> BTreeMap<String, ConflictWindowProgressEntryV1> {
        let Some(b) = self
            .state
            .module_states
            .get(CONFLICT_WINDOW_PROGRESS_STATE_KEY)
        else {
            return BTreeMap::new();
        };
        if let Ok(m) = serde_json::from_slice::<BTreeMap<String, ConflictWindowProgressEntryV1>>(b)
            .or_else(|_| serde_cbor::from_slice(b))
        {
            return m;
        }
        serde_json::from_slice::<BTreeMap<String, WorldTime>>(b)
            .or_else(|_| serde_cbor::from_slice(b))
            .map(|legacy| {
                legacy
                    .into_iter()
                    .map(|(k, next_open_tick)| {
                        (
                            k,
                            ConflictWindowProgressEntryV1 {
                                next_open_tick,
                                pending_delivery_tick: None,
                            },
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    }

    fn conflict_window_progress(&self, cid: &str) -> (Option<WorldTime>, Option<WorldTime>) {
        let m = self.read_conflict_progress_map();
        match m.get(cid).copied() {
            Some(e) => (Some(e.next_open_tick), e.pending_delivery_tick),
            None => (None, None),
        }
    }

    fn write_conflict_window_progress(
        &mut self,
        cid: &str,
        next_open_tick: WorldTime,
        pending_delivery_tick: Option<WorldTime>,
    ) -> Res<()> {
        let mut m = self.read_conflict_progress_map();
        m.insert(
            cid.into(),
            ConflictWindowProgressEntryV1 {
                next_open_tick,
                pending_delivery_tick,
            },
        );
        let enc = serde_json::to_vec(&m).unwrap_or_default();
        self.append_key_reg(
            CONFLICT_WINDOW_PROGRESS_STATE_KEY,
            format!("conflict-window-tick-{cid}-{}", self.state.time),
            enc,
            None,
        )
    }

    pub fn open_governed_conflict_for_war(
        &mut self,
        war_id: &str,
        branch: &str,
        hold_h: u32,
        cps: &[String],
        thresh: u64,
    ) -> Res<GovernedConflictInstanceV1> {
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
        self.append_key_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("open-governed-conflict-{war_id}-{}", self.state.time),
            enc,
            None,
        )?;
        self.write_conflict_window_progress(war_id, self.state.time, None)?;
        Ok(inst)
    }

    fn stage_rollover_on_state(
        state: &mut crate::WorldState,
        cid: &str,
        next_open: WorldTime,
        pending_tick: Option<WorldTime>,
        target_exclusive: WorldTime,
    ) -> Res<(WorldTime, Option<WorldTime>, Option<Vec<u8>>)> {
        let mut reg = state.conflict_logistics_registry()?;
        let Some(mut inst) = reg.instances.get(cid).cloned() else {
            return Ok((next_open, pending_tick, None));
        };
        let (next_closed, next_pending, changed) =
            oasis7_world_state::rollover_checkpoint_windows_until_tick(
                &mut inst,
                next_open,
                pending_tick,
                target_exclusive,
            );
        if !changed {
            return Ok((next_closed, next_pending, None));
        }
        inst.validate_byte_budgets()
            .map_err(|e| inv(format!("checkpoint rollover budget invalid: {e}")))?;
        reg.instances.insert(cid.to_string(), inst);
        let enc = reg.encode_bytes();
        state
            .module_states
            .insert(CONFLICT_LOGISTICS_STATE_KEY.into(), enc.clone());
        Ok((next_closed, next_pending, Some(enc)))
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
    ) -> Res<oasis7_world_state::CheckpointSupplyIngestOutcomeV1> {
        if rcpt_id.trim().is_empty() {
            return Err(inv("delivery_receipt_id cannot be empty"));
        }
        let now = self.state.time;
        let mut cand = self.state.clone();
        let (saved_open, mut pending_tick) = self.conflict_window_progress(cid);
        let mut next_open = saved_open
            .or_else(|| cand.wars.get(cid).map(|w| w.declared_at))
            .unwrap_or(now);
        let mut progress_dirty = false;
        if cand
            .active_conflict_settlement_profile()
            .is_checkpoint_logistics_v1()
            && !cand
                .conflict_logistics_registry()?
                .instances
                .contains_key(cid)
            && let Some(war) = cand.wars.get(cid).filter(|w| w.active).cloned()
        {
            let mut parts = BTreeSet::new();
            for aid in [&war.aggressor_alliance_id, &war.defender_alliance_id] {
                if let Some(a) = cand.alliances.get(aid) {
                    parts.extend(a.members.iter().cloned());
                }
            }
            let _ = cand.open_governed_conflict_instance(
                cid,
                "main",
                &war.aggressor_alliance_id,
                &war.defender_alliance_id,
                war.intensity,
                1,
                parts,
                &[cp_id.to_string()],
                DEFAULT_DEFENDER_HOLD_THRESHOLD_UNITS,
            )?;
            next_open = war.declared_at;
            pending_tick = None;
            progress_dirty = true;
        }
        if now < next_open {
            return Err(inv(format!(
                "checkpoint window for tick {now} is already closed"
            )));
        }
        let (rolled_open, rolled_pending, rolled_enc) =
            Self::stage_rollover_on_state(&mut cand, cid, next_open, pending_tick, now)?;
        if rolled_enc.is_some() {
            next_open = rolled_open;
            pending_tick = rolled_pending;
            progress_dirty = true;
        }
        let reg = cand.conflict_logistics_registry()?;
        let inst = reg
            .instances
            .get(cid)
            .ok_or_else(|| inv(format!("governed conflict `{cid}` not found")))?;
        let in_all = |aid: &str| {
            cand.alliances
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
        } = resolve_ledger_spatial_endpoint(&cand, &MaterialLedgerId::site(cp_id))
        else {
            return Err(inv("checkpoint lacks spatial endpoint"));
        };
        let LedgerSpatialEndpoint::Active {
            location_id: src_loc,
            owner_agent_id,
            authorized_agent_ids,
            ..
        } = resolve_ledger_spatial_endpoint(&cand, from_ledger)
        else {
            return Err(inv("source ledger lacks spatial endpoint"));
        };
        if owner_agent_id != agent && !authorized_agent_ids.iter().any(|id| id == agent) {
            return Err(inv("missing source ledger write authority"));
        }
        let aloc = cand
            .agent_location_authorities
            .get(agent)
            .filter(|a| a.active && a.effective_at <= now)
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
        let mk_ev = |delivery_receipt_id: String,
                     payload: CheckpointSupplyPayloadV1,
                     sup: Option<String>| {
            CheckpointSupplyDeliveryEvidenceV1 {
                delivery_receipt_id,
                world_branch_id: inst.world_branch_id.clone(),
                delivering_participant_id: agent.into(),
                side,
                payload,
                upstream_commercial_supplier_id: sup,
            }
        };
        let mut caller_evs = Vec::new();
        for (tag, k, q) in [
            ("alloy", "alloy_plate", alloy),
            ("parts", "hardware_part", parts),
        ] {
            if q > 0 {
                let p = CheckpointSupplyPayloadV1::SettledMaterialArrival {
                    material_kind: k.into(),
                    amount: q as u64,
                    destination_checkpoint_id: cp_id.into(),
                    in_transit_unarrived: false,
                    remote_undelivered_stock: false,
                };
                caller_evs.push(mk_ev(format!("{rcpt_id}:{tag}"), p, supplier.clone()));
            }
        }
        if elec > 0 {
            let p = CheckpointSupplyPayloadV1::SettledCheckpointElectricity {
                destination_checkpoint_id: cp_id.into(),
                electricity_units: elec as u64,
                settled: true,
            };
            caller_evs.push(mk_ev(format!("{rcpt_id}:elec"), p, supplier.clone()));
        }
        let drone_evs: Vec<_> = cand
            .active_mounted_logistics_drone_slot_ids(agent, cp_id)
            .into_iter()
            .map(|slot_id| {
                let p = CheckpointSupplyPayloadV1::MountedLogisticsDroneCapacity {
                    slot_id: slot_id.clone(),
                    host_checkpoint_id: cp_id.into(),
                    active_mounted: true,
                    service_units: 1,
                };
                mk_ev(
                    format!("mounted-drone:{cid}:{cp_id}:w{win_idx}:slot:{slot_id}"),
                    p,
                    None,
                )
            })
            .filter(|ev| {
                let w = pack_delivery_digest_words(&ev.canonical_delivery_digest(cp_id));
                !inst.consumed_delivery_digests.contains(&w)
            })
            .collect();
        let (evs, digest, consumed) = if !caller_evs.is_empty() {
            let ds: Vec<_> = caller_evs
                .iter()
                .map(|e| e.canonical_delivery_digest(cp_id))
                .collect();
            let seen = &inst.consumed_delivery_digests;
            let fs: Vec<_> = ds
                .iter()
                .map(|d| seen.contains(&pack_delivery_digest_words(d)))
                .collect();
            let (any_c, all_c) = (fs.iter().any(|&c| c), fs.iter().all(|&c| c));
            if any_c && !all_c {
                return Err(inv("partial leg receipt conflict"));
            }
            if !all_c {
                caller_evs.extend(drone_evs);
            }
            (caller_evs, ds[0], all_c)
        } else if !drone_evs.is_empty() {
            let d0 = drone_evs[0].canonical_delivery_digest(cp_id);
            (drone_evs, d0, false)
        } else {
            let p = CheckpointSupplyPayloadV1::NominalMemberOrRemoteStock {
                nominal_member_count: 0,
                remote_stock_units: 0,
            };
            let z = mk_ev(format!("{rcpt_id}:zero"), p, supplier);
            let d0 = z.canonical_delivery_digest(cp_id);
            (vec![z], d0, true)
        };
        let mut debits = Vec::new();
        if !consumed {
            let custody =
                MaterialLedgerId::site(format!("__conflict_checkpoint_supply__:{cid}:{cp_id}"));
            for (idx, (k, q)) in [("alloy_plate", alloy), ("hardware_part", parts)]
                .into_iter()
                .enumerate()
            {
                if q > 0 {
                    let mut pre = Vec::with_capacity(96 + cid.len() + cp_id.len());
                    pre.extend_from_slice(b"conflict-checkpoint-material-transfer:v1:");
                    pre.extend_from_slice(&(cid.len() as u64).to_le_bytes());
                    pre.extend_from_slice(cid.as_bytes());
                    pre.extend_from_slice(&(cp_id.len() as u64).to_le_bytes());
                    pre.extend_from_slice(cp_id.as_bytes());
                    pre.extend_from_slice(&(idx as u64).to_le_bytes());
                    pre.extend_from_slice(&digest);
                    let tid_hex = crate::util::sha256_hex(&pre);
                    let tid = u64::from_str_radix(&tid_hex[..16], 16).unwrap_or(0) | (1u64 << 62);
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
                    cand.apply_domain_event(&ev, now)?;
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
                    cand.apply_domain_event(&reg_ev, now)?;
                    debits.push(reg_ev);
                }
                let ev = DomainEvent::ResourceTransferred {
                    from_agent_id: agent.into(),
                    to_agent_id: CUSTODY_AGENT.into(),
                    kind: ResourceKind::Electricity,
                    amount: elec,
                };
                cand.apply_domain_event(&ev, now)?;
                debits.push(ev);
            }
        }
        let (mut total_credited, mut out, mut enc) = (
            0u64,
            oasis7_world_state::CheckpointSupplyIngestOutcomeV1::ZeroEligiblePhysicalUnits,
            Vec::new(),
        );
        for item in &evs {
            let (step_out, step_enc) = cand.ingest_checkpoint_supply_delivery(cid, cp_id, item)?;
            if let oasis7_world_state::CheckpointSupplyIngestOutcomeV1::Credited {
                credited_units,
                new_delivery_root,
                attacker_delivered_units,
                defender_delivered_units,
            } = step_out
            {
                total_credited = total_credited.saturating_add(credited_units);
                out = oasis7_world_state::CheckpointSupplyIngestOutcomeV1::Credited {
                    credited_units: total_credited,
                    new_delivery_root,
                    attacker_delivered_units,
                    defender_delivered_units,
                };
            } else if total_credited == 0 {
                out = step_out;
            }
            enc = step_enc;
        }
        if total_credited > 0 && pending_tick != Some(now) {
            pending_tick = Some(now);
            progress_dirty = true;
        }
        for ev in debits {
            self.append_event(WorldEventBody::Domain(ev), None)?;
        }
        self.append_key_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-delivery-{cid}-{rcpt_id}"),
            enc,
            None,
        )?;
        if progress_dirty {
            self.write_conflict_window_progress(cid, next_open, pending_tick)?;
        }
        Ok(out)
    }

    pub fn advance_governed_conflict_checkpoint_window(
        &mut self,
        cid: &str,
    ) -> Res<BTreeMap<String, CheckpointWindowStatusV1>> {
        let now = self.state.time;
        let mut cand = self.state.clone();
        let (saved_open, pending_tick) = self.conflict_window_progress(cid);
        let next_open = saved_open
            .or_else(|| cand.wars.get(cid).map(|w| w.declared_at))
            .unwrap_or(now);
        if now < next_open {
            return Err(inv(format!(
                "checkpoint window for tick {now} is already closed"
            )));
        }
        let _ = Self::stage_rollover_on_state(&mut cand, cid, next_open, pending_tick, now)?;
        let (outcomes, enc) = cand.record_checkpoint_control_window(cid)?;
        self.append_key_reg(
            CONFLICT_LOGISTICS_STATE_KEY,
            format!("conflict-window-{cid}-{now}"),
            enc,
            None,
        )?;
        self.write_conflict_window_progress(cid, now.saturating_add(1), None)?;
        Ok(outcomes)
    }

    pub(in crate::world) fn try_conclude_due_governed_conflict_war(
        &mut self,
        war_id: &str,
        emitted: &mut Vec<WorldEvent>,
    ) -> Res<bool> {
        if !self.state.has_conflict_logistics_registry()
            || !self
                .state
                .active_conflict_settlement_profile()
                .is_checkpoint_logistics_v1()
        {
            return Ok(false);
        }
        let now = self.state.time;
        let Some(war) = self
            .state
            .wars
            .get(war_id)
            .filter(|w| war_settlement::due(w, now))
            .cloned()
        else {
            return Ok(false);
        };
        let mut reg = self.state.conflict_logistics_registry()?;
        let (last_tick, pending_tick) = self.conflict_window_progress(war_id);
        let auto_fb = (!reg.instances.contains_key(war_id))
            .then(|| self.governed_war_participants(&war))
            .flatten()
            .map(
                |direct_participants| oasis7_world_state::AutoGovernedWarFallbackV1 {
                    world_branch_id: "main",
                    aggressor_alliance_id: &war.aggressor_alliance_id,
                    defender_alliance_id: &war.defender_alliance_id,
                    objective: &war.objective,
                    declared_intensity: war.intensity,
                    direct_participants,
                },
            );
        let Some((res, inst)) = oasis7_world_state::settle_due_war_in_conflict_registry(
            &mut reg,
            last_tick,
            pending_tick,
            war_id,
            war.declared_at,
            now,
            auto_fb,
        )?
        else {
            return Ok(false);
        };
        let enc = reg.encode_bytes();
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
        if self.state.module_states.get(CONFLICT_LOGISTICS_STATE_KEY) != Some(&enc) {
            self.append_key_reg(
                CONFLICT_LOGISTICS_STATE_KEY,
                format!("conclude-governed-conflict-{}-{now}", war.war_id),
                enc,
                None,
            )?;
            emitted.extend(self.journal.events.last().cloned());
        }
        self.append_event(WorldEventBody::Domain(war_ev), None)?;
        emitted.extend(self.journal.events.last().cloned());
        Ok(true)
    }

    pub(in crate::world) fn try_conclude_due_governed_conflict_wars(
        &mut self,
        emitted: &mut Vec<WorldEvent>,
    ) -> Res<bool> {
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
            let Some(wid) = self
                .state
                .wars
                .values()
                .filter(|w| {
                    war_settlement::due(w, now)
                        && (reg.instances.contains_key(&w.war_id)
                            || self.governed_war_participants(w).is_some())
                })
                .min_by(|a, b| a.war_id.cmp(&b.war_id))
                .map(|w| w.war_id.clone())
            else {
                break;
            };
            if !self.try_conclude_due_governed_conflict_war(&wid, emitted)? {
                break;
            }
            handled = true;
        }
        Ok(handled)
    }
}
#[cfg(all(test, feature = "test_tier_full"))]
#[path = "../tests/spatial_beacon_conflict_runtime_tests.rs"]
mod tests;
