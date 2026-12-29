//! Replay-deterministic Wave P4-2 per-asset-leg anti-wash `agent_acquisition` qualification
//! (including 3-hop cycle return deduction + `SC-31` / `CorridorTemplateV1` parallel compliance
//! sources) and three orthogonal read-only merit reputation tracks (`ContextualTrackSummaryV1`) (`#11109`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    ANTI_WASH_DEFAULT_WINDOW_TICKS, AssetTransferLegSampleV1, ContextualTrackSummaryV1,
    CorridorReliabilityTrackV1, CorridorTailDispositionKindV1, CrisisStewardTrackV1,
    DEFAULT_MIN_SUBSTANTIVE_EXCHANGE_WORK_UNITS, FrontierSurveyUtilityTrackV1,
    MERIT_TRACK_DEFAULT_WINDOW_TICKS, PairExchangeEvalParamsV1, Phase4Wave2ContractErrorV1,
    Phase4Wave2RuleModeV1, evaluate_per_asset_leg_pair_qualification_v1,
};
use serde::{Deserialize, Serialize};

use crate::state::WorldState;

pub const M4_PHASE4_MERIT_REPUTATION_STATE_KEY: &str = "m4.phase4_merit_reputation.v1";

pub fn world_phase4_wave2_merit_reputation_mode(state: &WorldState) -> Phase4Wave2RuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_MERIT_REPUTATION_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<MeritReputationLedgerV1>(raw).ok())
        .map(|l| l.mode)
        .unwrap_or_default()
}

pub fn authoritative_principal_tenure_generation_with<E>(
    state: &WorldState,
    ledger: &MeritReputationLedgerV1,
    id: &str,
    charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<u64, E> {
    charge(
        (state.agent_claims.len() as u64).min(64) + 1,
        id.len() as u64,
    )?;
    let sg = match state.resolved_agent_owner_view_with(id, charge)? {
        Some(o) => o.generation,
        None => state
            .resolve_live_agent_ownership(id)
            .map(|o| o.owner_generation)
            .or_else(|| {
                state
                    .agent_claim_acquisition_sequences
                    .get(id)
                    .map(|s| s.saturating_add(1))
            })
            .unwrap_or(1),
    }
    .max(1);
    Ok(sg.max(ledger.current_tenure_generation(id)))
}

pub fn authoritative_principal_tenure_generation(
    state: &WorldState,
    ledger: &MeritReputationLedgerV1,
    id: &str,
) -> u64 {
    authoritative_principal_tenure_generation_with(state, ledger, id, &mut |_, _| {
        Ok::<_, std::convert::Infallible>(())
    })
    .unwrap_or(1)
}

pub fn resolve_wave2_acquisition_reputation_at(
    state: &WorldState,
    id: &str,
    t: u64,
) -> Option<i64> {
    let mut led: MeritReputationLedgerV1 = serde_json::from_slice(
        state
            .module_states
            .get(M4_PHASE4_MERIT_REPUTATION_STATE_KEY)?,
    )
    .ok()?;
    if !led.mode.is_active() {
        return None;
    }
    let g = authoritative_principal_tenure_generation(state, &led, id);
    led.principal_tenure_generations.insert(id.into(), g);
    led.evaluate_agent_acquisition_qualification_v1(id, t.saturating_add(1), None, None)
        .ok()
        .map(|r| r.acquisition_reputation_units_v1())
}

pub fn effective_claim_acquisition_reputation_score_at(
    state: &WorldState,
    agent_id: &str,
    eval_tick: u64,
) -> i64 {
    resolve_wave2_acquisition_reputation_at(state, agent_id, eval_tick)
        .unwrap_or_else(|| state.reputation_scores.get(agent_id).copied().unwrap_or(0))
}

pub fn effective_claim_acquisition_reputation_score(state: &WorldState, agent_id: &str) -> i64 {
    effective_claim_acquisition_reputation_score_at(state, agent_id, state.time)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sc31CharterMeritSampleV1 {
    pub receipt_id: String,
    pub principal_id: String,
    pub principal_source_owner_id: String,
    pub tenure_generation: u64,
    pub charter_authority_id: String,
    pub charter_authority_source_owner_id: String,
    pub work_units: u64,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CorridorReliabilitySampleV1 {
    pub receipt_id: String,
    pub provider_principal_id: String,
    pub provider_source_owner_id: String,
    pub provider_tenure_generation: u64,
    pub receiver_principal_id: String,
    pub receiver_source_owner_id: String,
    pub work_units_delivered: u64,
    #[serde(default)]
    pub completed_on_time: bool,
    pub disposition: CorridorTailDispositionKindV1,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontierUtilityKindV1 {
    ConsumedPioneerWindow,
    CoAuthoredBlueprintEdition,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrontierSurveyUtilitySampleV1 {
    pub receipt_id: String,
    pub principal_id: String,
    pub tenure_generation: u64,
    pub kind: FrontierUtilityKindV1,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CrisisStewardKindV1 {
    EmergencyBeaconResupply,
    PublicMicroDepotEscort,
    PostStormFacilityRepair,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CrisisStewardSampleV1 {
    pub receipt_id: String,
    pub principal_id: String,
    pub tenure_generation: u64,
    pub kind: CrisisStewardKindV1,
    pub settled_at_tick: u64,
}

pub const MAX_QUALIFIED_ACQUISITION_SOURCES_V1: usize = 5;
pub const ACQUISITION_UNITS_PER_QUALIFIED_SOURCE_V1: i64 = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentAcquisitionQualificationReportV1 {
    pub subject_principal_id: String,
    pub tenure_generation: u64,
    pub qualified_exchange_counterparties: Vec<String>,
    pub qualified_sc31_charter_sources: Vec<String>,
    pub qualified_corridor_counterparties: Vec<String>,
    pub total_qualified_independent_sources: usize,
}

impl AgentAcquisitionQualificationReportV1 {
    /// Converts qualified independent sources into bounded `agent_acquisition` purpose units
    /// (`5` units per independent source, capped at `5` sources = `25` units for tier-0/1/2 `0/10/25`).
    pub fn acquisition_reputation_units_v1(&self) -> i64 {
        let capped = self
            .total_qualified_independent_sources
            .min(MAX_QUALIFIED_ACQUISITION_SOURCES_V1);
        (capped as i64).saturating_mul(ACQUISITION_UNITS_PER_QUALIFIED_SOURCE_V1)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeritReputationLedgerV1 {
    pub mode: Phase4Wave2RuleModeV1,
    pub principal_tenure_generations: BTreeMap<String, u64>,
    pub transfer_legs: Vec<AssetTransferLegSampleV1>,
    pub sc31_charter_samples: Vec<Sc31CharterMeritSampleV1>,
    pub corridor_samples: Vec<CorridorReliabilitySampleV1>,
    pub frontier_samples: Vec<FrontierSurveyUtilitySampleV1>,
    pub crisis_samples: Vec<CrisisStewardSampleV1>,
}

impl MeritReputationLedgerV1 {
    pub fn new_active() -> Self {
        Self {
            mode: Phase4Wave2RuleModeV1::ActiveV1,
            ..Self::default()
        }
    }

    pub fn current_tenure_generation(&self, principal_id: &str) -> u64 {
        self.principal_tenure_generations
            .get(principal_id)
            .copied()
            .unwrap_or(1)
    }

    pub fn rotate_principal_tenure_generation_v1(
        &mut self,
        principal_id: &str,
        new_tenure_generation: u64,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        let cur = self.current_tenure_generation(principal_id);
        if new_tenure_generation <= cur {
            return Err(Phase4Wave2ContractErrorV1::OwnerGenerationMismatch {
                expected: cur.saturating_add(1),
                actual: new_tenure_generation,
            });
        }
        self.principal_tenure_generations
            .insert(principal_id.to_string(), new_tenure_generation);
        Ok(())
    }

    /// Hard isolation barrier: declarative social actions (`PublishSocialFact`, `DeclareSocialEdge`, etc.)
    /// are unconditionally rejected from mutating merit tracks or `agent_acquisition`.
    pub fn reject_declarative_social_fact_for_merit_v1(
        &mut self,
        _social_action_kind: &str,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        Err(Phase4Wave2ContractErrorV1::DeclarativeSocialFactRejectedForMerit)
    }

    pub fn record_exchange_transfer_leg_v1(
        &mut self,
        leg: AssetTransferLegSampleV1,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(existing) = self
            .transfer_legs
            .iter()
            .find(|x| x.receipt_id == leg.receipt_id)
        {
            if existing == &leg {
                return Ok(());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        self.transfer_legs.push(leg);
        Ok(())
    }

    pub fn record_sc31_charter_fulfillment_v1(
        &mut self,
        sample: Sc31CharterMeritSampleV1,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(existing) = self
            .sc31_charter_samples
            .iter()
            .find(|x| x.receipt_id == sample.receipt_id)
        {
            if existing == &sample {
                return Ok(());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        self.sc31_charter_samples.push(sample);
        Ok(())
    }

    pub fn record_corridor_checkpoint_outcome_v1(
        &mut self,
        sample: CorridorReliabilitySampleV1,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(existing) = self
            .corridor_samples
            .iter()
            .find(|x| x.receipt_id == sample.receipt_id)
        {
            if existing == &sample {
                return Ok(());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        self.corridor_samples.push(sample);
        Ok(())
    }

    pub fn record_frontier_pioneer_utility_v1(
        &mut self,
        sample: FrontierSurveyUtilitySampleV1,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(existing) = self
            .frontier_samples
            .iter()
            .find(|x| x.receipt_id == sample.receipt_id)
        {
            if existing == &sample {
                return Ok(());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        self.frontier_samples.push(sample);
        Ok(())
    }

    pub fn record_crisis_steward_action_v1(
        &mut self,
        sample: CrisisStewardSampleV1,
    ) -> Result<(), Phase4Wave2ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled);
        }
        if let Some(existing) = self
            .crisis_samples
            .iter()
            .find(|x| x.receipt_id == sample.receipt_id)
        {
            if existing == &sample {
                return Ok(());
            }
            return Err(Phase4Wave2ContractErrorV1::SemanticConflict);
        }
        self.crisis_samples.push(sample);
        Ok(())
    }

    pub fn evaluate_agent_acquisition_qualification_v1(
        &self,
        subject_principal_id: &str,
        window_end_tick: u64,
        window_ticks: Option<u64>,
        min_work_units: Option<u64>,
    ) -> Result<AgentAcquisitionQualificationReportV1, Phase4Wave2ContractErrorV1> {
        self.evaluate_agent_acquisition_qualification_metered_v1(
            subject_principal_id,
            window_end_tick,
            window_ticks,
            min_work_units,
            &mut |_, _| Ok::<_, std::convert::Infallible>(()),
        )
        .unwrap()
    }

    pub fn evaluate_agent_acquisition_qualification_metered_v1<E>(
        &self,
        subject_principal_id: &str,
        window_end_tick: u64,
        window_ticks: Option<u64>,
        min_work_units: Option<u64>,
        charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
    ) -> Result<Result<AgentAcquisitionQualificationReportV1, Phase4Wave2ContractErrorV1>, E> {
        charge(1, subject_principal_id.len() as u64)?;
        if !self.mode.is_active() {
            return Ok(Err(Phase4Wave2ContractErrorV1::LegacyRuleModeDisabled));
        }

        let win = window_ticks.unwrap_or(ANTI_WASH_DEFAULT_WINDOW_TICKS);
        let thresh = min_work_units.unwrap_or(DEFAULT_MIN_SUBSTANTIVE_EXCHANGE_WORK_UNITS);
        let win_start = window_end_tick.saturating_sub(win);
        let subj_gen = self.current_tenure_generation(subject_principal_id);

        for n in self
            .transfer_legs
            .iter()
            .map(|l| l.receipt_id.len() + l.asset_kind.len() + 32)
            .chain(
                self.corridor_samples
                    .iter()
                    .map(|c| c.receipt_id.len() + 32),
            )
            .chain(
                self.sc31_charter_samples
                    .iter()
                    .map(|s| s.receipt_id.len() + 32),
            )
        {
            charge(1, n as u64)?;
        }
        let gen_scoped_legs: Vec<AssetTransferLegSampleV1> = self
            .transfer_legs
            .iter()
            .filter(|l| {
                l.settled_at_tick >= win_start
                    && l.settled_at_tick < window_end_tick
                    && l.from_tenure_generation > 0
                    && l.to_tenure_generation > 0
                    && (l.from_principal_id != subject_principal_id
                        || l.from_tenure_generation == subj_gen)
                    && (l.to_principal_id != subject_principal_id
                        || l.to_tenure_generation == subj_gen)
            })
            .cloned()
            .collect();

        let mut owners_by_principal: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for l in &gen_scoped_legs {
            let fo = l.from_source_owner_id.trim();
            if !fo.is_empty() {
                owners_by_principal
                    .entry(l.from_principal_id.clone())
                    .or_default()
                    .insert(fo.to_string());
            }
            let to = l.to_source_owner_id.trim();
            if !to.is_empty() {
                owners_by_principal
                    .entry(l.to_principal_id.clone())
                    .or_default()
                    .insert(to.to_string());
            }
        }

        let mut cor_totals: BTreeMap<&str, u64> = BTreeMap::new();
        let mut cor_disqualified_receivers: BTreeSet<&str> = BTreeSet::new();
        for c in &self.corridor_samples {
            if c.provider_principal_id == subject_principal_id
                && c.provider_tenure_generation == subj_gen
                && c.settled_at_tick >= win_start
                && c.settled_at_tick < window_end_tick
                && c.disposition == CorridorTailDispositionKindV1::FullFulfilledNoShortfall
                && c.receiver_principal_id != subject_principal_id
            {
                let po = c.provider_source_owner_id.trim();
                let ro = c.receiver_source_owner_id.trim();
                if po.is_empty() || ro.is_empty() || po == ro {
                    cor_disqualified_receivers.insert(c.receiver_principal_id.as_str());
                    continue;
                }
                owners_by_principal
                    .entry(c.provider_principal_id.clone())
                    .or_default()
                    .insert(po.to_string());
                owners_by_principal
                    .entry(c.receiver_principal_id.clone())
                    .or_default()
                    .insert(ro.to_string());
                let e = cor_totals
                    .entry(c.receiver_principal_id.as_str())
                    .or_default();
                *e = e.saturating_add(c.work_units_delivered);
            }
        }

        let mut sc31_totals: BTreeMap<&str, u64> = BTreeMap::new();
        let mut sc31_disqualified: BTreeSet<&str> = BTreeSet::new();
        for s in &self.sc31_charter_samples {
            if s.principal_id == subject_principal_id
                && s.tenure_generation == subj_gen
                && s.settled_at_tick >= win_start
                && s.settled_at_tick < window_end_tick
                && s.charter_authority_id != subject_principal_id
            {
                let po = s.principal_source_owner_id.trim();
                let auth = s.charter_authority_id.trim();
                let ao = s.charter_authority_source_owner_id.trim();
                if po.is_empty() || auth.is_empty() || ao.is_empty() || po == ao {
                    sc31_disqualified.insert(s.charter_authority_id.as_str());
                    continue;
                }
                owners_by_principal
                    .entry(s.principal_id.clone())
                    .or_default()
                    .insert(po.to_string());
                owners_by_principal
                    .entry(s.charter_authority_id.clone())
                    .or_default()
                    .insert(ao.to_string());
                let e = sc31_totals
                    .entry(s.charter_authority_id.as_str())
                    .or_default();
                *e = e.saturating_add(s.work_units);
            }
        }

        let mut counterparties = BTreeSet::new();
        for l in &gen_scoped_legs {
            if l.from_principal_id == subject_principal_id {
                counterparties.insert(l.to_principal_id.clone());
            } else if l.to_principal_id == subject_principal_id {
                counterparties.insert(l.from_principal_id.clone());
            }
        }

        let mut claimed_owners: BTreeSet<String> = owners_by_principal
            .get(subject_principal_id)
            .cloned()
            .unwrap_or_default();
        let mut qualified_exchange = Vec::new();
        for cp in counterparties {
            let cyc_ab = detect_three_hop_cycle_work_units_metered(
                subject_principal_id,
                &cp,
                &gen_scoped_legs,
                charge,
            )?;
            let cyc_ba = detect_three_hop_cycle_work_units_metered(
                &cp,
                subject_principal_id,
                &gen_scoped_legs,
                charge,
            )?;
            for l in &gen_scoped_legs {
                charge(1, (cp.len() + l.asset_kind.len()) as u64)?;
            }
            let res = match evaluate_per_asset_leg_pair_qualification_v1(
                subject_principal_id,
                &cp,
                &gen_scoped_legs,
                &PairExchangeEvalParamsV1 {
                    window_end_tick,
                    window_ticks: win,
                    cycle_return_work_units_ab: cyc_ab,
                    cycle_return_work_units_ba: cyc_ba,
                    min_substantive_exchange_work_units: thresh,
                },
            ) {
                Ok(r) => r,
                Err(e) => return Ok(Err(e)),
            };
            if res.qualified {
                let cp_owners = owners_by_principal.get(&cp).cloned().unwrap_or_default();
                if !cp_owners.is_empty() && cp_owners.is_disjoint(&claimed_owners) {
                    claimed_owners.extend(cp_owners);
                    qualified_exchange.push(cp);
                }
            }
        }

        let mut all_independent: BTreeSet<String> = qualified_exchange.iter().cloned().collect();

        let mut qualified_corridor: Vec<String> = Vec::new();
        for (&id, &w) in &cor_totals {
            if w < thresh || cor_disqualified_receivers.contains(id) {
                continue;
            }
            if all_independent.contains(id) {
                qualified_corridor.push(id.to_string());
                continue;
            }
            let recv_owners = owners_by_principal.get(id).cloned().unwrap_or_default();
            if !recv_owners.is_empty() && recv_owners.is_disjoint(&claimed_owners) {
                claimed_owners.extend(recv_owners);
                all_independent.insert(id.to_string());
                qualified_corridor.push(id.to_string());
            }
        }

        let mut qualified_sc31: Vec<String> = Vec::new();
        for (&id, &w) in &sc31_totals {
            if w < thresh || sc31_disqualified.contains(id) {
                continue;
            }
            if all_independent.contains(id) {
                qualified_sc31.push(id.to_string());
                continue;
            }
            let auth_owners = owners_by_principal.get(id).cloned().unwrap_or_default();
            if !auth_owners.is_empty() && auth_owners.is_disjoint(&claimed_owners) {
                claimed_owners.extend(auth_owners);
                all_independent.insert(id.to_string());
                qualified_sc31.push(id.to_string());
            }
        }

        charge(
            (cor_totals.len() + sc31_totals.len() + 1) as u64,
            subject_principal_id.len() as u64,
        )?;
        Ok(Ok(AgentAcquisitionQualificationReportV1 {
            subject_principal_id: subject_principal_id.to_string(),
            tenure_generation: subj_gen,
            qualified_exchange_counterparties: qualified_exchange,
            qualified_sc31_charter_sources: qualified_sc31,
            qualified_corridor_counterparties: qualified_corridor,
            total_qualified_independent_sources: all_independent.len(),
        }))
    }

    pub fn project_contextual_track_summary_v1(
        &self,
        subject_principal_id: &str,
        window_end_tick: u64,
        window_ticks: Option<u64>,
    ) -> ContextualTrackSummaryV1 {
        let win = window_ticks.unwrap_or(MERIT_TRACK_DEFAULT_WINDOW_TICKS);
        let win_start = window_end_tick.saturating_sub(win);
        let tenure_gen = self.current_tenure_generation(subject_principal_id);

        let mut cor = CorridorReliabilityTrackV1::default();
        for s in &self.corridor_samples {
            if s.provider_principal_id == subject_principal_id
                && s.provider_tenure_generation == tenure_gen
                && s.settled_at_tick >= win_start
                && s.settled_at_tick < window_end_tick
            {
                match s.disposition {
                    CorridorTailDispositionKindV1::FullFulfilledNoShortfall => {
                        if s.completed_on_time {
                            cor.on_time_checkpoint_batches += 1;
                        } else {
                            cor.grace_cured_checkpoint_batches += 1;
                        }
                    }
                    CorridorTailDispositionKindV1::NeutralForceMajeureOrReceiverBlockedRefund => {
                        cor.neutral_storm_exempt_closures += 1;
                    }
                    CorridorTailDispositionKindV1::ProviderShortfallLiquidatedCompensation => {
                        cor.shortfall_default_closures += 1;
                    }
                }
                cor.receipt_refs.push(s.receipt_id.clone());
            }
        }

        let mut fr = FrontierSurveyUtilityTrackV1::default();
        for s in &self.frontier_samples {
            if s.principal_id == subject_principal_id
                && s.tenure_generation == tenure_gen
                && s.settled_at_tick >= win_start
                && s.settled_at_tick < window_end_tick
            {
                match s.kind {
                    FrontierUtilityKindV1::ConsumedPioneerWindow => {
                        fr.consumed_pioneer_windows += 1;
                    }
                    FrontierUtilityKindV1::CoAuthoredBlueprintEdition => {
                        fr.co_authored_blueprint_editions += 1;
                    }
                }
                fr.receipt_refs.push(s.receipt_id.clone());
            }
        }

        let mut cr = CrisisStewardTrackV1::default();
        for s in &self.crisis_samples {
            if s.principal_id == subject_principal_id
                && s.tenure_generation == tenure_gen
                && s.settled_at_tick >= win_start
                && s.settled_at_tick < window_end_tick
            {
                match s.kind {
                    CrisisStewardKindV1::EmergencyBeaconResupply => {
                        cr.emergency_beacon_resupplies += 1;
                    }
                    CrisisStewardKindV1::PublicMicroDepotEscort => {
                        cr.public_micro_depot_escorts += 1;
                    }
                    CrisisStewardKindV1::PostStormFacilityRepair => {
                        cr.post_storm_facility_repairs += 1;
                    }
                }
                cr.receipt_refs.push(s.receipt_id.clone());
            }
        }

        ContextualTrackSummaryV1 {
            subject_principal_id: subject_principal_id.to_string(),
            tenure_generation: tenure_gen,
            window_start_tick: win_start,
            window_end_tick,
            corridor_reliability: cor,
            frontier_survey_utility: fr,
            crisis_steward: cr,
        }
    }
}

/// Detects directed 3-hop closed-loop wash `src -> dst -> mid -> src` within the same asset kind
/// so triangular ring transfers cannot evade bilateral per-asset netting.
fn detect_three_hop_cycle_work_units_metered<E>(
    src: &str,
    dst: &str,
    legs: &[AssetTransferLegSampleV1],
    charge: &mut impl FnMut(u64, u64) -> Result<(), E>,
) -> Result<u64, E> {
    let mut seen_receipts = BTreeSet::new();
    let mut gross_work: BTreeMap<(&str, &str, &str), u128> = BTreeMap::new();
    for l in legs {
        charge(1, (l.receipt_id.len() + l.asset_kind.len()) as u64)?;
        if l.from_principal_id == l.to_principal_id || !seen_receipts.insert(l.receipt_id.as_str())
        {
            continue;
        }
        let leg_work = (l.quantity as u128).saturating_mul(l.unit_work_weight as u128);
        let e = gross_work
            .entry((
                l.from_principal_id.as_str(),
                l.to_principal_id.as_str(),
                l.asset_kind.as_str(),
            ))
            .or_insert(0);
        *e = e.saturating_add(leg_work);
    }
    let mut net_work: BTreeMap<(&str, &str, &str), u128> = BTreeMap::new();
    let mut mids = BTreeSet::new();
    for (&(f, t, asset), &w) in &gross_work {
        charge(1, (f.len() + t.len() + asset.len()) as u64)?;
        let rev = gross_work.get(&(t, f, asset)).copied().unwrap_or(0);
        let net = w.saturating_sub(rev);
        if net > 0 {
            net_work.insert((f, t, asset), net);
            if f == dst && t != src && t != dst {
                mids.insert((t, asset));
            }
        }
    }
    let mut total_cycle_work: u128 = 0;
    for (mid, asset) in mids {
        charge(3, (mid.len() + asset.len()) as u64)?;
        let ab_w = net_work.get(&(src, dst, asset)).copied().unwrap_or(0);
        let bc_w = net_work.get(&(dst, mid, asset)).copied().unwrap_or(0);
        let ca_w = net_work.get(&(mid, src, asset)).copied().unwrap_or(0);
        let cyc = ab_w.min(bc_w).min(ca_w);
        if cyc == 0 {
            continue;
        }
        if let Some(v) = net_work.get_mut(&(src, dst, asset)) {
            *v -= cyc;
        }
        if let Some(v) = net_work.get_mut(&(dst, mid, asset)) {
            *v -= cyc;
        }
        if let Some(v) = net_work.get_mut(&(mid, src, asset)) {
            *v -= cyc;
        }
        total_cycle_work = total_cycle_work.saturating_add(cyc);
    }
    Ok(u64::try_from(total_cycle_work).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests;
