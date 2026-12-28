//! Rule-gated Phase-4 Wave P4-3 (`#11110`) contracts:
//! - Three non-P2W `liquid OC` (`u128 / decimals = 9`) coordination escrows (`OutcomeBountyEscrowV1`,
//!   `StormMutualAidEscrowV1`, `CommemorativeSponsorshipV1`) with strict `restricted` / `held`
//!   exclusion and three-ledger split `CoordinationEscrowReceiptV1`;
//! - Three-tier non-numeric positive organization collaborative milestones and dissolution
//!   `FormerOrgMonumentRefV1` historical freeze (excluded from auctionable `estate`);
//! - `War=Defer` soft-season `PeacetimeChapterWindowV1` (`<= 128 KiB`, `<= 64` slots, single-source
//!   `(source_domain, origin_receipt_id)` deduplication) & zero-wipe `ChapterMonumentArchiveV1`;
//! - `SC-32` serial peacetime institution catalog exclusivity & dust-free dividend conservation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

pub const PEACETIME_CHAPTER_MAX_STATE_BYTES: usize = 131_072;
pub const PEACETIME_CHAPTER_MAX_MILESTONE_SLOTS: usize = 64;
pub const DIVIDEND_TOTAL_BPS: u32 = 10_000;
pub const MAX_WAVE3_RENDER_SURFACE_BYTES: usize = 716;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase4Wave3RuleModeV1 {
    #[default]
    LegacyDisabled,
    ActiveV1,
}

impl Phase4Wave3RuleModeV1 {
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Exact 256-bit `(a * b) / denom` returning `(quotient, remainder)` without `u128` overflow.
pub fn mul_div_floor_rem_u128(
    a: u128,
    b: u128,
    denom: u128,
) -> Result<(u128, u128), Phase4Wave3ContractErrorV1> {
    if denom == 0 {
        return Err(Phase4Wave3ContractErrorV1::ArithmeticOverflow);
    }
    if a == 0 || b == 0 {
        return Ok((0, 0));
    }
    if let Some(prod) = a.checked_mul(b) {
        return Ok((prod / denom, prod % denom));
    }
    // Full 256-bit product `(hi << 128) | lo`, divided bit-by-bit when `hi < denom`.
    let a_lo = a & ((1u128 << 64) - 1);
    let a_hi = a >> 64;
    let b_lo = b & ((1u128 << 64) - 1);
    let b_hi = b >> 64;

    let p0 = a_lo * b_lo;
    let p1 = a_lo * b_hi;
    let p2 = a_hi * b_lo;
    let p3 = a_hi * b_hi;

    let mid1 = (p0 >> 64) + (p1 & ((1u128 << 64) - 1)) + (p2 & ((1u128 << 64) - 1));
    let lo = (p0 & ((1u128 << 64) - 1)) | (mid1 << 64);
    let hi = p3 + (p1 >> 64) + (p2 >> 64) + (mid1 >> 64);
    if hi >= denom {
        return Err(Phase4Wave3ContractErrorV1::ArithmeticOverflow);
    }
    let mut rem = hi;
    let mut quot = 0u128;
    for shift in (0..128).rev() {
        let bit = (lo >> shift) & 1;
        let carry = rem >> 127;
        rem = (rem << 1) | bit;
        if carry != 0 || rem >= denom {
            rem = rem.wrapping_sub(denom);
            quot |= 1u128 << shift;
        }
    }
    Ok((quot, rem))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowFundingCheckInputV1 {
    #[serde(with = "crate::decimal_u128_wire")]
    pub available_liquid_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub restricted_starter_claim_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub held_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub requested_escrow_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub attempted_restricted_or_held_oc: u128,
}

/// Enforces `GRI-C04/C08` non-P2W boundary: `restricted_starter_claim_balance` and `held` OC are
/// unconditionally rejected (`RestrictedBalanceNotEligibleForEscrow`), and only verified free
/// `available_liquid_oc` may fund any coordination escrow.
pub fn validate_liquid_oc_escrow_funding_v1(
    input: &EscrowFundingCheckInputV1,
) -> Result<u128, Phase4Wave3ContractErrorV1> {
    if input.attempted_restricted_or_held_oc > 0 {
        return Err(Phase4Wave3ContractErrorV1::RestrictedBalanceNotEligibleForEscrow);
    }
    if input.requested_escrow_oc == 0 {
        return Err(Phase4Wave3ContractErrorV1::InvalidEscrowAmount);
    }
    if input.requested_escrow_oc > input.available_liquid_oc {
        if input
            .available_liquid_oc
            .saturating_add(input.restricted_starter_claim_oc)
            .saturating_add(input.held_oc)
            >= input.requested_escrow_oc
        {
            return Err(Phase4Wave3ContractErrorV1::RestrictedBalanceNotEligibleForEscrow);
        }
        return Err(Phase4Wave3ContractErrorV1::InsufficientLiquidOc);
    }
    Ok(input.requested_escrow_oc)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoordinationEscrowKindV1 {
    OutcomeBounty,
    StormMutualAid,
    CommemorativeSponsorship,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EscrowSlotLifecycleV1 {
    ActiveLocked,
    SettledPayout,
    RefundedExpired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "predicate_kind", rename_all = "snake_case")]
pub enum OutcomeBountyPredicateV1 {
    PioneerWindowCompliantTransfer {
        window_id: String,
        expected_recipient_id: String,
    },
    FourFragmentFacilityDelivery {
        facility_id: String,
        material_kind: String,
        min_arrived_units: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeBountyEscrowV1 {
    pub bounty_id: String,
    pub poster_principal_id: String,
    #[serde(with = "crate::decimal_u128_wire")]
    pub locked_liquid_oc: u128,
    pub predicate: OutcomeBountyPredicateV1,
    pub opened_at_tick: u64,
    pub expires_at_tick: u64,
    pub lifecycle: EscrowSlotLifecycleV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fulfilled_by_principal_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified_world_receipt_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StormMutualAidEscrowV1 {
    pub pool_id: String,
    pub sector_region_id: String,
    pub opens_at_tick: u64,
    pub closes_at_tick: u64,
    #[serde(with = "decimal_u128_map_wire")]
    pub contributions_by_principal: BTreeMap<String, u128>,
    #[serde(with = "decimal_u128_map_wire")]
    pub verified_claims_by_principal: BTreeMap<String, u128>,
    pub consumed_storm_receipt_lineages: BTreeSet<String>,
    pub settled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "target_kind", rename_all = "snake_case")]
pub enum SponsorshipTargetKindV1 {
    PublicMicroDepotMaintenance { depot_id: String },
    ChronicleMonumentPlaque { season_or_epoch_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommemorativeSponsorshipV1 {
    pub sponsorship_id: String,
    pub sponsor_principal_id: String,
    pub target: SponsorshipTargetKindV1,
    #[serde(with = "crate::decimal_u128_wire")]
    pub contributed_liquid_oc: u128,
    pub display_attribution_tag: String,
    pub sponsored_at_tick: u64,
}

impl CommemorativeSponsorshipV1 {
    pub const fn tariff_discount_bps(&self) -> u32 {
        0
    }
    pub const fn queue_priority_boost(&self) -> u32 {
        0
    }
    pub const fn governance_voting_weight_bonus_bps(&self) -> u32 {
        0
    }
    pub const fn merit_reputation_credit(&self) -> u32 {
        0
    }
    pub const fn slot_cap_bonus(&self) -> u8 {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiquidOcEscrowDeltaV1 {
    #[serde(with = "crate::decimal_u128_wire")]
    pub locked_in_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub payout_out_oc: u128,
    #[serde(with = "crate::decimal_u128_wire")]
    pub refunded_out_oc: u128,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionAndChainFeeDeltaV1 {
    pub capability_budget_units: u64,
    pub electricity_fee: i64,
    pub data_fee: i64,
    #[serde(with = "crate::decimal_u128_wire")]
    pub chain_fee_oc: u128,
}

/// Three-ledger split receipt (`(a) liquid_oc_escrow_delta`, `(b) world_resource_stock_delta`,
/// `(c) execution_and_chain_fee_delta`) proving zero material minting and zero P2W side effects.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoordinationEscrowReceiptV1 {
    pub receipt_id: String,
    pub escrow_kind: CoordinationEscrowKindV1,
    pub subject_id: String,
    pub liquid_oc_escrow_delta: LiquidOcEscrowDeltaV1,
    pub world_resource_stock_delta: BTreeMap<String, i64>,
    pub execution_and_chain_fee_delta: ExecutionAndChainFeeDeltaV1,
    pub settled_at_tick: u64,
}

impl CoordinationEscrowReceiptV1 {
    pub const fn acquisition_work_units_credit(&self) -> u64 {
        0
    }
    pub const fn merit_track_credit(&self) -> u32 {
        0
    }
    pub const fn governance_voting_weight_bonus_bps(&self) -> u32 {
        0
    }

    pub fn validate_non_p2w_split_invariants(&self) -> Result<(), Phase4Wave3ContractErrorV1> {
        if self.receipt_id.trim().is_empty() || self.subject_id.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if self.world_resource_stock_delta.values().any(|&v| v != 0) {
            return Err(Phase4Wave3ContractErrorV1::ForbiddenResourceMintInOcEscrow);
        }
        Ok(())
    }
}

/// Pro-rata `floor` + deterministic `(remainder_desc, principal_id_asc)` storm mutual-aid payout
/// distribution with zero deficit minting (`sum(payouts) <= pool_total_oc`).
pub fn distribute_storm_pool_claims_pro_rata_v1(
    pool_total_oc: u128,
    verified_claims: &BTreeMap<String, u128>,
) -> Result<(BTreeMap<String, u128>, u128), Phase4Wave3ContractErrorV1> {
    let mut active_claims: Vec<(&String, u128)> = Vec::new();
    let mut total_claimed: u128 = 0;
    for (pid, &amt) in verified_claims {
        if pid.trim().is_empty() {
            return Err(Phase4Wave3ContractErrorV1::InvalidIdentifier);
        }
        if amt > 0 {
            total_claimed = total_claimed
                .checked_add(amt)
                .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
            active_claims.push((pid, amt));
        }
    }
    if total_claimed == 0 || pool_total_oc == 0 {
        return Ok((BTreeMap::new(), pool_total_oc));
    }
    if total_claimed <= pool_total_oc {
        let payouts = active_claims
            .into_iter()
            .map(|(k, v)| (k.clone(), v))
            .collect();
        return Ok((payouts, pool_total_oc - total_claimed));
    }

    let mut payouts = BTreeMap::new();
    let mut remainders: Vec<(u128, &String)> = Vec::with_capacity(active_claims.len());
    let mut distributed: u128 = 0;
    for (pid, claim_amt) in active_claims {
        let (q, rem) = mul_div_floor_rem_u128(pool_total_oc, claim_amt, total_claimed)?;
        distributed = distributed
            .checked_add(q)
            .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        payouts.insert(pid.clone(), q);
        remainders.push((rem, pid));
    }
    remainders.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let leftover = usize::try_from(pool_total_oc - distributed)
        .map_err(|_| Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
    for (_, pid) in remainders.into_iter().take(leftover) {
        if let Some(v) = payouts.get_mut(pid) {
            *v = v
                .checked_add(1)
                .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        }
    }
    Ok((payouts, 0))
}

/// Distributes a voluntary corridor/depot fee pool across fixed `bps` shares (`sum == 10,000`)
/// using `floor(pool * bps_i / 10000)` + deterministic `(remainder_desc, subject_id_asc)` dust
/// allocation so `sum(distributed_i) == pool_amount`, rejecting any coercive passage toll flag.
pub fn distribute_voluntary_corridor_dividend_v1(
    pool_amount: u128,
    shares_bps: &BTreeMap<String, u32>,
    coercive_public_passage_toll: bool,
) -> Result<BTreeMap<String, u128>, Phase4Wave3ContractErrorV1> {
    if coercive_public_passage_toll {
        return Err(Phase4Wave3ContractErrorV1::CoercivePublicPassageTollForbidden);
    }
    if shares_bps.is_empty() {
        return Err(Phase4Wave3ContractErrorV1::InvalidDividendShareTable);
    }
    let mut sum_bps: u32 = 0;
    for (pid, &bps) in shares_bps {
        if pid.trim().is_empty() || bps == 0 {
            return Err(Phase4Wave3ContractErrorV1::InvalidDividendShareTable);
        }
        sum_bps = sum_bps
            .checked_add(bps)
            .ok_or(Phase4Wave3ContractErrorV1::InvalidDividendShareTable)?;
    }
    if sum_bps != DIVIDEND_TOTAL_BPS {
        return Err(Phase4Wave3ContractErrorV1::InvalidDividendShareTable);
    }
    let mut out = BTreeMap::new();
    let mut rems: Vec<(u128, &String)> = Vec::with_capacity(shares_bps.len());
    let mut distributed: u128 = 0;
    for (pid, &bps) in shares_bps {
        let (q, rem) =
            mul_div_floor_rem_u128(pool_amount, u128::from(bps), u128::from(DIVIDEND_TOTAL_BPS))?;
        distributed = distributed
            .checked_add(q)
            .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        out.insert(pid.clone(), q);
        rems.push((rem, pid));
    }
    rems.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    let leftover = usize::try_from(pool_amount - distributed)
        .map_err(|_| Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
    for (_, pid) in rems.into_iter().take(leftover) {
        if let Some(v) = out.get_mut(pid) {
            *v = v
                .checked_add(1)
                .ok_or(Phase4Wave3ContractErrorV1::ArithmeticOverflow)?;
        }
    }
    Ok(out)
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum OrgCollaborativeMilestoneTierV1 {
    #[default]
    None,
    T1CovenantWorkshop,
    T2CorridorSyndicate,
    T3SectorWatch,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrgContinuityPhaseV1 {
    #[default]
    ActiveOperating,
    ProtectedDormancy,
    RestrictedContinuity,
    Dissolving,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FormerOrgMonumentRefV1 {
    pub former_org_id: String,
    pub frozen_tier: OrgCollaborativeMilestoneTierV1,
    pub monument_receipt_refs: Vec<String>,
    pub frozen_at_tick: u64,
}

impl FormerOrgMonumentRefV1 {
    pub const fn enters_distributable_estate(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeacetimeMilestoneDomainV1 {
    StormDisasterRecovery,
    CrossFragmentCorridorDelivery,
    GovernedMegaprojectStage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeacetimeMilestoneEntryV1 {
    pub domain: PeacetimeMilestoneDomainV1,
    pub origin_receipt_id: String,
    pub contributor_display_id: String,
    pub fact_tag: String,
    pub recorded_at_tick: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PeacetimeChapterWindowV1 {
    pub season_id: String,
    pub chapter_theme_code: String,
    pub opens_at_tick: u64,
    pub end_tick: u64,
    pub deduplicated_milestones: BTreeMap<String, PeacetimeMilestoneEntryV1>,
    pub finalized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterPublicPlaqueEntryV1 {
    pub contributor_display_id: String,
    pub domain: PeacetimeMilestoneDomainV1,
    pub fact_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChapterMonumentArchiveV1 {
    pub season_id: String,
    pub chapter_theme_code: String,
    pub completed_milestone_roots: Vec<String>,
    pub public_plaque_entries: Vec<ChapterPublicPlaqueEntryV1>,
    pub finalized_at_tick: u64,
}

impl ChapterMonumentArchiveV1 {
    pub const fn minted_oc_reward(&self) -> u128 {
        0
    }
    pub const fn governance_voting_bonus_bps(&self) -> u32 {
        0
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum PeacetimeInstitutionExemplarIdV1 {
    #[serde(rename = "inst.storm_insurance_pool.v1")]
    StormInsurancePoolV1,
    #[serde(rename = "inst.corridor_dividend_charter.v1")]
    CorridorDividendCharterV1,
    #[serde(rename = "inst.sector_megaproject_syndicate.v1")]
    SectorMegaprojectSyndicateV1,
}

pub fn validate_sc32_peacetime_pilot_activation_v1(
    p3_4_closed: bool,
    currently_active_pilot: Option<PeacetimeInstitutionExemplarIdV1>,
    requested_pilot: PeacetimeInstitutionExemplarIdV1,
) -> Result<(), Phase4Wave3ContractErrorV1> {
    if !p3_4_closed {
        return Err(Phase4Wave3ContractErrorV1::PilotNotActivated);
    }
    if let Some(active) = currently_active_pilot
        && active != requested_pilot
    {
        return Err(Phase4Wave3ContractErrorV1::PilotExclusivityViolation);
    }
    Ok(())
}

mod decimal_u128_map_wire {
    use std::collections::BTreeMap;

    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    use crate::decimal_u128_wire::DecimalU128Wire;

    pub fn serialize<S: Serializer>(
        map: &BTreeMap<String, u128>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let wrapped: BTreeMap<&String, DecimalU128Wire> =
            map.iter().map(|(k, &v)| (k, DecimalU128Wire(v))).collect();
        wrapped.serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<String, u128>, D::Error> {
        let wrapped = BTreeMap::<String, DecimalU128Wire>::deserialize(deserializer)?;
        Ok(wrapped.into_iter().map(|(k, v)| (k, v.0)).collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum Phase4Wave3ContractErrorV1 {
    LegacyRuleModeDisabled,
    RestrictedBalanceNotEligibleForEscrow,
    InsufficientLiquidOc,
    InvalidEscrowAmount,
    InvalidIdentifier,
    InvalidTimeWindow,
    EscrowAlreadyExists,
    EscrowNotFound,
    EscrowNotOpen,
    EscrowNotExpired,
    PredicateVerificationFailed,
    DuplicateStormReceiptLineage,
    ForbiddenResourceMintInOcEscrow,
    CoercivePublicPassageTollForbidden,
    InvalidDividendShareTable,
    OrgMilestonePausedOrDissolving,
    InternalOrDeclarativeEvidenceRejected,
    PeacetimeChapterWindowNotOpen,
    PeacetimeChapterEndNotReached,
    PeacetimeChapterAlreadyFinalized,
    PeacetimeChapterSlotsExhausted,
    PeacetimeChapterBudgetExceeded {
        actual_bytes: usize,
        max_bytes: usize,
    },
    PilotNotActivated,
    PilotExclusivityViolation,
    SemanticConflict,
    SerializationFailed,
    ArithmeticOverflow,
}

impl fmt::Display for Phase4Wave3ContractErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for Phase4Wave3ContractErrorV1 {}

#[cfg(test)]
mod tests;
