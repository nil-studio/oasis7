//! Journaled runtime admission & settlement entrypoints for Phase-4 Wave P4-1 (`#11108`).

use oasis7_agent_api::GeoPos;
use oasis7_agent_api::phase4_duo_rd_and_frontier::{
    ChunkCoord3iV1, FrontierSurveyErrorV1 as FrErr, Phase4DuoRdFrontierRuleModeV1 as RdMode,
    PioneerAllowedStepV1, PioneerWindowV1, RD_FAST_TOTAL_DATA_HOLD as D_HOLD,
    RD_FAST_TOTAL_ELECTRICITY_HOLD as E_HOLD,
};
use oasis7_agent_api::phase4_spatial_and_substitution::{
    Phase4SpatialIndustrialRuleModeV1 as SpMode, SiteTopologyCandidateInputV1,
    SpatialSiteArchetypeV1::{CorridorTerminalHubSite as Hub, ProximityExtractionSite as Ore},
};
use oasis7_agent_api::world_action::{
    CapabilityHostTarget, CapabilityItemKind::SensorPack, MaterialLedgerId, ResourceKind,
};
use oasis7_agent_api::world_geometry::{CHUNK_SIZE_X_CM, CHUNK_SIZE_Y_CM, CHUNK_SIZE_Z_CM};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::duo_rd_fast_track::{
    ActivateDuoRdCharterInputV1, DuoRdActivationReceiptV1, DuoRdFastTrackLedgerV1 as RdLed,
    M4_PHASE4_DUO_RD_FAST_TRACK_STATE_KEY as KEY_RD,
};
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1 as FrLed, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR,
    SettleDeepSurveyInputV1,
};
use oasis7_world_state::spatial_tradeoff_and_substitution::{
    M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY as KEY_SP, Phase4SpatialSubstitutionLedgerV1 as SpLed,
    world_phase4_spatial_industrial_rule_mode as sp_mode,
};
use serde::{Serialize, de::DeserializeOwned};

use crate::{DomainEvent, World, WorldError, WorldEventBody};

const RD_ESCROW: &str = "__system.duo_rd_escrow.v1";

fn w1_err(m: impl std::fmt::Display) -> WorldError {
    let reason = format!("phase4_wave1: {m}");
    WorldError::DistributedValidationFailed { reason }
}

impl World {
    fn load_w1<T: DeserializeOwned + Default>(&self, k: &str) -> Result<T, WorldError> {
        let raw = self.state.module_states.get(k);
        raw.map(|b| serde_json::from_slice(b))
            .transpose()
            .map_err(w1_err)
            .map(Option::unwrap_or_default)
    }

    fn save_w1<T: Serialize>(&mut self, k: &str, tid: String, v: &T) -> Result<(), WorldError> {
        let state = serde_json::to_vec(v).map_err(w1_err)?;
        let u = ModuleStateUpdate {
            module_id: k.into(),
            trace_id: tid,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), None)
            .map(|_| ())
    }

    pub fn enable_phase4_wave1_industrial_and_frontier(
        &mut self,
        seed: u64,
        ver: u32,
        cores: &[ChunkCoord3iV1],
    ) -> Result<(), WorldError> {
        let mut fr = FrLed::new_active(seed, ver);
        fr.active_core_chunks.extend(cores.iter().copied());
        let rd = RdLed {
            mode: RdMode::ActiveV1,
            ..Default::default()
        };
        self.save_w1(KEY_SP, "p4-w1-sp".into(), &SpLed::new(SpMode::ActiveV1))?;
        self.save_w1(KEY_RD, "p4-w1-rd".into(), &rd)?;
        self.save_w1(KEY_FR, "p4-w1-fr".into(), &fr)
    }

    pub(crate) fn on_factory_built_record_site_tradeoff(
        &mut self,
        fid: &str,
        sid: &str,
    ) -> Result<(), WorldError> {
        if !sp_mode(&self.state).is_active() {
            return Ok(());
        }
        let mut l: SpLed = self.load_w1(KEY_SP)?;
        if l.site_tradeoff_receipts_by_factory.contains_key(fid) {
            return Ok(());
        }
        let s = &self.state;
        let bp = s.capability_backpressure_registry().unwrap_or_default();
        let mut cands = Vec::with_capacity(s.factory_site_authorities.len());
        for a in s.factory_site_authorities.values() {
            let sl = MaterialLedgerId::site(&a.site_id);
            let rts = &s.logistics_routes;
            let has_rt = rts
                .values()
                .any(|r| r.available && (r.from_ledger == sl || r.to_ledger == sl));
            let hub = has_rt
                || bp
                    .micro_depot_receipts
                    .values()
                    .any(|m| m.site_id == a.site_id);
            let (arch, loss, buf, wear) = if hub {
                (Hub, 45_000, 96, 1_000_000)
            } else {
                (Ore, 12_000, 32, 1_250_000)
            };
            let n_fac = s
                .factories
                .values()
                .filter(|f| f.site_id == a.site_id)
                .count() as u64;
            let anc = s
                .location_anchors
                .get(&a.location_id)
                .is_some_and(|x| x.active);
            let avail = l
                .mitigation_pools_available
                .get(&a.site_id)
                .copied()
                .unwrap_or(100);
            cands.push(SiteTopologyCandidateInputV1 {
                site_id: a.site_id.clone(),
                archetype: arch,
                input_haul_loss_ppm: loss,
                output_buffer_headroom_units: buf,
                local_wear_multiplier_ppm: wear,
                mitigation_pool_available_units: avail,
                mitigation_pool_demand_units: n_fac * 25,
                colocated_beacon_or_terminal_ready: hub,
                authority_complete: a.active && a.chunk_ready && anc,
            });
        }
        if l.record_factory_site_tradeoff_v1(fid, sid, &cands, s.time)
            .is_ok()
        {
            self.save_w1(KEY_SP, format!("p4-site-tradeoff-{fid}"), &l)?;
        }
        Ok(())
    }

    pub fn admit_and_survey_frontier_site_journaled(
        &mut self,
        req: &str,
        fc: ChunkCoord3iV1,
        ac: ChunkCoord3iV1,
        own: &str,
        allowed_step: PioneerAllowedStepV1,
        window_duration_ticks: u64,
    ) -> Result<PioneerWindowV1, WorldError> {
        let mut l: FrLed = self.load_w1(KEY_FR)?;
        let (has_valid_sensor_pack, settled_at_tick, retry) = if let Some((_, saved)) =
            l.deep_survey_receipts.get(req)
        {
            if !l.active_core_chunks.contains(&ac) || !fc.is_six_face_adjacent_to(ac) {
                return Err(w1_err(FrErr::NonAdjacentLeapfrogRejected));
            }
            (true, saved.issued_at_tick, true)
        } else {
            let s = &self.state;
            let mut on_site = Vec::new();
            for (aid, c) in &s.agents {
                let p = c.state.pos;
                let ch = ChunkCoord3iV1::new(
                    p.x_cm.div_euclid(CHUNK_SIZE_X_CM) as i32,
                    p.y_cm.div_euclid(CHUNK_SIZE_Y_CM) as i32,
                    p.z_cm.div_euclid(CHUNK_SIZE_Z_CM) as i32,
                );
                let owned = aid == own
                    || s.resolved_agent_owner(aid)
                        .is_some_and(|o| o.player_id == own);
                if ch == fc && owned {
                    on_site.push(aid.as_str());
                }
            }
            let link = on_site.iter().any(|&aid| {
                let al = MaterialLedgerId::agent(aid);
                let loc_ok = s.agent_location_authorities.get(aid).is_some_and(|la| {
                    la.active
                        && s.location_anchors
                            .get(&la.location_id)
                            .is_some_and(|a| a.active)
                });
                loc_ok
                    || s.logistics_routes
                        .values()
                        .any(|r| r.available && (r.from_ledger == al || r.to_ledger == al))
            });
            let bp = s.capability_backpressure_registry()?;
            let sp = bp.mounted_slots.values().any(|sl| {
                    sl.kind == SensorPack
                        && sl.is_active()
                        && sl.remaining_service_units > 0
                        && matches!(&sl.host_target, CapabilityHostTarget::Agent { agent_id } if on_site.contains(&agent_id.as_str()))
                });
            l.admit_adjacent_frontier_chunk_v1(fc, ac, link)
                .map_err(w1_err)?;
            (sp, s.time, false)
        };
        let win = l
            .settle_deep_survey_and_issue_pioneer_window_v1(SettleDeepSurveyInputV1 {
                request_id: req.into(),
                chunk_coord: fc,
                explorer_owner_id: own.into(),
                has_valid_sensor_pack,
                allowed_step,
                settled_at_tick,
                window_duration_ticks,
            })
            .map_err(w1_err)?;
        if !retry {
            self.save_w1(KEY_FR, format!("p4-frontier-survey-{req}"), &l)?;
        }
        Ok(win)
    }

    pub fn activate_duo_rd_fast_charter_journaled(
        &mut self,
        input: ActivateDuoRdCharterInputV1,
    ) -> Result<DuoRdActivationReceiptV1, WorldError> {
        let mut l: RdLed = self.load_w1(KEY_RD)?;
        if l.activation_receipts.contains_key(&input.charter_id) {
            return l.activate_duo_rd_charter_v1(input).map_err(w1_err);
        }
        let pid = input.payer_id.clone();
        let ag = self
            .state
            .agents
            .get(&pid)
            .ok_or_else(|| WorldError::AgentNotFound {
                agent_id: pid.clone(),
            })?;
        let cur = l.payer_balances.get(&pid).copied().unwrap_or_default();
        let (nd, ne) = (
            D_HOLD.saturating_sub(cur.data),
            E_HOLD.saturating_sub(cur.electricity),
        );
        let res = &ag.state.resources;
        if res.get(ResourceKind::Data) >= nd as i64
            && res.get(ResourceKind::Electricity) >= ne as i64
        {
            let e = l.payer_balances.entry(pid.clone()).or_default();
            e.data += nd;
            e.electricity += ne;
        }
        let cid = input.charter_id.clone();
        let rec = l.activate_duo_rd_charter_v1(input).map_err(w1_err)?;
        if (nd > 0 || ne > 0) && !self.state.agents.contains_key(RD_ESCROW) {
            let reg = DomainEvent::AgentRegistered {
                registration_contract_version: 0,
                agent_id: RD_ESCROW.into(),
                pos: GeoPos::new(0, 0, 0),
            };
            self.append_event(WorldEventBody::Domain(reg), None)?;
        }
        for (kind, amt) in [(ResourceKind::Data, nd), (ResourceKind::Electricity, ne)] {
            if amt > 0 {
                let tr = DomainEvent::ResourceTransferred {
                    from_agent_id: pid.clone(),
                    to_agent_id: RD_ESCROW.into(),
                    kind,
                    amount: amt as i64,
                };
                self.append_event(WorldEventBody::Domain(tr), None)?;
            }
        }
        self.save_w1(KEY_RD, format!("p4-duo-rd-activate-{cid}"), &l)?;
        Ok(rec)
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
mod tests;
