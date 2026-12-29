//! Journaled runtime `liquid OC` (`u128 / decimals = 9`) coordination escrows, soft-season
//! peacetime chapter monument finalization, and serial `SC-32` pilot exclusivity (`#11110`).

use std::collections::BTreeMap;

use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    ChapterMonumentArchiveV1, CoordinationEscrowReceiptV1, EscrowFundingCheckInputV1,
    OutcomeBountyPredicateV1, PeacetimeInstitutionExemplarIdV1, PeacetimeMilestoneEntryV1,
    Phase4Wave3ContractErrorV1 as E3, Phase4Wave3RuleModeV1, SponsorshipTargetKindV1,
};
use oasis7_agent_api::spatial_beacon::EscrowSettlementCurrency;
use oasis7_agent_api::world_action::MaterialLedgerId;
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR,
};
use oasis7_world_state::peacetime_coordination_and_season::{
    ContributeStormMutualAidInputV1, M4_PHASE4_PEACETIME_COORDINATION_STATE_KEY as KEY_P3,
    OpenOutcomeBountyInputV1, OutcomeBountyProofFactsV1,
    PeacetimeCoordinationAndSeasonLedgerV1 as P3Led, RecordCommemorativeSponsorshipInputV1,
    RegisterStormClaimInputV1, SettleOutcomeBountyInputV1, StormMutualAidSettlementResultV1,
};
use oasis7_world_state::spatial_storm_upside::evaluate_beacon_storm_emergency_relief_v1;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

use super::institutions::storm_receipt_verifier::{
    ConsumedStormClaimReceiptsLedgerV1, MAX_CONSUMED_STORM_CLAIM_RECEIPTS,
    SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY,
};
use crate::{DomainEvent, World, WorldError, WorldEventBody};

pub const PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID: &str =
    "__system.peacetime_coordination_escrow.v1";
pub const COMMEMORATIVE_PUBLIC_SINK_ACCOUNT_ID: &str = "__system.commemorative_public_sink.v1";
pub const M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY: &str = "m4.phase4_wave3_settled_transits.v1";
const CORRIDOR_SETTLED_LOGISTICS_KEY: &str = "m4.phase4_corridor_settled_logistics.v1";
const SC32_STORM_POOL_MODULE_ID: &str = "module.sc32.inst_storm_insurance_pool";
const MAX_PERSISTED_WAVE3_TRANSIT_DELIVERIES: usize = 4_096;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct PersistedWave3TransitDeliveryV1 {
    pub requester_agent_id: String,
    pub from_ledger: MaterialLedgerId,
    pub to_ledger: MaterialLedgerId,
    pub kind: String,
    pub received_amount: i64,
}

#[derive(Debug, Clone, Deserialize)]
struct SettledLogisticsRowV1 {
    from_ledger: MaterialLedgerId,
    to_ledger: MaterialLedgerId,
    kind: String,
    arrived_amount: i64,
}

#[derive(Deserialize)]
struct W3ModeProbe {
    #[serde(default)]
    mode: Phase4Wave3RuleModeV1,
}

pub(crate) fn is_phase4_wave3_peacetime_mode_active(state: &crate::WorldState) -> bool {
    state
        .module_states
        .get(KEY_P3)
        .and_then(|b| serde_json::from_slice::<W3ModeProbe>(b).ok())
        .is_some_and(|l| l.mode == Phase4Wave3RuleModeV1::ActiveV1)
}

pub(crate) fn is_phase4_wave3_peacetime_mode_active_metered<E>(
    state: &crate::WorldState,
    mut charge: impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<bool, E> {
    charge(
        (state.module_states.len() as u64).min(64) + 1,
        KEY_P3.len() as u64,
    )?;
    let Some(raw) = state.module_states.get(KEY_P3) else {
        return Ok(false);
    };
    for ch in raw.chunks(256) {
        charge(1 + (ch.len() as u64).div_ceil(32), ch.len() as u64)?;
    }
    Ok(serde_json::from_slice::<W3ModeProbe>(raw)
        .is_ok_and(|l| l.mode == Phase4Wave3RuleModeV1::ActiveV1))
}

fn retry_receipt_id_matches_committed(
    raw: &str,
    saved: &str,
    proof: &OutcomeBountyProofFactsV1,
) -> bool {
    if raw.is_empty() || raw.trim() != raw {
        return false;
    }
    if raw == saved {
        return true;
    }
    match proof {
        OutcomeBountyProofFactsV1::PioneerWindowCompliantTransfer { .. } => {
            let key = raw.strip_prefix("pioneer_window_transfer:").unwrap_or(raw);
            !key.is_empty()
                && key.trim() == key
                && saved.strip_prefix("pioneer_window_transfer:") == Some(key)
        }
        OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery { .. } => {
            let (kind, digits) = if let Some(d) = raw.strip_prefix("direct_transfer_receipt:") {
                (Some("direct_transfer_receipt:"), d)
            } else if let Some(d) = raw.strip_prefix("transit_event:") {
                (Some("transit_event:"), d)
            } else {
                (None, raw)
            };
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return false;
            }
            let Ok(id) = digits.parse::<u64>() else {
                return false;
            };
            match kind {
                Some(pfx) => saved == format!("{pfx}{id}"),
                None => {
                    saved == format!("direct_transfer_receipt:{id}")
                        || saved == format!("transit_event:{id}")
                }
            }
        }
    }
}

fn w3_err(m: impl std::fmt::Display) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: format!("phase4_wave3: {m}"),
    }
}

fn is_sys_acct(id: &str) -> bool {
    matches!(
        id.trim(),
        PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID | COMMEMORATIVE_PUBLIC_SINK_ACCOUNT_ID
    )
}

fn claimer_owns_source_ledger(
    state: &crate::WorldState,
    from_ledger: &MaterialLedgerId,
    claimer: &str,
) -> bool {
    match from_ledger {
        MaterialLedgerId::Agent(id) => id == claimer,
        MaterialLedgerId::Site(site) => state.factory_site_authorities.get(site).is_some_and(|a| {
            a.site_id == *site && a.authority_revision > 0 && a.owner_agent_id == claimer
        }),
        MaterialLedgerId::Factory(fid) => {
            state
                .factories
                .get(fid)
                .is_some_and(|f| f.factory_id == *fid && f.builder_agent_id == claimer)
                || state
                    .factory_recycle_receipts
                    .get(fid)
                    .is_some_and(|r| r.factory_id == *fid && r.operator_agent_id == claimer)
        }
        MaterialLedgerId::World => false,
    }
}

fn resolve_facility_destination_ledger(
    state: &crate::WorldState,
    facility_id: &str,
) -> Option<MaterialLedgerId> {
    if facility_id.is_empty() || facility_id.trim() != facility_id {
        return None;
    }
    if let Some(id) = facility_id.strip_prefix("factory:") {
        return (!id.is_empty() && id.trim() == id)
            .then(|| MaterialLedgerId::Factory(id.to_string()));
    }
    if let Some(id) = facility_id.strip_prefix("site:") {
        return (!id.is_empty() && id.trim() == id).then(|| MaterialLedgerId::Site(id.to_string()));
    }
    if facility_id.starts_with("agent:") || facility_id == "world" {
        return None;
    }
    let fac_led = MaterialLedgerId::Factory(facility_id.to_string());
    let site_led = MaterialLedgerId::Site(facility_id.to_string());
    let has_fac = state.factories.contains_key(facility_id)
        || state.retired_factory_ids.contains(facility_id)
        || state.factory_recycle_receipts.contains_key(facility_id)
        || state.material_ledgers.contains_key(&fac_led);
    let has_site = state.location_anchors.contains_key(facility_id)
        || state.factory_site_authorities.contains_key(facility_id)
        || state.material_ledgers.contains_key(&site_led);
    match (has_fac, has_site) {
        (true, false) => Some(fac_led),
        (false, true) => Some(site_led),
        _ => None,
    }
}

impl World {
    fn with_w3_tx<T>(
        &mut self,
        f: impl FnOnce(&mut World) -> Result<T, WorldError>,
    ) -> Result<T, WorldError> {
        let mut staged = self.clone();
        let out = f(&mut staged)?;
        *self = staged;
        Ok(out)
    }

    fn load_w3<T: DeserializeOwned + Default>(&self, k: &str) -> Result<T, WorldError> {
        self.state
            .module_states
            .get(k)
            .map(|b| serde_json::from_slice(b))
            .transpose()
            .map_err(w3_err)
            .map(Option::unwrap_or_default)
    }

    fn save_raw_w3(&mut self, k: &str, tid: String, state: Vec<u8>) -> Result<(), WorldError> {
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: k.into(),
                trace_id: tid,
                state,
            }),
            None,
        )
        .map(|_| ())
    }

    fn save_w3<T: Serialize>(&mut self, k: &str, tid: String, v: &T) -> Result<(), WorldError> {
        let state = serde_json::to_vec(v).map_err(w3_err)?;
        self.save_raw_w3(k, tid, state)
    }

    fn resolve_peacetime_account_key(&self, id: &str) -> Result<String, WorldError> {
        if is_sys_acct(id) {
            return Ok(id.to_string());
        }
        self.state
            .resolve_agent_owner_account_id(id)
            .map_err(w3_err)
            .map(|opt| opt.unwrap_or_else(|| id.to_string()))
    }

    fn funding_for(
        &self,
        principal: &str,
        req_oc: u128,
        attempted_restricted: u128,
    ) -> Result<EscrowFundingCheckInputV1, WorldError> {
        if is_sys_acct(principal) {
            return Err(w3_err("system_escrow_cannot_be_principal"));
        }
        let account_key = self.resolve_peacetime_account_key(principal)?;
        let b = self
            .state
            .main_token_balances
            .get(&account_key)
            .cloned()
            .unwrap_or_default();
        Ok(EscrowFundingCheckInputV1 {
            available_liquid_oc: b.liquid_balance,
            restricted_starter_claim_oc: b.restricted_starter_claim_balance,
            held_oc: b.vested_balance,
            requested_escrow_oc: req_oc,
            attempted_restricted_or_held_oc: attempted_restricted,
        })
    }

    fn transfer_liquid_oc_journaled(
        &mut self,
        from: &str,
        to: &str,
        amount: u128,
        memo: String,
    ) -> Result<(), WorldError> {
        if amount == 0 {
            return Ok(());
        }
        let from_key = self.resolve_peacetime_account_key(from)?;
        let to_key = self.resolve_peacetime_account_key(to)?;
        let nonce = self
            .state
            .main_token_transfer_nonces
            .get(&from_key)
            .copied()
            .unwrap_or(0)
            .checked_add(1)
            .ok_or_else(|| w3_err("nonce_overflow"))?;
        let ev = DomainEvent::MainTokenTransferred {
            from_account_id: from_key,
            to_account_id: to_key,
            amount,
            nonce,
            asset_id: None,
            memo: Some(memo),
        };
        self.append_event(WorldEventBody::Domain(ev), None)
            .map(|_| ())
    }

    fn verify_and_canonicalize_bounty_proof(
        &self,
        claimer: &str,
        receipt_id: &str,
        proof: &OutcomeBountyProofFactsV1,
    ) -> Result<String, WorldError> {
        if receipt_id.is_empty() || receipt_id.trim() != receipt_id {
            return Err(w3_err(E3::PredicateVerificationFailed));
        }
        match proof {
            OutcomeBountyProofFactsV1::PioneerWindowCompliantTransfer {
                window_id,
                actual_recipient_id,
            } => {
                let raw_key = receipt_id
                    .strip_prefix("pioneer_window_transfer:")
                    .unwrap_or(receipt_id);
                if raw_key.is_empty() || raw_key.trim() != raw_key {
                    return Err(w3_err(E3::PredicateVerificationFailed));
                }
                let fr: FrontierSurveyLedgerV1 = self.load_w3(KEY_FR)?;
                let (_, win) = fr
                    .window_transfer_receipts
                    .get(raw_key)
                    .ok_or_else(|| w3_err(E3::PredicateVerificationFailed))?;
                let from_claimer = fr.deep_survey_receipts.values().any(|(_, orig)| {
                    orig.site_id == win.site_id && orig.holder_owner_id == claimer
                });
                if &win.site_id != window_id
                    || &win.holder_owner_id != actual_recipient_id
                    || !from_claimer
                {
                    return Err(w3_err(E3::PredicateVerificationFailed));
                }
                Ok(format!("pioneer_window_transfer:{raw_key}"))
            }
            OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery {
                facility_id,
                material_kind,
                arrived_units,
            } => {
                let (explicit_kind, raw_digits) =
                    if let Some(d) = receipt_id.strip_prefix("direct_transfer_receipt:") {
                        (Some("direct"), d)
                    } else if let Some(d) = receipt_id.strip_prefix("transit_event:") {
                        (Some("transit"), d)
                    } else {
                        (None, receipt_id)
                    };
                if raw_digits.is_empty() || !raw_digits.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(w3_err(E3::PredicateVerificationFailed));
                }
                let id = raw_digits
                    .parse::<u64>()
                    .map_err(|_| w3_err(E3::PredicateVerificationFailed))?;
                let dest_ledger = resolve_facility_destination_ledger(&self.state, facility_id)
                    .ok_or_else(|| w3_err(E3::PredicateVerificationFailed))?;
                let direct_ok = explicit_kind != Some("transit")
                    && self
                        .state
                        .direct_material_transfer_receipts
                        .get(&id)
                        .is_some_and(|r| {
                            r.requester_agent_id == claimer
                                && claimer_owns_source_ledger(&self.state, &r.from_ledger, claimer)
                                && r.to_ledger == dest_ledger
                                && &r.kind == material_kind
                                && u64::try_from(r.amount.max(0)).unwrap_or(0) >= *arrived_units
                        });
                let w3_transits: BTreeMap<u64, PersistedWave3TransitDeliveryV1> =
                    self.load_w3(M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY)?;
                let w3_persisted_ok = w3_transits.get(&id).is_some_and(|e| {
                    e.requester_agent_id == claimer
                        && claimer_owns_source_ledger(&self.state, &e.from_ledger, claimer)
                        && e.to_ledger == dest_ledger
                        && &e.kind == material_kind
                        && u64::try_from(e.received_amount.max(0)).unwrap_or(0) >= *arrived_units
                });
                let persisted: BTreeMap<u64, SettledLogisticsRowV1> =
                    self.load_w3(CORRIDOR_SETTLED_LOGISTICS_KEY)?;
                let persisted_ok = w3_persisted_ok
                    || persisted.get(&id).is_some_and(|e| {
                        claimer_owns_source_ledger(&self.state, &e.from_ledger, claimer)
                            && e.to_ledger == dest_ledger
                            && &e.kind == material_kind
                            && u64::try_from(e.arrived_amount.max(0)).unwrap_or(0) >= *arrived_units
                    });
                let journal_ok = self
                    .journal
                    .events
                    .iter()
                    .find(|e| e.id == id)
                    .is_some_and(|ev| {
                        matches!(
                            &ev.body,
                            WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
                                requester_agent_id,
                                from_ledger,
                                to_ledger,
                                kind,
                                received_amount,
                                ..
                            }) if requester_agent_id == claimer
                                && claimer_owns_source_ledger(&self.state, from_ledger, claimer)
                                && to_ledger == &dest_ledger
                                && kind == material_kind
                                && u64::try_from((*received_amount).max(0)).unwrap_or(0) >= *arrived_units
                        )
                    });
                let transit_ok = explicit_kind != Some("direct") && (persisted_ok || journal_ok);
                match (direct_ok, transit_ok) {
                    (true, false) => Ok(format!("direct_transfer_receipt:{id}")),
                    (false, true) => Ok(format!("transit_event:{id}")),
                    _ => Err(w3_err(E3::PredicateVerificationFailed)),
                }
            }
        }
    }

    pub fn enable_phase4_wave3_peacetime_coordination_and_season(
        &mut self,
    ) -> Result<(), WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            led.mode = Phase4Wave3RuleModeV1::ActiveV1;
            tx.save_w3(KEY_P3, "p4-w3-enable".into(), &led)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn open_outcome_bounty_journaled(
        &mut self,
        request_id: &str,
        bounty_id: &str,
        poster_principal_id: &str,
        requested_escrow_oc: u128,
        attempted_restricted_or_held_oc: u128,
        predicate: OutcomeBountyPredicateV1,
        expires_at_tick: u64,
    ) -> Result<CoordinationEscrowReceiptV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            let funding = tx.funding_for(
                poster_principal_id,
                requested_escrow_oc,
                attempted_restricted_or_held_oc,
            )?;
            let (is_retry, opened_at_tick) = match led.escrow_receipts.get(request_id) {
                Some((_, saved)) => (true, saved.settled_at_tick),
                None => (false, tx.state.time),
            };
            let rec = led
                .open_outcome_bounty_v1(OpenOutcomeBountyInputV1 {
                    request_id: request_id.into(),
                    bounty_id: bounty_id.into(),
                    poster_principal_id: poster_principal_id.into(),
                    funding,
                    predicate,
                    opened_at_tick,
                    expires_at_tick,
                })
                .map_err(w3_err)?;
            if !is_retry {
                tx.transfer_liquid_oc_journaled(
                    poster_principal_id,
                    PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                    rec.liquid_oc_escrow_delta.locked_in_oc,
                    format!("p4w3:bounty_open:{bounty_id}"),
                )?;
                tx.save_w3(KEY_P3, format!("p4-w3-bounty-open-{request_id}"), &led)?;
            }
            Ok(rec)
        })
    }

    pub(crate) fn preview_phase4_wave3_due_transits(
        &self,
        now: u64,
    ) -> Vec<(crate::WorldEventId, WorldEventBody)> {
        if !is_phase4_wave3_peacetime_mode_active(&self.state) {
            return Vec::new();
        }
        let mut cursor = (self.next_event_id, self.next_event_id_era);
        self.prepare_due_material_transits_at(now)
            .bodies
            .into_iter()
            .map(|body| {
                let (id, next_id, next_era) = Self::preview_next_event_id(cursor.0, cursor.1);
                cursor = (next_id, next_era);
                (id, body)
            })
            .collect()
    }

    pub(crate) fn persist_phase4_wave3_transit_events(
        &mut self,
        items: &[(crate::WorldEventId, WorldEventBody)],
    ) -> Result<Option<crate::WorldEvent>, WorldError> {
        if items.is_empty() || !is_phase4_wave3_peacetime_mode_active(&self.state) {
            return Ok(None);
        }
        let matched: Vec<_> = items
            .iter()
            .filter_map(|(id, body)| match body {
                WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted {
                    requester_agent_id,
                    from_ledger,
                    to_ledger,
                    kind,
                    received_amount,
                    ..
                }) => Some((
                    *id,
                    PersistedWave3TransitDeliveryV1 {
                        requester_agent_id: requester_agent_id.clone(),
                        from_ledger: from_ledger.clone(),
                        to_ledger: to_ledger.clone(),
                        kind: kind.clone(),
                        received_amount: *received_amount,
                    },
                )),
                _ => None,
            })
            .collect();
        if matched.is_empty() {
            return Ok(None);
        }
        let mut store: BTreeMap<u64, PersistedWave3TransitDeliveryV1> =
            self.load_w3(M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY)?;
        let last_id = matched.last().map_or(0, |(id, _)| *id);
        for (id, row) in matched {
            store.insert(id, row);
        }
        while store.len() > MAX_PERSISTED_WAVE3_TRANSIT_DELIVERIES {
            store.pop_first();
        }
        let body = WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
            module_id: M4_PHASE4_WAVE3_SETTLED_TRANSITS_KEY.to_string(),
            trace_id: format!("p4-w3-settled-transit-{last_id}"),
            state: serde_json::to_vec(&store).map_err(w3_err)?,
        });
        let id = self.append_event(body.clone(), None)?;
        Ok(Some(crate::WorldEvent {
            id,
            time: self.state.time,
            caused_by: None,
            body,
        }))
    }

    pub(crate) fn reconstruct_wave3_due_transit_events(
        &self,
        now: u64,
        prev_next_event_id: crate::WorldEventId,
        due_bodies: &[(crate::WorldEventId, WorldEventBody)],
        persisted_ev: Option<crate::WorldEvent>,
        retained: &[crate::WorldEvent],
    ) -> Vec<crate::WorldEvent> {
        if due_bodies.is_empty() && persisted_ev.is_none() {
            return retained.to_vec();
        }
        let mut by_id = BTreeMap::new();
        for (id, body) in due_bodies {
            if *id >= prev_next_event_id && *id < self.next_event_id {
                by_id.insert(
                    *id,
                    crate::WorldEvent {
                        id: *id,
                        time: now,
                        caused_by: None,
                        body: body.clone(),
                    },
                );
            }
        }
        if let Some(ev) = persisted_ev.filter(|e| e.id >= prev_next_event_id) {
            by_id.insert(ev.id, ev);
        }
        for ev in retained {
            if ev.id >= prev_next_event_id {
                by_id.insert(ev.id, ev.clone());
            }
        }
        by_id.into_values().collect()
    }

    pub fn settle_outcome_bounty_journaled(
        &mut self,
        mut input: SettleOutcomeBountyInputV1,
    ) -> Result<CoordinationEscrowReceiptV1, WorldError> {
        self.with_w3_tx(|tx| {
            if is_sys_acct(&input.claimer_principal_id) {
                return Err(w3_err("system_escrow_cannot_be_principal"));
            }
            input.settled_at_tick = tx.state.time;
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            if led.escrow_receipts.contains_key(&input.request_id) {
                if let Some(saved_rid) = led
                    .outcome_bounties
                    .get(&input.bounty_id)
                    .and_then(|b| b.verified_world_receipt_id.as_deref())
                    && retry_receipt_id_matches_committed(
                        &input.verified_world_receipt_id,
                        saved_rid,
                        &input.proof,
                    )
                {
                    input.verified_world_receipt_id = saved_rid.to_string();
                }
                return led.settle_outcome_bounty_v1(input).map_err(w3_err);
            }
            input.verified_world_receipt_id = tx.verify_and_canonicalize_bounty_proof(
                &input.claimer_principal_id,
                &input.verified_world_receipt_id,
                &input.proof,
            )?;
            let (claimer, bid, rid) = (
                input.claimer_principal_id.clone(),
                input.bounty_id.clone(),
                input.request_id.clone(),
            );
            let rec = led.settle_outcome_bounty_v1(input).map_err(w3_err)?;
            tx.transfer_liquid_oc_journaled(
                PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                &claimer,
                rec.liquid_oc_escrow_delta.payout_out_oc,
                format!("p4w3:bounty_settle:{bid}"),
            )?;
            tx.save_w3(KEY_P3, format!("p4-w3-bounty-settle-{rid}"), &led)?;
            Ok(rec)
        })
    }

    pub fn refund_expired_outcome_bounty_journaled(
        &mut self,
        request_id: &str,
        bounty_id: &str,
    ) -> Result<CoordinationEscrowReceiptV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            if led.escrow_receipts.contains_key(request_id) {
                return led
                    .refund_expired_outcome_bounty_v1(request_id, bounty_id, tx.state.time)
                    .map_err(w3_err);
            }
            let poster = led
                .outcome_bounties
                .get(bounty_id)
                .map(|b| b.poster_principal_id.clone())
                .ok_or_else(|| w3_err(E3::EscrowNotFound))?;
            let rec = led
                .refund_expired_outcome_bounty_v1(request_id, bounty_id, tx.state.time)
                .map_err(w3_err)?;
            tx.transfer_liquid_oc_journaled(
                PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                &poster,
                rec.liquid_oc_escrow_delta.refunded_out_oc,
                format!("p4w3:bounty_refund:{bounty_id}"),
            )?;
            tx.save_w3(KEY_P3, format!("p4-w3-bounty-refund-{request_id}"), &led)?;
            Ok(rec)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn contribute_storm_mutual_aid_journaled(
        &mut self,
        request_id: &str,
        pool_id: &str,
        sector_region_id: &str,
        opens_at_tick: u64,
        closes_at_tick: u64,
        contributor_principal_id: &str,
        requested_escrow_oc: u128,
        attempted_restricted_or_held_oc: u128,
    ) -> Result<CoordinationEscrowReceiptV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            let funding = tx.funding_for(
                contributor_principal_id,
                requested_escrow_oc,
                attempted_restricted_or_held_oc,
            )?;
            let is_retry = led.escrow_receipts.contains_key(request_id);
            let rec = led
                .open_or_contribute_storm_mutual_aid_v1(ContributeStormMutualAidInputV1 {
                    request_id: request_id.into(),
                    pool_id: pool_id.into(),
                    sector_region_id: sector_region_id.into(),
                    opens_at_tick,
                    closes_at_tick,
                    contributor_principal_id: contributor_principal_id.into(),
                    funding,
                    current_tick: tx.state.time,
                })
                .map_err(w3_err)?;
            if !is_retry {
                tx.transfer_liquid_oc_journaled(
                    contributor_principal_id,
                    PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                    rec.liquid_oc_escrow_delta.locked_in_oc,
                    format!("p4w3:storm_in:{pool_id}"),
                )?;
                tx.save_w3(KEY_P3, format!("p4-w3-storm-in-{request_id}"), &led)?;
            }
            Ok(rec)
        })
    }

    pub fn register_verified_storm_claim_journaled(
        &mut self,
        mut input: RegisterStormClaimInputV1,
    ) -> Result<(), WorldError> {
        self.with_w3_tx(|tx| {
            if is_sys_acct(&input.claimant_principal_id) {
                return Err(w3_err("system_escrow_cannot_be_principal"));
            }
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            if led.storm_claim_requests.contains_key(&input.request_id) {
                return led.register_verified_storm_claim_v1(input).map_err(w3_err);
            }
            let pool = led
                .storm_mutual_aid_pools
                .get(&input.pool_id)
                .ok_or_else(|| w3_err(E3::EscrowNotFound))?;
            if pool.settled {
                return Err(w3_err(E3::EscrowNotOpen));
            }
            let (pool_open, pool_close) = (pool.opens_at_tick, pool.closes_at_tick);
            let mut sc32_used =
                ConsumedStormClaimReceiptsLedgerV1::decode_from_world_state(&tx.state)
                    .map_err(w3_err)?;
            if !tx.state.has_spatial_beacon_registry() {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            let reg = tx.state.spatial_beacon_registry()?;
            let trimmed_lin = input.storm_receipt_lineage_id.trim();
            if trimmed_lin.is_empty() || trimmed_lin != input.storm_receipt_lineage_id {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            let receipt = reg
                .fulfill_receipts_by_request
                .values()
                .find(|r| r.receipt_id == trimmed_lin)
                .ok_or_else(|| w3_err(E3::PredicateVerificationFailed))?;
            if receipt.taker_agent_id != input.claimant_principal_id
                && receipt.maker_owner_id != input.claimant_principal_id
            {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            if receipt.fulfilled_at_tick < pool_open || receipt.fulfilled_at_tick >= pool_close {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            let in_storm = reg
                .spatial_crises_v2
                .values()
                .any(|c| evaluate_beacon_storm_emergency_relief_v1(receipt.fulfilled_at_tick, c));
            if !in_storm {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            if receipt.settlement_currency != EscrowSettlementCurrency::MainTokenOc {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            let max_loss_oc = u128::try_from(receipt.total_payment_settled)
                .ok()
                .filter(|&v| v > 0)
                .ok_or_else(|| w3_err(E3::PredicateVerificationFailed))?;
            if input.verified_loss_oc == 0 || input.verified_loss_oc > max_loss_oc {
                return Err(w3_err(E3::PredicateVerificationFailed));
            }
            if sc32_used
                .consumed_by_receipt_id
                .contains_key(&receipt.receipt_id)
            {
                return Err(w3_err(E3::DuplicateStormReceiptLineage));
            }
            if sc32_used.consumed_by_receipt_id.len().saturating_add(1)
                > MAX_CONSUMED_STORM_CLAIM_RECEIPTS
            {
                return Err(w3_err("MAX_CONSUMED_STORM_CLAIM_RECEIPTS"));
            }
            input.storm_receipt_lineage_id = receipt.receipt_id.clone();
            let (rid, lin) = (
                input.request_id.clone(),
                input.storm_receipt_lineage_id.clone(),
            );
            led.register_verified_storm_claim_v1(input)
                .map_err(w3_err)?;
            sc32_used
                .consumed_by_receipt_id
                .insert(lin, format!("p4w3:{rid}"));
            let cbor = sc32_used.encode_canonical_cbor().map_err(w3_err)?;
            tx.save_raw_w3(
                SC32_CONSUMED_STORM_CLAIM_RECEIPTS_KEY,
                format!("p4-w3-storm-lineage-{rid}"),
                cbor,
            )?;
            tx.save_w3(KEY_P3, format!("p4-w3-storm-claim-{rid}"), &led)
        })
    }

    pub fn settle_storm_mutual_aid_pool_journaled(
        &mut self,
        request_id: &str,
        pool_id: &str,
    ) -> Result<StormMutualAidSettlementResultV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            if led.storm_settlement_results.contains_key(request_id) {
                return led
                    .settle_storm_mutual_aid_pool_v1(request_id, pool_id, tx.state.time)
                    .map_err(w3_err);
            }
            let res = led
                .settle_storm_mutual_aid_pool_v1(request_id, pool_id, tx.state.time)
                .map_err(w3_err)?;
            for (claimant, &amt) in &res.claim_payouts_by_principal {
                tx.transfer_liquid_oc_journaled(
                    PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                    claimant,
                    amt,
                    format!("p4w3:storm_payout:{pool_id}"),
                )?;
            }
            for (contrib, &amt) in &res.surplus_refunds_by_contributor {
                tx.transfer_liquid_oc_journaled(
                    PEACETIME_COORDINATION_ESCROW_ACCOUNT_ID,
                    contrib,
                    amt,
                    format!("p4w3:storm_refund:{pool_id}"),
                )?;
            }
            tx.save_w3(KEY_P3, format!("p4-w3-storm-settle-{request_id}"), &led)?;
            Ok(res)
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_commemorative_sponsorship_journaled(
        &mut self,
        request_id: &str,
        sponsorship_id: &str,
        sponsor_principal_id: &str,
        target: SponsorshipTargetKindV1,
        requested_escrow_oc: u128,
        attempted_restricted_or_held_oc: u128,
        display_attribution_tag: &str,
    ) -> Result<CoordinationEscrowReceiptV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            let funding = tx.funding_for(
                sponsor_principal_id,
                requested_escrow_oc,
                attempted_restricted_or_held_oc,
            )?;
            let is_retry = led.escrow_receipts.contains_key(request_id);
            let rec = led
                .record_commemorative_sponsorship_v1(RecordCommemorativeSponsorshipInputV1 {
                    request_id: request_id.into(),
                    sponsorship_id: sponsorship_id.into(),
                    sponsor_principal_id: sponsor_principal_id.into(),
                    target,
                    funding,
                    display_attribution_tag: display_attribution_tag.into(),
                    sponsored_at_tick: tx.state.time,
                })
                .map_err(w3_err)?;
            if !is_retry {
                tx.transfer_liquid_oc_journaled(
                    sponsor_principal_id,
                    COMMEMORATIVE_PUBLIC_SINK_ACCOUNT_ID,
                    rec.liquid_oc_escrow_delta.locked_in_oc,
                    format!("p4w3:sponsor:{sponsorship_id}"),
                )?;
                tx.save_w3(KEY_P3, format!("p4-w3-sponsor-{request_id}"), &led)?;
            }
            Ok(rec)
        })
    }

    pub fn open_peacetime_chapter_window_journaled(
        &mut self,
        season_id: &str,
        theme_code: &str,
        opens_at_tick: u64,
        end_tick: u64,
    ) -> Result<(), WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            led.open_peacetime_chapter_window_v1(season_id, theme_code, opens_at_tick, end_tick)
                .map_err(w3_err)?;
            tx.save_w3(KEY_P3, format!("p4-w3-chap-open-{season_id}"), &led)
        })
    }

    pub fn record_peacetime_chapter_milestone_journaled(
        &mut self,
        season_id: &str,
        entry: PeacetimeMilestoneEntryV1,
    ) -> Result<bool, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            let inserted = led
                .record_peacetime_chapter_milestone_v1(season_id, entry)
                .map_err(w3_err)?;
            if inserted {
                tx.save_w3(KEY_P3, format!("p4-w3-chap-ms-{season_id}"), &led)?;
            }
            Ok(inserted)
        })
    }

    pub fn finalize_peacetime_chapter_to_monument_journaled(
        &mut self,
        season_id: &str,
    ) -> Result<ChapterMonumentArchiveV1, WorldError> {
        self.with_w3_tx(|tx| {
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            let already = led.chapter_monument_archives.contains_key(season_id);
            let arch = led
                .finalize_peacetime_chapter_to_monument_v1(season_id, tx.state.time)
                .map_err(w3_err)?;
            if !already {
                tx.save_w3(KEY_P3, format!("p4-w3-chap-fin-{season_id}"), &led)?;
            }
            Ok(arch)
        })
    }

    pub fn activate_sc32_peacetime_pilot_journaled(
        &mut self,
        p3_4_closed: bool,
        requested_pilot: PeacetimeInstitutionExemplarIdV1,
    ) -> Result<(), WorldError> {
        self.with_w3_tx(|tx| {
            let storm_ready = p3_4_closed
                || tx
                    .state
                    .module_instances
                    .values()
                    .any(|i| i.active && i.module_id == SC32_STORM_POOL_MODULE_ID);
            let mut led: P3Led = tx.load_w3(KEY_P3)?;
            led.activate_sc32_peacetime_pilot_v1(storm_ready, requested_pilot)
                .map_err(w3_err)?;
            tx.save_w3(KEY_P3, "p4-w3-sc32-pilot".into(), &led)
        })
    }
}

#[cfg(all(not(target_arch = "wasm32"), test))]
mod tests;
