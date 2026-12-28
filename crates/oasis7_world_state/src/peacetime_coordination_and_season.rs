//! Replay-deterministic Phase-4 Wave P4-3 (`#11110`) peacetime coordination & soft-season ledger:
//! - Three `liquid OC` (`u128 / decimals = 9`) non-P2W coordination escrows (`OutcomeBountyEscrowV1`,
//!   `StormMutualAidEscrowV1`, `CommemorativeSponsorshipV1`) with three-ledger `CoordinationEscrowReceiptV1`;
//! - Three-tier positive organization collaborative milestones and dissolution `FormerOrgMonumentRefV1`;
//! - `War=Defer` soft-season `PeacetimeChapterWindowV1` (`<= 128 KiB`) & `ChapterMonumentArchiveV1`.

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::phase4_peacetime_escrow_and_season::{
    ChapterMonumentArchiveV1, ChapterPublicPlaqueEntryV1, CommemorativeSponsorshipV1,
    CoordinationEscrowKindV1, CoordinationEscrowReceiptV1, EscrowFundingCheckInputV1,
    EscrowSlotLifecycleV1, ExecutionAndChainFeeDeltaV1, FormerOrgMonumentRefV1,
    LiquidOcEscrowDeltaV1, OrgCollaborativeMilestoneTierV1, OrgContinuityPhaseV1,
    OutcomeBountyEscrowV1, OutcomeBountyPredicateV1, PEACETIME_CHAPTER_MAX_MILESTONE_SLOTS,
    PEACETIME_CHAPTER_MAX_STATE_BYTES, PeacetimeChapterWindowV1, PeacetimeInstitutionExemplarIdV1,
    PeacetimeMilestoneEntryV1, Phase4Wave3ContractErrorV1, Phase4Wave3RuleModeV1,
    SponsorshipTargetKindV1, StormMutualAidEscrowV1, distribute_storm_pool_claims_pro_rata_v1,
    validate_liquid_oc_escrow_funding_v1, validate_sc32_peacetime_pilot_activation_v1,
};
use serde::{Deserialize, Serialize};

use crate::state::WorldState;

pub const M4_PHASE4_PEACETIME_COORDINATION_STATE_KEY: &str = "m4.phase4_peacetime_coordination.v1";
const MAX_ATTRIBUTION_TAG_CHARS: usize = 64;

pub fn world_phase4_wave3_peacetime_mode(state: &WorldState) -> Phase4Wave3RuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_PEACETIME_COORDINATION_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<PeacetimeCoordinationAndSeasonLedgerV1>(raw).ok())
        .map(|l| l.mode)
        .unwrap_or_default()
}

fn semantic_fp<T: Serialize>(val: &T) -> Result<String, Phase4Wave3ContractErrorV1> {
    serde_json::to_string(val).map_err(|_| Phase4Wave3ContractErrorV1::SerializationFailed)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenOutcomeBountyInputV1 {
    pub request_id: String,
    pub bounty_id: String,
    pub poster_principal_id: String,
    pub funding: EscrowFundingCheckInputV1,
    pub predicate: OutcomeBountyPredicateV1,
    pub opened_at_tick: u64,
    pub expires_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "proof_kind", rename_all = "snake_case")]
pub enum OutcomeBountyProofFactsV1 {
    PioneerWindowCompliantTransfer {
        window_id: String,
        actual_recipient_id: String,
    },
    FourFragmentFacilityDelivery {
        facility_id: String,
        material_kind: String,
        arrived_units: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettleOutcomeBountyInputV1 {
    pub request_id: String,
    pub bounty_id: String,
    pub claimer_principal_id: String,
    pub verified_world_receipt_id: String,
    pub proof: OutcomeBountyProofFactsV1,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributeStormMutualAidInputV1 {
    pub request_id: String,
    pub pool_id: String,
    pub sector_region_id: String,
    pub opens_at_tick: u64,
    pub closes_at_tick: u64,
    pub contributor_principal_id: String,
    pub funding: EscrowFundingCheckInputV1,
    pub current_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisterStormClaimInputV1 {
    pub request_id: String,
    pub pool_id: String,
    pub claimant_principal_id: String,
    pub storm_receipt_lineage_id: String,
    pub verified_loss_oc: u128,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StormMutualAidSettlementResultV1 {
    pub pool_id: String,
    pub pool_total_oc: u128,
    pub claim_payouts_by_principal: BTreeMap<String, u128>,
    pub surplus_refunds_by_contributor: BTreeMap<String, u128>,
    pub receipt: CoordinationEscrowReceiptV1,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RecordCommemorativeSponsorshipInputV1 {
    pub request_id: String,
    pub sponsorship_id: String,
    pub sponsor_principal_id: String,
    pub target: SponsorshipTargetKindV1,
    pub funding: EscrowFundingCheckInputV1,
    pub display_attribution_tag: String,
    pub sponsored_at_tick: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrgMilestoneEvidenceKindV1 {
    ExternalContractFulfillment,
    CoAuthoredBlueprintOrCorridorDelivery,
    StormRescueOrPublicDepotBuild,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgCollaborativeEvidenceSampleV1 {
    pub world_receipt_id: String,
    pub org_id: String,
    pub counterparty_or_public_anchor_id: String,
    pub kind: OrgMilestoneEvidenceKindV1,
    pub is_verified_external_world_receipt: bool,
    pub settled_at_tick: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct OrgCollaborativeProfileV1 {
    pub org_id: String,
    pub continuity_phase: OrgContinuityPhaseV1,
    pub current_tier: OrgCollaborativeMilestoneTierV1,
    pub evidence_by_receipt_id: BTreeMap<String, OrgCollaborativeEvidenceSampleV1>,
}

impl OrgCollaborativeProfileV1 {
    pub const fn production_bonus_bps(&self) -> u32 {
        0
    }
    pub const fn tax_discount_bps(&self) -> u32 {
        0
    }
    pub const fn governance_voting_bonus_bps(&self) -> u32 {
        0
    }
    pub const fn slot_cap_bonus(&self) -> u8 {
        0
    }
    pub fn quote_prefill_template_code(&self) -> Option<&'static str> {
        match self.current_tier {
            OrgCollaborativeMilestoneTierV1::None => None,
            OrgCollaborativeMilestoneTierV1::T1CovenantWorkshop => {
                Some("prefill.covenant_workshop.v1")
            }
            OrgCollaborativeMilestoneTierV1::T2CorridorSyndicate => {
                Some("prefill.corridor_syndicate.v1")
            }
            OrgCollaborativeMilestoneTierV1::T3SectorWatch => Some("prefill.sector_watch.v1"),
        }
    }
}

fn derive_org_milestone_tier(
    evidence: &BTreeMap<String, OrgCollaborativeEvidenceSampleV1>,
) -> OrgCollaborativeMilestoneTierV1 {
    let total = evidence.len();
    let corridor_or_rd = evidence
        .values()
        .filter(|e| {
            matches!(
                e.kind,
                OrgMilestoneEvidenceKindV1::CoAuthoredBlueprintOrCorridorDelivery
            )
        })
        .count();
    let storm_or_public = evidence
        .values()
        .filter(|e| {
            matches!(
                e.kind,
                OrgMilestoneEvidenceKindV1::StormRescueOrPublicDepotBuild
            )
        })
        .count();
    if total >= 6 && corridor_or_rd >= 2 && storm_or_public >= 2 {
        OrgCollaborativeMilestoneTierV1::T3SectorWatch
    } else if total >= 4 && corridor_or_rd >= 2 {
        OrgCollaborativeMilestoneTierV1::T2CorridorSyndicate
    } else if total >= 2 {
        OrgCollaborativeMilestoneTierV1::T1CovenantWorkshop
    } else {
        OrgCollaborativeMilestoneTierV1::None
    }
}

fn build_zero_side_effect_escrow_receipt(
    receipt_id: String,
    escrow_kind: CoordinationEscrowKindV1,
    subject_id: String,
    delta: LiquidOcEscrowDeltaV1,
    settled_at_tick: u64,
) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
    let receipt = CoordinationEscrowReceiptV1 {
        receipt_id,
        escrow_kind,
        subject_id,
        liquid_oc_escrow_delta: delta,
        world_resource_stock_delta: BTreeMap::new(),
        execution_and_chain_fee_delta: ExecutionAndChainFeeDeltaV1::default(),
        settled_at_tick,
    };
    receipt.validate_non_p2w_split_invariants()?;
    Ok(receipt)
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeacetimeCoordinationAndSeasonLedgerV1 {
    pub mode: Phase4Wave3RuleModeV1,
    pub outcome_bounties: BTreeMap<String, OutcomeBountyEscrowV1>,
    pub consumed_bounty_world_receipt_ids: BTreeSet<String>,
    pub storm_mutual_aid_pools: BTreeMap<String, StormMutualAidEscrowV1>,
    pub consumed_global_storm_lineages: BTreeSet<String>,
    pub commemorative_sponsorships: BTreeMap<String, CommemorativeSponsorshipV1>,
    pub escrow_receipts: BTreeMap<String, (String, CoordinationEscrowReceiptV1)>,
    pub storm_claim_requests: BTreeMap<String, String>,
    pub storm_settlement_results: BTreeMap<String, (String, StormMutualAidSettlementResultV1)>,
    pub org_collaborative_profiles: BTreeMap<String, OrgCollaborativeProfileV1>,
    pub former_org_monuments: BTreeMap<String, FormerOrgMonumentRefV1>,
    pub peacetime_chapters: BTreeMap<String, PeacetimeChapterWindowV1>,
    pub chapter_monument_archives: BTreeMap<String, ChapterMonumentArchiveV1>,
    pub active_sc32_pilot: Option<PeacetimeInstitutionExemplarIdV1>,
}

impl PeacetimeCoordinationAndSeasonLedgerV1 {
    pub fn new_active() -> Self {
        Self {
            mode: Phase4Wave3RuleModeV1::ActiveV1,
            ..Self::default()
        }
    }

    fn ensure_active(&self) -> Result<(), Phase4Wave3ContractErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4Wave3ContractErrorV1::LegacyRuleModeDisabled);
        }
        Ok(())
    }

    pub fn open_outcome_bounty_v1(
        &mut self,
        input: OpenOutcomeBountyInputV1,
    ) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&(
            "open_outcome_bounty",
            &input.request_id,
            &input.bounty_id,
            &input.poster_principal_id,
            input.funding.requested_escrow_oc,
            input.funding.attempted_restricted_or_held_oc,
            &input.predicate,
            input.opened_at_tick,
            input.expires_at_tick,
        ))?;
        if self.storm_claim_requests.contains_key(&input.request_id)
            || self
                .storm_settlement_results
                .contains_key(&input.request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if let Some((saved_fp, saved_rec)) = self.escrow_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty()
            || input.bounty_id.trim().is_empty()
            || input.poster_principal_id.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if input.expires_at_tick <= input.opened_at_tick {
            return Err(Phase4Wave3ContractErrorV1::InvalidTimeWindow);
        }
        match &input.predicate {
            OutcomeBountyPredicateV1::PioneerWindowCompliantTransfer {
                window_id,
                expected_recipient_id,
            } => {
                if window_id.trim().is_empty() || expected_recipient_id.trim().is_empty() {
                    return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
                }
            }
            OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
                facility_id,
                material_kind,
                min_arrived_units,
            } => {
                if facility_id.trim().is_empty()
                    || material_kind.trim().is_empty()
                    || *min_arrived_units == 0
                {
                    return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
                }
            }
        }
        if self.outcome_bounties.contains_key(&input.bounty_id) {
            return Err(Phase4Wave3ContractErrorV1::EscrowAlreadyExists);
        }
        let locked = validate_liquid_oc_escrow_funding_v1(&input.funding)?;
        let receipt = build_zero_side_effect_escrow_receipt(
            input.request_id.clone(),
            CoordinationEscrowKindV1::OutcomeBounty,
            input.bounty_id.clone(),
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: locked,
                payout_out_oc: 0,
                refunded_out_oc: 0,
            },
            input.opened_at_tick,
        )?;
        self.outcome_bounties.insert(
            input.bounty_id.clone(),
            OutcomeBountyEscrowV1 {
                bounty_id: input.bounty_id,
                poster_principal_id: input.poster_principal_id,
                locked_liquid_oc: locked,
                predicate: input.predicate,
                opened_at_tick: input.opened_at_tick,
                expires_at_tick: input.expires_at_tick,
                lifecycle: EscrowSlotLifecycleV1::ActiveLocked,
                fulfilled_by_principal_id: None,
                verified_world_receipt_id: None,
            },
        );
        self.escrow_receipts
            .insert(input.request_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn settle_outcome_bounty_v1(
        &mut self,
        input: SettleOutcomeBountyInputV1,
    ) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&(
            "settle_outcome_bounty",
            &input.request_id,
            &input.bounty_id,
            &input.claimer_principal_id,
            &input.verified_world_receipt_id,
            &input.proof,
        ))?;
        if self.storm_claim_requests.contains_key(&input.request_id)
            || self
                .storm_settlement_results
                .contains_key(&input.request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if let Some((saved_fp, saved_rec)) = self.escrow_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty()
            || input.claimer_principal_id.trim().is_empty()
            || input.verified_world_receipt_id.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if self
            .consumed_bounty_world_receipt_ids
            .contains(&input.verified_world_receipt_id)
        {
            return Err(Phase4Wave3ContractErrorV1::PredicateVerificationFailed);
        }
        let bounty = self
            .outcome_bounties
            .get_mut(&input.bounty_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        if bounty.lifecycle != EscrowSlotLifecycleV1::ActiveLocked
            || input.settled_at_tick < bounty.opened_at_tick
            || input.settled_at_tick >= bounty.expires_at_tick
        {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
        }
        let matches = match (&bounty.predicate, &input.proof) {
            (
                OutcomeBountyPredicateV1::PioneerWindowCompliantTransfer {
                    window_id,
                    expected_recipient_id,
                },
                OutcomeBountyProofFactsV1::PioneerWindowCompliantTransfer {
                    window_id: pw,
                    actual_recipient_id,
                },
            ) => window_id == pw && expected_recipient_id == actual_recipient_id,
            (
                OutcomeBountyPredicateV1::FourFragmentFacilityDelivery {
                    facility_id,
                    material_kind,
                    min_arrived_units,
                },
                OutcomeBountyProofFactsV1::FourFragmentFacilityDelivery {
                    facility_id: pf,
                    material_kind: pm,
                    arrived_units,
                },
            ) => facility_id == pf && material_kind == pm && arrived_units >= min_arrived_units,
            _ => false,
        };
        if !matches {
            return Err(Phase4Wave3ContractErrorV1::PredicateVerificationFailed);
        }
        let payout = bounty.locked_liquid_oc;
        let receipt = build_zero_side_effect_escrow_receipt(
            input.request_id.clone(),
            CoordinationEscrowKindV1::OutcomeBounty,
            input.bounty_id,
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: 0,
                payout_out_oc: payout,
                refunded_out_oc: 0,
            },
            input.settled_at_tick,
        )?;
        bounty.lifecycle = EscrowSlotLifecycleV1::SettledPayout;
        bounty.fulfilled_by_principal_id = Some(input.claimer_principal_id);
        bounty.verified_world_receipt_id = Some(input.verified_world_receipt_id.clone());
        self.consumed_bounty_world_receipt_ids
            .insert(input.verified_world_receipt_id);
        self.escrow_receipts
            .insert(input.request_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn refund_expired_outcome_bounty_v1(
        &mut self,
        request_id: &str,
        bounty_id: &str,
        current_tick: u64,
    ) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&("refund_outcome_bounty", request_id, bounty_id))?;
        if self.storm_claim_requests.contains_key(request_id)
            || self.storm_settlement_results.contains_key(request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if let Some((saved_fp, saved_rec)) = self.escrow_receipts.get(request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if request_id.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        let bounty = self
            .outcome_bounties
            .get_mut(bounty_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        if bounty.lifecycle != EscrowSlotLifecycleV1::ActiveLocked {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
        }
        if current_tick < bounty.expires_at_tick {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotExpired);
        }
        let refunded = bounty.locked_liquid_oc;
        let receipt = build_zero_side_effect_escrow_receipt(
            request_id.to_string(),
            CoordinationEscrowKindV1::OutcomeBounty,
            bounty_id.to_string(),
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: 0,
                payout_out_oc: 0,
                refunded_out_oc: refunded,
            },
            current_tick,
        )?;
        bounty.lifecycle = EscrowSlotLifecycleV1::RefundedExpired;
        self.escrow_receipts
            .insert(request_id.to_string(), (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn open_or_contribute_storm_mutual_aid_v1(
        &mut self,
        input: ContributeStormMutualAidInputV1,
    ) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&(
            "contribute_storm_pool",
            &input.request_id,
            &input.pool_id,
            &input.sector_region_id,
            input.opens_at_tick,
            input.closes_at_tick,
            &input.contributor_principal_id,
            input.funding.requested_escrow_oc,
            input.funding.attempted_restricted_or_held_oc,
        ))?;
        if self.storm_claim_requests.contains_key(&input.request_id)
            || self
                .storm_settlement_results
                .contains_key(&input.request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if let Some((saved_fp, saved_rec)) = self.escrow_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty()
            || input.pool_id.trim().is_empty()
            || input.sector_region_id.trim().is_empty()
            || input.contributor_principal_id.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if input.closes_at_tick <= input.opens_at_tick {
            return Err(Phase4Wave3ContractErrorV1::InvalidTimeWindow);
        }
        if input.current_tick < input.opens_at_tick || input.current_tick >= input.closes_at_tick {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
        }
        if let Some(existing) = self.storm_mutual_aid_pools.get(&input.pool_id) {
            if existing.sector_region_id != input.sector_region_id
                || existing.opens_at_tick != input.opens_at_tick
                || existing.closes_at_tick != input.closes_at_tick
            {
                return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
            }
            if existing.settled {
                return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
            }
        }
        let locked = validate_liquid_oc_escrow_funding_v1(&input.funding)?;
        let mut total_pool: u128 = locked;
        if let Some(existing) = self.storm_mutual_aid_pools.get(&input.pool_id) {
            for &v in existing.contributions_by_principal.values() {
                total_pool = total_pool
                    .checked_add(v)
                    .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
            }
        }
        let _ = total_pool;
        let receipt = build_zero_side_effect_escrow_receipt(
            input.request_id.clone(),
            CoordinationEscrowKindV1::StormMutualAid,
            input.pool_id.clone(),
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: locked,
                payout_out_oc: 0,
                refunded_out_oc: 0,
            },
            input.current_tick,
        )?;
        let pool = self
            .storm_mutual_aid_pools
            .entry(input.pool_id.clone())
            .or_insert_with(|| StormMutualAidEscrowV1 {
                pool_id: input.pool_id,
                sector_region_id: input.sector_region_id,
                opens_at_tick: input.opens_at_tick,
                closes_at_tick: input.closes_at_tick,
                contributions_by_principal: BTreeMap::new(),
                verified_claims_by_principal: BTreeMap::new(),
                consumed_storm_receipt_lineages: BTreeSet::new(),
                settled: false,
            });
        let entry = pool
            .contributions_by_principal
            .entry(input.contributor_principal_id)
            .or_default();
        *entry = entry
            .checked_add(locked)
            .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        self.escrow_receipts
            .insert(input.request_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn register_verified_storm_claim_v1(
        &mut self,
        input: RegisterStormClaimInputV1,
    ) -> Result<(), Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&(
            "register_storm_claim",
            &input.request_id,
            &input.pool_id,
            &input.claimant_principal_id,
            &input.storm_receipt_lineage_id,
            input.verified_loss_oc,
        ))?;
        if let Some(saved_fp) = self.storm_claim_requests.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if self.escrow_receipts.contains_key(&input.request_id)
            || self
                .storm_settlement_results
                .contains_key(&input.request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if input.request_id.trim().is_empty()
            || input.claimant_principal_id.trim().is_empty()
            || input.storm_receipt_lineage_id.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if input.verified_loss_oc == 0 {
            return Err(Phase4Wave3ContractErrorV1::InvalidEscrowAmount);
        }
        if self
            .consumed_global_storm_lineages
            .contains(&input.storm_receipt_lineage_id)
        {
            return Err(Phase4Wave3ContractErrorV1::DuplicateStormReceiptLineage);
        }
        let pool = self
            .storm_mutual_aid_pools
            .get_mut(&input.pool_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        if pool.settled {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
        }
        let mut next_total = input.verified_loss_oc;
        for &v in pool.verified_claims_by_principal.values() {
            next_total = next_total
                .checked_add(v)
                .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        }
        let _ = next_total;
        let cur = pool
            .verified_claims_by_principal
            .entry(input.claimant_principal_id)
            .or_default();
        *cur = cur
            .checked_add(input.verified_loss_oc)
            .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        pool.consumed_storm_receipt_lineages
            .insert(input.storm_receipt_lineage_id.clone());
        self.consumed_global_storm_lineages
            .insert(input.storm_receipt_lineage_id);
        self.storm_claim_requests.insert(input.request_id, fp);
        Ok(())
    }

    pub fn settle_storm_mutual_aid_pool_v1(
        &mut self,
        request_id: &str,
        pool_id: &str,
        current_tick: u64,
    ) -> Result<StormMutualAidSettlementResultV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&("settle_storm_pool", request_id, pool_id))?;
        if let Some((saved_fp, saved_res)) = self.storm_settlement_results.get(request_id) {
            if saved_fp == &fp {
                return Ok(saved_res.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if self.escrow_receipts.contains_key(request_id)
            || self.storm_claim_requests.contains_key(request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if request_id.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        let pool = self
            .storm_mutual_aid_pools
            .get_mut(pool_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        if pool.settled {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotOpen);
        }
        if current_tick < pool.closes_at_tick {
            return Err(Phase4Wave3ContractErrorV1::EscrowNotExpired);
        }
        let mut pool_total_oc: u128 = 0;
        for &amt in pool.contributions_by_principal.values() {
            pool_total_oc = pool_total_oc
                .checked_add(amt)
                .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        }
        let (claim_payouts, surplus_oc) = distribute_storm_pool_claims_pro_rata_v1(
            pool_total_oc,
            &pool.verified_claims_by_principal,
        )?;
        let (surplus_refunds, rem_after_refund) = if surplus_oc > 0 {
            distribute_storm_pool_claims_pro_rata_v1(surplus_oc, &pool.contributions_by_principal)?
        } else {
            (BTreeMap::new(), 0)
        };
        if rem_after_refund != 0 {
            return Err(Phase4Wave3ContractErrorV1::ArithmeticOverflow);
        }
        let payout_total: u128 = claim_payouts.values().copied().sum();
        let refund_total: u128 = surplus_refunds.values().copied().sum();
        let receipt = build_zero_side_effect_escrow_receipt(
            request_id.to_string(),
            CoordinationEscrowKindV1::StormMutualAid,
            pool_id.to_string(),
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: 0,
                payout_out_oc: payout_total,
                refunded_out_oc: refund_total,
            },
            current_tick,
        )?;
        pool.settled = true;
        let res = StormMutualAidSettlementResultV1 {
            pool_id: pool_id.to_string(),
            pool_total_oc,
            claim_payouts_by_principal: claim_payouts,
            surplus_refunds_by_contributor: surplus_refunds,
            receipt: receipt.clone(),
        };
        self.escrow_receipts
            .insert(request_id.to_string(), (fp.clone(), receipt));
        self.storm_settlement_results
            .insert(request_id.to_string(), (fp, res.clone()));
        Ok(res)
    }

    pub fn record_commemorative_sponsorship_v1(
        &mut self,
        input: RecordCommemorativeSponsorshipInputV1,
    ) -> Result<CoordinationEscrowReceiptV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        let fp = semantic_fp(&(
            "record_sponsorship",
            &input.request_id,
            &input.sponsorship_id,
            &input.sponsor_principal_id,
            &input.target,
            input.funding.requested_escrow_oc,
            input.funding.attempted_restricted_or_held_oc,
            &input.display_attribution_tag,
        ))?;
        if self.storm_claim_requests.contains_key(&input.request_id)
            || self
                .storm_settlement_results
                .contains_key(&input.request_id)
        {
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if let Some((saved_fp, saved_rec)) = self.escrow_receipts.get(&input.request_id) {
            if saved_fp == &fp {
                return Ok(saved_rec.clone());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        let tag = input.display_attribution_tag.trim();
        let target_ok = match &input.target {
            SponsorshipTargetKindV1::PublicMicroDepotMaintenance { depot_id } => {
                !depot_id.trim().is_empty()
            }
            SponsorshipTargetKindV1::ChronicleMonumentPlaque { season_or_epoch_id } => {
                !season_or_epoch_id.trim().is_empty()
            }
        };
        if input.request_id.trim().is_empty()
            || input.sponsorship_id.trim().is_empty()
            || input.sponsor_principal_id.trim().is_empty()
            || tag.is_empty()
            || tag.chars().count() > MAX_ATTRIBUTION_TAG_CHARS
            || !target_ok
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if self
            .commemorative_sponsorships
            .contains_key(&input.sponsorship_id)
        {
            return Err(Phase4Wave3ContractErrorV1::EscrowAlreadyExists);
        }
        let amount = validate_liquid_oc_escrow_funding_v1(&input.funding)?;
        let receipt = build_zero_side_effect_escrow_receipt(
            input.request_id.clone(),
            CoordinationEscrowKindV1::CommemorativeSponsorship,
            input.sponsorship_id.clone(),
            LiquidOcEscrowDeltaV1 {
                locked_in_oc: amount,
                payout_out_oc: amount,
                refunded_out_oc: 0,
            },
            input.sponsored_at_tick,
        )?;
        self.commemorative_sponsorships.insert(
            input.sponsorship_id.clone(),
            CommemorativeSponsorshipV1 {
                sponsorship_id: input.sponsorship_id,
                sponsor_principal_id: input.sponsor_principal_id,
                target: input.target,
                contributed_liquid_oc: amount,
                display_attribution_tag: tag.to_string(),
                sponsored_at_tick: input.sponsored_at_tick,
            },
        );
        self.escrow_receipts
            .insert(input.request_id, (fp, receipt.clone()));
        Ok(receipt)
    }

    pub fn record_org_collaborative_evidence_v1(
        &mut self,
        sample: OrgCollaborativeEvidenceSampleV1,
    ) -> Result<OrgCollaborativeMilestoneTierV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        if sample.world_receipt_id.trim().is_empty()
            || sample.org_id.trim().is_empty()
            || sample.counterparty_or_public_anchor_id.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if !sample.is_verified_external_world_receipt
            || sample.counterparty_or_public_anchor_id == sample.org_id
        {
            return Err(Phase4Wave3ContractErrorV1::InternalOrDeclarativeEvidenceRejected);
        }
        let prof = self
            .org_collaborative_profiles
            .entry(sample.org_id.clone())
            .or_insert_with(|| OrgCollaborativeProfileV1 {
                org_id: sample.org_id.clone(),
                ..Default::default()
            });
        if prof.continuity_phase != OrgContinuityPhaseV1::ActiveOperating {
            return Err(Phase4Wave3ContractErrorV1::OrgMilestonePausedOrDissolving);
        }
        if let Some(existing) = prof.evidence_by_receipt_id.get(&sample.world_receipt_id) {
            if existing.org_id == sample.org_id
                && existing.counterparty_or_public_anchor_id
                    == sample.counterparty_or_public_anchor_id
                && existing.kind == sample.kind
            {
                return Ok(prof.current_tier);
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        prof.evidence_by_receipt_id
            .insert(sample.world_receipt_id.clone(), sample);
        prof.current_tier = derive_org_milestone_tier(&prof.evidence_by_receipt_id);
        Ok(prof.current_tier)
    }

    pub fn set_org_continuity_phase_v1(
        &mut self,
        org_id: &str,
        next_phase: OrgContinuityPhaseV1,
        tick: u64,
    ) -> Result<Option<FormerOrgMonumentRefV1>, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        if org_id.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        let prof = self
            .org_collaborative_profiles
            .entry(org_id.to_string())
            .or_insert_with(|| OrgCollaborativeProfileV1 {
                org_id: org_id.to_string(),
                ..Default::default()
            });
        if prof.continuity_phase == OrgContinuityPhaseV1::Dissolving
            && next_phase != OrgContinuityPhaseV1::Dissolving
        {
            return Err(Phase4Wave3ContractErrorV1::OrgMilestonePausedOrDissolving);
        }
        prof.continuity_phase = next_phase;
        if next_phase == OrgContinuityPhaseV1::Dissolving {
            let monument = self
                .former_org_monuments
                .entry(org_id.to_string())
                .or_insert_with(|| FormerOrgMonumentRefV1 {
                    former_org_id: org_id.to_string(),
                    frozen_tier: prof.current_tier,
                    monument_receipt_refs: prof.evidence_by_receipt_id.keys().cloned().collect(),
                    frozen_at_tick: tick,
                })
                .clone();
            return Ok(Some(monument));
        }
        Ok(None)
    }

    pub fn open_peacetime_chapter_window_v1(
        &mut self,
        season_id: &str,
        chapter_theme_code: &str,
        opens_at_tick: u64,
        end_tick: u64,
    ) -> Result<(), Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        if season_id.trim().is_empty() || chapter_theme_code.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if end_tick <= opens_at_tick {
            return Err(Phase4Wave3ContractErrorV1::InvalidTimeWindow);
        }
        if let Some(existing) = self.peacetime_chapters.get(season_id) {
            if existing.chapter_theme_code == chapter_theme_code
                && existing.opens_at_tick == opens_at_tick
                && existing.end_tick == end_tick
            {
                return Ok(());
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        let candidate = PeacetimeChapterWindowV1 {
            season_id: season_id.to_string(),
            chapter_theme_code: chapter_theme_code.to_string(),
            opens_at_tick,
            end_tick,
            deduplicated_milestones: BTreeMap::new(),
            finalized: false,
        };
        let encoded_len = serde_json::to_vec(&candidate)
            .map_err(|_| Phase4Wave3ContractErrorV1::SerializationFailed)?
            .len();
        if encoded_len > PEACETIME_CHAPTER_MAX_STATE_BYTES {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterBudgetExceeded {
                actual_bytes: encoded_len,
                max_bytes: PEACETIME_CHAPTER_MAX_STATE_BYTES,
            });
        }
        self.peacetime_chapters
            .insert(season_id.to_string(), candidate);
        Ok(())
    }

    pub fn record_peacetime_chapter_milestone_v1(
        &mut self,
        season_id: &str,
        entry: PeacetimeMilestoneEntryV1,
    ) -> Result<bool, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        if entry.origin_receipt_id.trim().is_empty()
            || entry.contributor_display_id.trim().is_empty()
            || entry.fact_tag.trim().is_empty()
        {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        let chapter = self
            .peacetime_chapters
            .get_mut(season_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        let dedup_key = format!("{:?}:{}", entry.domain, entry.origin_receipt_id);
        if let Some(existing) = chapter.deduplicated_milestones.get(&dedup_key) {
            if existing.domain == entry.domain
                && existing.origin_receipt_id == entry.origin_receipt_id
                && existing.contributor_display_id == entry.contributor_display_id
                && existing.fact_tag == entry.fact_tag
            {
                return Ok(false);
            }
            return Err(Phase4Wave3ContractErrorV1::SemanticConflict);
        }
        if chapter.finalized {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterAlreadyFinalized);
        }
        if entry.recorded_at_tick < chapter.opens_at_tick
            || entry.recorded_at_tick >= chapter.end_tick
        {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterWindowNotOpen);
        }
        if chapter.deduplicated_milestones.len() >= PEACETIME_CHAPTER_MAX_MILESTONE_SLOTS {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterSlotsExhausted);
        }
        let mut candidate = chapter.clone();
        candidate
            .deduplicated_milestones
            .insert(dedup_key.clone(), entry.clone());
        let encoded_len = serde_json::to_vec(&candidate)
            .map_err(|_| Phase4Wave3ContractErrorV1::SerializationFailed)?
            .len();
        if encoded_len > PEACETIME_CHAPTER_MAX_STATE_BYTES {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterBudgetExceeded {
                actual_bytes: encoded_len,
                max_bytes: PEACETIME_CHAPTER_MAX_STATE_BYTES,
            });
        }
        chapter.deduplicated_milestones.insert(dedup_key, entry);
        Ok(true)
    }

    pub fn finalize_peacetime_chapter_to_monument_v1(
        &mut self,
        season_id: &str,
        current_tick: u64,
    ) -> Result<ChapterMonumentArchiveV1, Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        if let Some(archived) = self.chapter_monument_archives.get(season_id) {
            return Ok(archived.clone());
        }
        let chapter = self
            .peacetime_chapters
            .get_mut(season_id)
            .ok_or(Phase4Wave3ContractErrorV1::EscrowNotFound)?;
        if current_tick < chapter.end_tick {
            return Err(Phase4Wave3ContractErrorV1::PeacetimeChapterEndNotReached);
        }
        chapter.finalized = true;
        let completed_milestone_roots: Vec<String> =
            chapter.deduplicated_milestones.keys().cloned().collect();
        let public_plaque_entries: Vec<ChapterPublicPlaqueEntryV1> = chapter
            .deduplicated_milestones
            .values()
            .map(|m| ChapterPublicPlaqueEntryV1 {
                contributor_display_id: m.contributor_display_id.clone(),
                domain: m.domain,
                fact_tag: m.fact_tag.clone(),
            })
            .collect();
        let archive = ChapterMonumentArchiveV1 {
            season_id: chapter.season_id.clone(),
            chapter_theme_code: chapter.chapter_theme_code.clone(),
            completed_milestone_roots,
            public_plaque_entries,
            finalized_at_tick: current_tick,
        };
        self.chapter_monument_archives
            .insert(season_id.to_string(), archive.clone());
        Ok(archive)
    }

    pub fn activate_sc32_peacetime_pilot_v1(
        &mut self,
        p3_4_closed: bool,
        requested_pilot: PeacetimeInstitutionExemplarIdV1,
    ) -> Result<(), Phase4Wave3ContractErrorV1> {
        self.ensure_active()?;
        validate_sc32_peacetime_pilot_activation_v1(
            p3_4_closed,
            self.active_sc32_pilot,
            requested_pilot,
        )?;
        self.active_sc32_pilot = Some(requested_pilot);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
