//! Journaled runtime corridor settlement, verified exchange merit ingestion, and anti-wash
//! `agent_acquisition` qualification wiring for Phase-4 Wave P4-2 (`#11109`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    AssetTransferLegSampleV1, CorridorCheckpointSettlementReceiptV1, CorridorSubjectKindV1,
    CorridorTailExemptionFactsV1, CorridorTemplateV1, Phase4Wave2ContractErrorV1,
    Phase4Wave2RuleModeV1,
};
use oasis7_agent_api::spatial_beacon::{CrisisRuleModifier, SpatialCrisisAnchor};
use oasis7_agent_api::world_action::{Action, GeoPos, MaterialLedgerId, ResourceKind};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::merit_reputation_tracks::{
    CorridorReliabilitySampleV1, M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR,
    MeritReputationLedgerV1 as MrLed, authoritative_principal_tenure_generation,
};
use oasis7_world_state::phase4_wave2_tactical_digest::M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY;
use oasis7_world_state::veteran_doctrine_and_corridor::{
    CorridorActivationReceiptV1, CorridorDeliveryReceiptV1, DeliverCorridorUnitsInputV1,
    M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC, SettleCorridorCheckpointTailInputV1,
    VeteranDoctrineAndCorridorLedgerV1 as DcLed,
};
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::material_transfer_admission::{TransferRequest, transfer_hot};
use crate::{DomainEvent, World, WorldError, WorldEvent, WorldEventBody, WorldEventId, WorldState};

pub const FAST_CORRIDOR_ESCROW_AGENT_ID: &str = "__system.fast_corridor_escrow.v1";
pub const M4_PHASE4_CORRIDOR_CONSUMED_LOGISTICS_KEY: &str =
    "m4.phase4_corridor_consumed_logistics.v1";
pub const M4_PHASE4_CORRIDOR_SETTLED_LOGISTICS_KEY: &str =
    "m4.phase4_corridor_settled_logistics.v1";
pub const M4_PHASE4_CORRIDOR_TAIL_INPUTS_KEY: &str = "m4.phase4_corridor_tail_inputs.v1";
const MAX_PERSISTED_CORRIDOR_LOGISTICS_RECEIPTS: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistedCorridorLogisticsEvidenceV1 {
    pub settled_at_tick: u64,
    pub from_ledger: MaterialLedgerId,
    pub to_ledger: MaterialLedgerId,
    pub kind: String,
    pub route_id: Option<String>,
    pub route_ids: Vec<String>,
    pub arrived_amount: i64,
}

impl PersistedCorridorLogisticsEvidenceV1 {
    fn matches_corridor(
        &self,
        from_l: &MaterialLedgerId,
        to_l: &MaterialLedgerId,
        material_kind: &str,
        route_id: &str,
    ) -> bool {
        &self.from_ledger == from_l
            && &self.to_ledger == to_l
            && self.kind == material_kind
            && (self.route_id.as_deref() == Some(route_id)
                || self.route_ids.iter().any(|r| r == route_id))
    }
}

#[derive(Deserialize)]
struct DcModeProbe {
    #[serde(default)]
    mode: oasis7_agent_api::phase4_veteran_corridor_reputation::Phase4Wave2RuleModeV1,
}

pub(crate) fn is_phase4_wave2_corridor_mode_active(state: &WorldState) -> bool {
    state
        .module_states
        .get(KEY_DC)
        .and_then(|b| serde_json::from_slice::<DcModeProbe>(b).ok())
        .is_some_and(|dc| dc.mode.is_active())
}

pub(crate) fn is_phase4_wave2_corridor_mode_active_metered<E>(
    state: &WorldState,
    mut charge: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    charge(
        (state.module_states.len() as u64).min(64) + 1,
        KEY_DC.len() as u64,
    )?;
    let Some(raw) = state.module_states.get(KEY_DC) else {
        return Ok(false);
    };
    for ch in raw.chunks(256) {
        charge(1 + (ch.len() as u64).div_ceil(32), ch.len() as u64)?;
    }
    Ok(serde_json::from_slice::<DcModeProbe>(raw).is_ok_and(|dc| dc.mode.is_active()))
}

pub(crate) fn extract_corridor_logistics_evidence(
    t: u64,
    body: &WorldEventBody,
) -> Option<PersistedCorridorLogisticsEvidenceV1> {
    let mk = |f: &MaterialLedgerId,
              to: &MaterialLedgerId,
              k: &String,
              rid: &Option<String>,
              rids: Vec<String>,
              a: i64| {
        PersistedCorridorLogisticsEvidenceV1 {
            settled_at_tick: t,
            from_ledger: f.clone(),
            to_ledger: to.clone(),
            kind: k.clone(),
            route_id: rid.clone(),
            route_ids: rids,
            arrived_amount: a,
        }
    };
    match body {
        WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
            from_ledger,
            to_ledger,
            kind,
            received_amount,
            route_id,
            route_ids,
            ..
        }) => Some(mk(
            from_ledger,
            to_ledger,
            kind,
            route_id,
            route_ids.clone(),
            *received_amount,
        )),
        WorldEventBody::Domain(DomainEvent::MaterialTransferred {
            transfer_id: Some(_),
            from_ledger,
            to_ledger,
            kind,
            amount,
            distance_km: 0,
            route_id,
            ..
        }) => Some(mk(
            from_ledger,
            to_ledger,
            kind,
            route_id,
            Vec::new(),
            *amount,
        )),
        _ => None,
    }
}

fn w2_err(m: impl std::fmt::Display) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: format!("phase4_wave2: {m}"),
    }
}

pub(crate) fn resolve_principal_source_owner_id(state: &WorldState, principal_id: &str) -> String {
    if let Some(resolved) = state.resolved_agent_owner(principal_id)
        && !resolved.player_id.trim().is_empty()
    {
        return format!("player:{}", resolved.player_id.trim());
    }
    if let Some(claim) = state.agent_claims.get(principal_id) {
        let claimer = claim.claim_owner_id.trim();
        if !claimer.is_empty() {
            if let Some(resolved) = state.resolved_agent_owner(claimer)
                && !resolved.player_id.trim().is_empty()
            {
                return format!("player:{}", resolved.player_id.trim());
            }
            return format!("principal:{claimer}");
        }
    }
    if state.is_manufactured_agent(principal_id) {
        return String::new();
    }
    if state.agents.contains_key(principal_id) && principal_id != FAST_CORRIDOR_ESCROW_AGENT_ID {
        return format!("principal:{principal_id}");
    }
    String::new()
}

pub(crate) fn resolve_phase4_wave2_acquisition_reputation(
    state: &WorldState,
    agent_id: &str,
) -> Option<i64> {
    oasis7_world_state::merit_reputation_tracks::resolve_wave2_acquisition_reputation_at(
        state, agent_id, state.time,
    )
}

fn overlapping_spatial_storm_ids_for_corridor(
    state: &WorldState,
    subject: &CorridorSubjectKindV1,
    prov: &str,
    recv: &str,
    opens: u64,
    closes: u64,
) -> Result<Vec<String>, WorldError> {
    if !state.has_spatial_beacon_registry() {
        return Ok(Vec::new());
    }
    let reg = state.spatial_beacon_registry()?;
    let (mut chunks, mut edge) = (BTreeSet::new(), None);
    let add_led = |chunks: &mut BTreeSet<_>, l: &MaterialLedgerId| {
        if let Some(ch) = state.ledger_spatial_chunk_at(l, state.time) {
            chunks.insert(ch);
        }
    };
    match subject {
        CorridorSubjectKindV1::ColocatedElectricityDelivery { location_id } => {
            chunks.extend(
                reg.site_environments
                    .values()
                    .filter(|e| &e.location_id == location_id)
                    .map(|e| e.chunk_coord),
            );
            if chunks.is_empty() {
                for pid in [prov, recv] {
                    add_led(&mut chunks, &MaterialLedgerId::agent(pid));
                }
            }
        }
        CorridorSubjectKindV1::TerminalMaterialTransfer { route_id, .. } => {
            edge = Some(route_id.as_str());
            let (fl, tl) = state.logistics_routes.get(route_id).map_or_else(
                || (MaterialLedgerId::agent(prov), MaterialLedgerId::agent(recv)),
                |r| (r.from_ledger.clone(), r.to_ledger.clone()),
            );
            add_led(&mut chunks, &fl);
            add_led(&mut chunks, &tl);
        }
    }
    Ok(reg
        .spatial_crises_v2
        .values()
        .filter(|c| {
            let end_t = c
                .resolved_at_tick
                .map_or(c.active_until_tick, |r| r.min(c.active_until_tick));
            let hit = match &c.anchor {
                SpatialCrisisAnchor::LogisticsEdge(e) => edge == Some(e.as_str()),
                SpatialCrisisAnchor::Chunk(ch) => chunks.contains(ch),
            };
            c.modifier != CrisisRuleModifier::identity()
                && end_t > c.active_from_tick
                && c.active_from_tick < closes
                && end_t > opens
                && hit
        })
        .map(|c| c.crisis_id.clone())
        .collect())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliverFastCorridorRangeRequestV1 {
    pub request_id: String,
    pub corridor_id: String,
    pub checkpoint_index: u8,
    pub unit_start: u64,
    pub unit_end: u64,
    #[serde(default)]
    pub settled_logistics_event_id: Option<u64>,
}

impl DeliverFastCorridorRangeRequestV1 {
    fn to_units_input(&self, delivered_at_tick: u64) -> DeliverCorridorUnitsInputV1 {
        DeliverCorridorUnitsInputV1 {
            request_id: self.request_id.clone(),
            corridor_id: self.corridor_id.clone(),
            checkpoint_index: self.checkpoint_index,
            unit_start: self.unit_start,
            unit_end: self.unit_end,
            delivered_at_tick,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleFastCorridorTailRequestV1 {
    pub request_id: String,
    pub corridor_id: String,
    pub checkpoint_index: u8,
    pub receiver_revoked_access_or_buffer_full: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordVerifiedExchangeLegInputV1 {
    pub receipt_id: String,
    pub from_agent_id: String,
    pub to_agent_id: String,
    pub asset_kind: String,
    pub quantity: u64,
    pub unit_work_weight: u64,
    #[serde(default)]
    pub settled_at_tick: Option<u64>,
}

impl World {
    fn with_atomic_world_tx<T>(
        &mut self,
        f: impl FnOnce(&mut World) -> Result<T, WorldError>,
    ) -> Result<T, WorldError> {
        let mut staged = self.clone();
        let out = f(&mut staged)?;
        *self = staged;
        Ok(out)
    }
    fn load_w2<T: DeserializeOwned + Default>(&self, k: &str) -> Result<T, WorldError> {
        self.state
            .module_states
            .get(k)
            .map(|b| serde_json::from_slice(b))
            .transpose()
            .map_err(w2_err)
            .map(Option::unwrap_or_default)
    }
    fn save_w2<T: Serialize>(&mut self, k: &str, tid: String, v: &T) -> Result<(), WorldError> {
        let state = serde_json::to_vec(v).map_err(w2_err)?;
        let u = ModuleStateUpdate {
            module_id: k.into(),
            trace_id: tid,
            state,
        };
        self.append_event(WorldEventBody::ModuleStateUpdated(u), None)
            .map(|_| ())
    }
    pub(crate) fn persist_phase4_corridor_logistics_events(
        &mut self,
        items: &[(WorldEventId, u64, WorldEventBody)],
    ) -> Result<Option<WorldEvent>, WorldError> {
        if items.is_empty() || !is_phase4_wave2_corridor_mode_active(&self.state) {
            return Ok(None);
        }
        let matched: Vec<_> = items
            .iter()
            .filter_map(|(id, tick, body)| {
                extract_corridor_logistics_evidence(*tick, body).map(|ev| (*id, ev))
            })
            .collect();
        if matched.is_empty() {
            return Ok(None);
        }
        let mut store: BTreeMap<u64, PersistedCorridorLogisticsEvidenceV1> =
            self.load_w2(M4_PHASE4_CORRIDOR_SETTLED_LOGISTICS_KEY)?;
        let last_id = matched.last().map_or(0, |(id, _)| *id);
        for (id, ev) in matched {
            store.insert(id, ev);
        }
        while store.len() > MAX_PERSISTED_CORRIDOR_LOGISTICS_RECEIPTS {
            store.pop_first();
        }
        self.save_w2(
            M4_PHASE4_CORRIDOR_SETTLED_LOGISTICS_KEY,
            format!("p4-cor-settled-log-{last_id}"),
            &store,
        )?;
        Ok(self.journal.events.last().cloned())
    }
    fn ensure_corridor_escrow_registered(&mut self) -> Result<(), WorldError> {
        if !self
            .state
            .agents
            .contains_key(FAST_CORRIDOR_ESCROW_AGENT_ID)
        {
            let reg = DomainEvent::AgentRegistered {
                registration_contract_version: 0,
                agent_id: FAST_CORRIDOR_ESCROW_AGENT_ID.into(),
                pos: GeoPos::new(0, 0, 0),
            };
            self.append_event(WorldEventBody::Domain(reg), None)?;
        }
        Ok(())
    }
    fn transfer_resource_journaled(
        &mut self,
        from: &str,
        to: &str,
        kind: ResourceKind,
        amount: i64,
    ) -> Result<(), WorldError> {
        if amount > 0 {
            let tr = DomainEvent::ResourceTransferred {
                from_agent_id: from.into(),
                to_agent_id: to.into(),
                kind,
                amount,
            };
            self.append_event(WorldEventBody::Domain(tr), None)?;
        }
        Ok(())
    }
    pub fn enable_phase4_wave2_doctrine_corridor_and_merit(&mut self) -> Result<(), WorldError> {
        self.with_atomic_world_tx(|tx| {
            let mut dc: DcLed = tx.load_w2(KEY_DC)?;
            dc.mode = Phase4Wave2RuleModeV1::ActiveV1;
            let mut mr: MrLed = tx.load_w2(KEY_MR)?;
            mr.mode = Phase4Wave2RuleModeV1::ActiveV1;
            tx.save_w2(KEY_DC, "p4-w2-dc-enable".into(), &dc)?;
            tx.save_w2(KEY_MR, "p4-w2-mr-enable".into(), &mr)
        })
    }
    pub fn activate_fast_corridor_journaled(
        &mut self,
        request_id: &str,
        template: CorridorTemplateV1,
    ) -> Result<CorridorActivationReceiptV1, WorldError> {
        self.with_atomic_world_tx(|tx| {
            let mut dc: DcLed = tx.load_w2(KEY_DC)?;
            if dc.corridor_activation_receipts.contains_key(request_id) {
                return dc
                    .activate_corridor_template_v1(request_id, template, tx.state.time)
                    .map_err(w2_err);
            }
            let prov = template.provider_principal_id.clone();
            let recv = template.receiver_principal_id.clone();
            if prov == FAST_CORRIDOR_ESCROW_AGENT_ID || recv == FAST_CORRIDOR_ESCROW_AGENT_ID {
                return Err(w2_err("corridor_escrow_cannot_be_principal"));
            }
            let data_bal = |id: &String| -> Result<i64, WorldError> {
                tx.state
                    .agents
                    .get(id)
                    .map(|a| a.state.resources.get(ResourceKind::Data))
                    .ok_or_else(|| WorldError::AgentNotFound {
                        agent_id: id.clone(),
                    })
            };
            let (prov_bal, recv_bal) = (data_bal(&prov)?, data_bal(&recv)?);
            let rec = dc
                .activate_corridor_template_v1(request_id, template, tx.state.time)
                .map_err(w2_err)?;
            let fees = u128::from(rec.locked_operational_fee_data)
                + u128::from(rec.locked_closure_fee_data);
            let recv_u128 = rec
                .locked_receiver_price_data
                .checked_add(fees)
                .ok_or_else(|| w2_err("receiver_hold_overflow"))?;
            let recv_debit =
                i64::try_from(recv_u128).map_err(|_| w2_err("receiver_hold_exceeds_i64"))?;
            let prov_debit = i64::try_from(rec.locked_provider_collateral_data)
                .map_err(|_| w2_err("provider_collateral_exceeds_i64"))?;
            for (who, have, need) in [(&recv, recv_bal, recv_debit), (&prov, prov_bal, prov_debit)]
            {
                if have < need {
                    return Err(WorldError::ResourceBalanceInvalid {
                        reason: format!("principal `{who}` insufficient Data"),
                    });
                }
            }
            if recv_debit > 0 || prov_debit > 0 {
                let esc = FAST_CORRIDOR_ESCROW_AGENT_ID;
                tx.ensure_corridor_escrow_registered()?;
                tx.transfer_resource_journaled(&recv, esc, ResourceKind::Data, recv_debit)?;
                tx.transfer_resource_journaled(&prov, esc, ResourceKind::Data, prov_debit)?;
            }
            tx.save_w2(KEY_DC, format!("p4-corridor-act-{request_id}"), &dc)?;
            Ok(rec)
        })
    }
    pub fn deliver_fast_corridor_range_journaled(
        &mut self,
        req: DeliverFastCorridorRangeRequestV1,
    ) -> Result<CorridorDeliveryReceiptV1, WorldError> {
        self.with_atomic_world_tx(|tx| {
            let mut dc: DcLed = tx.load_w2(KEY_DC)?;
            if dc.corridor_delivery_receipts.contains_key(&req.request_id) {
                return dc
                    .deliver_corridor_checkpoint_range_v1(req.to_units_input(tx.state.time))
                    .map_err(w2_err);
            }
            let inst = dc
                .corridors
                .get(&req.corridor_id)
                .ok_or_else(|| w2_err("corridor_not_found"))?;
            let prov = inst.template.provider_principal_id.clone();
            let recv = inst.template.receiver_principal_id.clone();
            let subject = inst.template.subject.clone();
            let units_u64 = req
                .unit_end
                .checked_sub(req.unit_start)
                .filter(|&u| u > 0)
                .ok_or_else(|| w2_err("invalid_delivery_unit_range"))?;
            let units_i64 =
                i64::try_from(units_u64).map_err(|_| w2_err("delivery_units_exceed_i64"))?;
            let rec = match subject {
                CorridorSubjectKindV1::ColocatedElectricityDelivery { location_id } => {
                    if req.settled_logistics_event_id.is_some() {
                        return Err(w2_err("electricity_corridor_rejects_logistics_event_id"));
                    }
                    let rec = dc
                        .deliver_corridor_checkpoint_range_v1(req.to_units_input(tx.state.time))
                        .map_err(w2_err)?;
                    let (pl, rl, anc) = (
                        tx.state.agent_location_authorities.get(&prov),
                        tx.state.agent_location_authorities.get(&recv),
                        tx.state.location_anchors.get(&location_id),
                    );
                    if (anc.is_some() || pl.is_some() || rl.is_some())
                        && (!anc.is_none_or(|a| a.active)
                            || ![pl, rl]
                                .into_iter()
                                .all(|l| l.is_some_and(|x| x.active && x.location_id == location_id)))
                    {
                        return Err(w2_err("principals_not_colocated_at_corridor_location"));
                    } else if tx.state.agents.get(&prov).map(|a| a.state.pos).is_none_or(|p| Some(p) != tx.state.agents.get(&recv).map(|a| a.state.pos)) {
                        return Err(w2_err("principals_not_colocated_in_space"));
                    }
                    if tx.state.agents.get(&prov).map_or(0, |a| a.state.resources.get(ResourceKind::Electricity)) < units_i64 {
                        return Err(WorldError::ResourceBalanceInvalid { reason: format!("provider `{prov}` insufficient Electricity") });
                    }
                    tx.transfer_resource_journaled(&prov, &recv, ResourceKind::Electricity, units_i64)?;
                    rec
                }
                CorridorSubjectKindV1::TerminalMaterialTransfer {
                    route_id,
                    material_kind,
                } => {
                    let from_l = MaterialLedgerId::agent(&prov);
                    let to_l = MaterialLedgerId::agent(&recv);
                    let mut consumed: BTreeMap<u64, u64> =
                        tx.load_w2(M4_PHASE4_CORRIDOR_CONSUMED_LOGISTICS_KEY)?;
                    if let Some(ev_id) = req.settled_logistics_event_id {
                        let persisted: BTreeMap<u64, PersistedCorridorLogisticsEvidenceV1> =
                            tx.load_w2(M4_PHASE4_CORRIDOR_SETTLED_LOGISTICS_KEY)?;
                        let evidence = if let Some(saved) = persisted.get(&ev_id).cloned() {
                            saved
                        } else {
                            let ev = tx
                                .journal
                                .events
                                .iter()
                                .find(|e| e.id == ev_id)
                                .ok_or_else(|| w2_err("settled_logistics_event_not_found"))?;
                            extract_corridor_logistics_evidence(ev.time, &ev.body)
                                .ok_or_else(|| w2_err("settled_logistics_event_mismatch"))?
                        };
                        if !evidence.matches_corridor(&from_l, &to_l, &material_kind, &route_id) {
                            return Err(w2_err("settled_logistics_event_mismatch"));
                        }
                        let arrived_u64 = u64::try_from(evidence.arrived_amount.max(0)).unwrap_or(0);
                        let used = consumed.get(&ev_id).copied().unwrap_or(0);
                        let next_used = used
                            .checked_add(units_u64)
                            .filter(|&n| n <= arrived_u64)
                            .ok_or_else(|| w2_err("settled_logistics_receipt_units_exhausted"))?;
                        let rec = dc
                            .deliver_corridor_checkpoint_range_v1(
                                req.to_units_input(evidence.settled_at_tick),
                            )
                            .map_err(w2_err)?;
                        consumed.insert(ev_id, next_used);
                        tx.save_w2(
                            M4_PHASE4_CORRIDOR_CONSUMED_LOGISTICS_KEY,
                            format!("p4-cor-log-{}", req.request_id),
                            &consumed,
                        )?;
                        rec
                    } else {
                        let action = Action::TransferMaterial {
                            requester_agent_id: prov.clone(),
                            from_ledger: from_l,
                            to_ledger: to_l,
                            kind: material_kind,
                            amount: units_i64,
                            distance_km: 0,
                            priority: None,
                            route_id: None,
                            route_ids: vec![route_id],
                            auto_reroute: false,
                        };
                        let action_id = tx.next_action_id;
                        tx.next_action_id = tx.next_action_id.saturating_add(1);
                        let tr_req = TransferRequest::from_action(action_id, &action)
                            .ok_or_else(|| w2_err("transfer_request_build_failed"))?;
                        match transfer_hot(tx, tr_req) {
                            DomainEvent::ActionRejected { reason, .. } => {
                                return Err(w2_err(format!("native_logistics_rejected: {reason:?}")));
                            }
                            DomainEvent::MaterialTransitStarted { .. } => {
                                return Err(w2_err(
                                    "nonzero_distance_material_corridor_requires_settled_transit_receipt",
                                ));
                            }
                            ev @ DomainEvent::MaterialTransferred { .. } => {
                                let rec = dc
                                    .deliver_corridor_checkpoint_range_v1(
                                        req.to_units_input(tx.state.time),
                                    )
                                    .map_err(w2_err)?;
                                let ev_id = tx.append_event(WorldEventBody::Domain(ev), None)?;
                                consumed.insert(ev_id, units_u64);
                                tx.save_w2(
                                    M4_PHASE4_CORRIDOR_CONSUMED_LOGISTICS_KEY,
                                    format!("p4-cor-log-{}", req.request_id),
                                    &consumed,
                                )?;
                                rec
                            }
                            _ => return Err(w2_err("unexpected_native_logistics_event")),
                        }
                    }
                }
            };
            let payout_i64 = i64::try_from(
                u128::from(rec.paid_to_provider_data)
                    + u128::from(rec.released_to_provider_collateral_data),
            )
            .map_err(|_| w2_err("payout_exceeds_i64"))?;
            tx.transfer_resource_journaled(
                FAST_CORRIDOR_ESCROW_AGENT_ID,
                &prov,
                ResourceKind::Data,
                payout_i64,
            )?;
            tx.save_w2(KEY_DC, format!("p4-corridor-del-{}", req.request_id), &dc)?;
            let mut cred: BTreeMap<String, u64> =
                tx.load_w2(M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY)?;
            cred.insert(req.request_id.clone(), tx.state.time);
            tx.save_w2(
                M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY,
                format!("p4-corridor-cred-{}", req.request_id),
                &cred,
            )?;
            Ok(rec)
        })
    }
    pub fn settle_fast_corridor_tail_journaled(
        &mut self,
        req: SettleFastCorridorTailRequestV1,
    ) -> Result<CorridorCheckpointSettlementReceiptV1, WorldError> {
        self.with_atomic_world_tx(|tx| {
            let mut dc: DcLed = tx.load_w2(KEY_DC)?;
            let mut tail_inputs: BTreeMap<String, (String, u8, bool)> =
                tx.load_w2(M4_PHASE4_CORRIDOR_TAIL_INPUTS_KEY)?;
            if let Some((_, saved_rec)) = dc.corridor_tail_receipts.get(&req.request_id) {
                if !dc.mode.is_active() {
                    return Err(w2_err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled));
                }
                let ok = tail_inputs.get(&req.request_id).map_or_else(
                    || {
                        saved_rec.corridor_id == req.corridor_id
                            && saved_rec.checkpoint_index == req.checkpoint_index
                    },
                    |(cid, cp, rev)| {
                        cid == &req.corridor_id
                            && *cp == req.checkpoint_index
                            && *rev == req.receiver_revoked_access_or_buffer_full
                    },
                );
                return if ok {
                    Ok(saved_rec.clone())
                } else {
                    Err(w2_err(Phase4Wave2ContractErrorV1::SemanticConflict))
                };
            }
            let inst = dc
                .corridors
                .get(&req.corridor_id)
                .ok_or_else(|| w2_err("corridor_not_found"))?;
            let (prov, recv, subj) = (
                inst.template.provider_principal_id.clone(),
                inst.template.receiver_principal_id.clone(),
                inst.template.subject.clone(),
            );
            let fee_refund = u128::from(inst.template.operational_fee_hold_data)
                + u128::from(inst.template.closure_fee_hold_data);
            let cp = inst
                .checkpoints
                .get(usize::from(req.checkpoint_index))
                .ok_or_else(|| w2_err("checkpoint_out_of_bounds"))?;
            let (opens, closes) = (
                cp.spec.opens_at_tick,
                cp.spec
                    .due_at_tick
                    .saturating_add(inst.template.grace_ticks_q),
            );
            let storms = overlapping_spatial_storm_ids_for_corridor(
                &tx.state, &subj, &prov, &recv, opens, closes,
            )?;
            let ex = CorridorTailExemptionFactsV1 {
                receiver_revoked_access_or_buffer_full: req.receiver_revoked_access_or_buffer_full,
                overlapping_confirmed_storm_crisis_ids: storms,
            };
            let rec = dc
                .settle_corridor_checkpoint_tail_v1(SettleCorridorCheckpointTailInputV1 {
                    request_id: req.request_id.clone(),
                    corridor_id: req.corridor_id.clone(),
                    checkpoint_index: req.checkpoint_index,
                    current_tick: tx.state.time,
                    exemption_facts: ex,
                })
                .map_err(w2_err)?;
            let closed = dc
                .corridors
                .get(&req.corridor_id)
                .is_some_and(|c| c.checkpoints.iter().all(|x| x.tail_closed));
            let recv_u128 = u128::from(rec.refunded_to_receiver_price_data)
                + u128::from(rec.compensated_to_receiver_collateral_data)
                + if closed { fee_refund } else { 0 };
            let to_recv =
                i64::try_from(recv_u128).map_err(|_| w2_err("recv_refund_exceeds_i64"))?;
            let to_prov = i64::try_from(rec.released_to_provider_collateral_data)
                .map_err(|_| w2_err("prov_release_exceeds_i64"))?;
            tx.transfer_resource_journaled(
                FAST_CORRIDOR_ESCROW_AGENT_ID,
                &recv,
                ResourceKind::Data,
                to_recv,
            )?;
            tx.transfer_resource_journaled(
                FAST_CORRIDOR_ESCROW_AGENT_ID,
                &prov,
                ResourceKind::Data,
                to_prov,
            )?;
            tx.save_w2(KEY_DC, format!("p4-corridor-tail-{}", req.request_id), &dc)?;
            tail_inputs.insert(
                req.request_id.clone(),
                (
                    req.corridor_id.clone(),
                    req.checkpoint_index,
                    req.receiver_revoked_access_or_buffer_full,
                ),
            );
            tx.save_w2(
                M4_PHASE4_CORRIDOR_TAIL_INPUTS_KEY,
                format!("p4-corridor-tail-in-{}", req.request_id),
                &tail_inputs,
            )?;
            let mut mr: MrLed = tx.load_w2(KEY_MR)?;
            if mr.mode.is_active() {
                let po = resolve_principal_source_owner_id(&tx.state, &prov);
                let ro = resolve_principal_source_owner_id(&tx.state, &recv);
                let p_gen = sync_merit_tenure_gen(&tx.state, &mut mr, &prov)?;
                mr.record_corridor_checkpoint_outcome_v1(CorridorReliabilitySampleV1 {
                    receipt_id: format!("cor-tail:{}:{}", req.corridor_id, req.checkpoint_index),
                    provider_principal_id: prov,
                    provider_source_owner_id: po,
                    provider_tenure_generation: p_gen,
                    receiver_principal_id: recv,
                    receiver_source_owner_id: ro,
                    work_units_delivered: rec.delivered_units,
                    completed_on_time: rec.completed_on_time,
                    disposition: rec.disposition,
                    settled_at_tick: rec.settled_at_tick,
                })
                .map_err(w2_err)?;
                tx.save_w2(KEY_MR, format!("p4-merit-cor-tail-{}", req.request_id), &mr)?;
            }
            Ok(rec)
        })
    }
    pub fn record_verified_exchange_leg_for_merit_journaled(
        &mut self,
        input: RecordVerifiedExchangeLegInputV1,
    ) -> Result<(), WorldError> {
        self.with_atomic_world_tx(|tx| {
            let mut mr: MrLed = tx.load_w2(KEY_MR)?;
            if !mr.mode.is_active() {
                return Err(w2_err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled));
            }
            if let Some(existing) = mr
                .transfer_legs
                .iter()
                .find(|s| s.receipt_id == input.receipt_id)
            {
                if existing.from_principal_id == input.from_agent_id
                    && existing.to_principal_id == input.to_agent_id
                    && existing.asset_kind == input.asset_kind
                    && existing.quantity == input.quantity
                    && existing.unit_work_weight == input.unit_work_weight
                    && input
                        .settled_at_tick
                        .is_none_or(|t| t == existing.settled_at_tick)
                {
                    return Ok(());
                }
                return Err(w2_err(Phase4Wave2ContractErrorV1::SemanticConflict));
            }
            let fo = resolve_principal_source_owner_id(&tx.state, &input.from_agent_id);
            let to = resolve_principal_source_owner_id(&tx.state, &input.to_agent_id);
            let fg = sync_merit_tenure_gen(&tx.state, &mut mr, &input.from_agent_id)?;
            let tg = sync_merit_tenure_gen(&tx.state, &mut mr, &input.to_agent_id)?;
            mr.record_exchange_transfer_leg_v1(AssetTransferLegSampleV1 {
                receipt_id: input.receipt_id.clone(),
                from_principal_id: input.from_agent_id,
                from_tenure_generation: fg,
                to_principal_id: input.to_agent_id,
                to_tenure_generation: tg,
                from_source_owner_id: fo,
                to_source_owner_id: to,
                asset_kind: input.asset_kind,
                quantity: input.quantity,
                unit_work_weight: input.unit_work_weight,
                settled_at_tick: input.settled_at_tick.unwrap_or(tx.state.time),
            })
            .map_err(w2_err)?;
            tx.save_w2(KEY_MR, format!("p4-merit-exch-{}", input.receipt_id), &mr)
        })
    }
}

fn sync_merit_tenure_gen(
    state: &WorldState,
    mr: &mut MrLed,
    principal_id: &str,
) -> Result<u64, WorldError> {
    let g = authoritative_principal_tenure_generation(state, mr, principal_id);
    if g > mr.current_tenure_generation(principal_id) {
        mr.rotate_principal_tenure_generation_v1(principal_id, g)
            .map_err(w2_err)?;
    }
    Ok(g)
}

#[cfg(all(not(target_arch = "wasm32"), test))]
mod tests;
