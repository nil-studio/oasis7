//! Rule-gated Phase-4 Wave P4-1 lightweight 2-3 principal co-research fast-track
//! (`duo-expedition-rd-preset-v1`), bounded efficiency-discount `BlueprintEditionV1`,
//! 6-adjacent seed-derived frontier anomaly sites (`BeltSurveySiteV1`), single-use
//! single-transfer `PioneerWindowV1`, signed `AuthoritativeReplenishBandV1`, and
//! slot-bound bilingual `SurveyFieldNoteV1` contracts (`#11108`).

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::phase4_spatial_and_substitution::PHASE4_BPS_DENOMINATOR;

/// Canonical preset identifier for the 2-3 principal co-research fast-track.
pub const DUO_EXPEDITION_RD_PRESET_ID_V1: &str = "duo-expedition-rd-preset-v1";

/// Minimum and maximum natural principals admitted by `duo-expedition-rd-preset-v1`.
pub const DUO_RD_MIN_PRINCIPALS: usize = 2;
pub const DUO_RD_MAX_PRINCIPALS: usize = 3;

/// Fixed single epoch and upper bounds for `duo-expedition-rd-preset-v1`.
pub const DUO_RD_FIXED_EPOCH: u32 = 1;
pub const DUO_RD_MAX_WORK_UNITS: u32 = 8;
pub const DUO_RD_MAX_SLOTS: usize = 3;
pub const DUO_RD_MAX_CURRENT_BODY_BYTES: usize = 16 * 1024;
pub const DUO_RD_QUOTE_ACCEPT_WINDOW_TICKS: u64 = 60;
pub const DUO_RD_MAX_WORK_WINDOW_TICKS: u64 = 300;
pub const DUO_RD_NOTICE_WINDOW_TICKS: u64 = 120;

/// Isolated dual-bucket transition counts (`25 + 32 = 57` logical transitions).
pub const RD_FAST_OPERATIONAL_TRANSITIONS: u64 = 25;
pub const RD_FAST_CLOSURE_TRANSITIONS: u64 = 32;
pub const RD_FAST_TOTAL_TRANSITIONS: u64 =
    RD_FAST_OPERATIONAL_TRANSITIONS + RD_FAST_CLOSURE_TRANSITIONS;

/// Two-invoke metering ceiling per logical RD transition (`1_030 Data + 8 Electricity`).
pub const RD_TWO_INVOKE_DATA_PER_TRANSITION: u64 = 1_030;
pub const RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION: u64 = 8;

/// Exact isolated dual-bucket hold amounts (`58_710 Data + 456 Electricity` total).
pub const RD_FAST_OPERATIONAL_DATA_HOLD: u64 =
    RD_FAST_OPERATIONAL_TRANSITIONS * RD_TWO_INVOKE_DATA_PER_TRANSITION;
pub const RD_FAST_OPERATIONAL_ELECTRICITY_HOLD: u64 =
    RD_FAST_OPERATIONAL_TRANSITIONS * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;
pub const RD_FAST_CLOSURE_DATA_HOLD: u64 =
    RD_FAST_CLOSURE_TRANSITIONS * RD_TWO_INVOKE_DATA_PER_TRANSITION;
pub const RD_FAST_CLOSURE_ELECTRICITY_HOLD: u64 =
    RD_FAST_CLOSURE_TRANSITIONS * RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION;
pub const RD_FAST_TOTAL_DATA_HOLD: u64 = RD_FAST_OPERATIONAL_DATA_HOLD + RD_FAST_CLOSURE_DATA_HOLD;
pub const RD_FAST_TOTAL_ELECTRICITY_HOLD: u64 =
    RD_FAST_OPERATIONAL_ELECTRICITY_HOLD + RD_FAST_CLOSURE_ELECTRICITY_HOLD;

/// Minimum additional transitions locked on on-demand dispute escalation (`RegisterCase`).
pub const MIN_DUO_DISPUTE_ESCALATION_TRANSITIONS: u64 = 64;

/// Maximum manufacturing efficiency discount permitted on `BlueprintEditionV1` (`10% = 1_000 bps`).
pub const MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS: u32 = 1_000;

/// Canonical preflight rejection code for any v1 share transfer carrying `consideration_oc > 0`.
pub const UNSUPPORTED_PAID_TRANSFER_CODE_V1: &str = "unsupported_paid_transfer_v1";

/// Rule-version gate controlling Wave P4-1 co-research fast-track and frontier survey mechanics.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase4DuoRdFrontierRuleModeV1 {
    /// Default disabled mode preserving legacy charter and chunk exploration behavior verbatim.
    #[default]
    LegacyDisabled,
    /// Enables `duo-expedition-rd-preset-v1`, `BlueprintEditionV1`, 6-adjacent `BeltSurveySiteV1`,
    /// single-transfer `PioneerWindowV1`, and slot-bound `SurveyFieldNoteV1`.
    ActiveV1,
}

impl Phase4DuoRdFrontierRuleModeV1 {
    /// Returns `true` when Wave P4-1 co-research and frontier survey mechanics are active.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Three fixed positive-integer basis-point templates supported by `duo-expedition-rd-preset-v1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DuoRdWeightTemplateV1 {
    /// Two-principal equal split (`5000 / 5000`).
    DuoEqual5000_5000,
    /// Two-principal lead/support split (`7000 / 3000`).
    DuoLeadSupport7000_3000,
    /// Three-principal expedition split (`3400 / 3300 / 3300`).
    TrioBalanced3400_3300_3300,
}

impl DuoRdWeightTemplateV1 {
    /// Returns the immutable basis-point vector summing to `10_000 bps`.
    pub const fn weights_bps(self) -> &'static [u32] {
        match self {
            Self::DuoEqual5000_5000 => &[5_000, 5_000],
            Self::DuoLeadSupport7000_3000 => &[7_000, 3_000],
            Self::TrioBalanced3400_3300_3300 => &[3_400, 3_300, 3_300],
        }
    }

    /// Returns the required deduplicated natural principal count (`2` or `3`).
    pub const fn principal_count(self) -> usize {
        self.weights_bps().len()
    }

    /// Parses an exact basis-point slice into one of the three admitted templates.
    pub fn from_bps_slice(weights: &[u32]) -> Option<Self> {
        match weights {
            [5_000, 5_000] => Some(Self::DuoEqual5000_5000),
            [7_000, 3_000] => Some(Self::DuoLeadSupport7000_3000),
            [3_400, 3_300, 3_300] => Some(Self::TrioBalanced3400_3300_3300),
            _ => None,
        }
    }
}

/// Resource hold quote for on-demand dispute escalation (`RegisterCase`) in `[N, C)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoDisputeEscalationHoldQuoteV1 {
    pub transitions: u64,
    pub data_hold: u64,
    pub electricity_hold: u64,
}

impl DuoDisputeEscalationHoldQuoteV1 {
    /// Computes checked Data & Electricity hold amounts for `transitions` (`>= 64`).
    pub fn from_transitions(transitions: u64) -> Result<Self, DuoRdContractErrorV1> {
        if transitions < MIN_DUO_DISPUTE_ESCALATION_TRANSITIONS {
            return Err(DuoRdContractErrorV1::DisputeEscalationHoldInsufficient);
        }
        let data_hold = transitions
            .checked_mul(RD_TWO_INVOKE_DATA_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        let electricity_hold = transitions
            .checked_mul(RD_TWO_INVOKE_ELECTRICITY_PER_TRANSITION)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
        Ok(Self {
            transitions,
            data_hold,
            electricity_hold,
        })
    }
}

/// Immutable benefit slot inside a frozen `RdAllocationSourceV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DuoRdBenefitSlotV1 {
    pub slot_index: u8,
    pub initial_principal_id: String,
    pub current_holder_id: String,
    pub share_bps: u32,
}

/// Frozen co-research allocation source produced upon unanimous `[N, C)` co-sign.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RdAllocationSourceV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub preset_id: String,
    pub terms_digest: String,
    pub catalog_digest: String,
    pub notice_tick_n: u64,
    pub handoff_ready_at_tick: u64,
    pub slots: Vec<DuoRdBenefitSlotV1>,
    pub rights_revision: u64,
    pub handoff_ready: bool,
    pub jury_panel_locked: bool,
}

/// Immutable co-authored blueprint edition minted when `RdAllocationSourceV1` binds to an admitted recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintEditionV1 {
    pub charter_id: String,
    pub lineage_id: String,
    pub co_author_principals: Vec<String>,
    pub efficiency_discount_bps: u32,
    pub edition_serial: u64,
}

/// Input parameters for evaluating `BlueprintEditionV1` manufacturing power/process-loss discount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintDiscountEvalInputV1 {
    pub base_electricity_cost: u64,
    pub conservation_electricity_floor: u64,
    pub base_process_loss_qty: u64,
    pub conservation_process_loss_floor: u64,
    pub primary_input_mass_qty: u64,
    pub primary_output_mass_qty: u64,
}

/// Output of applying a read-only `BlueprintEditionV1` manufacturing discount.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct BlueprintDiscountedCostV1 {
    pub effective_electricity_cost: u64,
    pub effective_process_loss_qty: u64,
    pub applied_discount_bps: u32,
}

/// Applies `edition.efficiency_discount_bps` (`0..=1000`) using checked ceiling division and
/// conservation floors without altering primary input-to-output mass conservation.
pub fn apply_blueprint_efficiency_discount_v1(
    edition: &BlueprintEditionV1,
    input: BlueprintDiscountEvalInputV1,
) -> Result<BlueprintDiscountedCostV1, DuoRdContractErrorV1> {
    if edition.efficiency_discount_bps > MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS {
        return Err(DuoRdContractErrorV1::BlueprintDiscountExceedsCap {
            requested_bps: edition.efficiency_discount_bps,
            max_bps: MAX_BLUEPRINT_EFFICIENCY_DISCOUNT_BPS,
        });
    }
    if input.primary_output_mass_qty == 0
        || input.primary_output_mass_qty > input.primary_input_mass_qty
        || input
            .primary_output_mass_qty
            .checked_add(input.conservation_process_loss_floor)
            .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?
            > input.primary_input_mass_qty
    {
        return Err(DuoRdContractErrorV1::PrimaryMassConservationViolation);
    }

    let effective_electricity_cost = checked_ceil_discounted_with_floor(
        input.base_electricity_cost,
        edition.efficiency_discount_bps,
        input.conservation_electricity_floor,
    )?;
    let effective_process_loss_qty = checked_ceil_discounted_with_floor(
        input.base_process_loss_qty,
        edition.efficiency_discount_bps,
        input.conservation_process_loss_floor,
    )?;

    Ok(BlueprintDiscountedCostV1 {
        effective_electricity_cost,
        effective_process_loss_qty,
        applied_discount_bps: edition.efficiency_discount_bps,
    })
}

fn checked_ceil_discounted_with_floor(
    base_value: u64,
    discount_bps: u32,
    conservation_floor: u64,
) -> Result<u64, DuoRdContractErrorV1> {
    let retained_bps = PHASE4_BPS_DENOMINATOR
        .checked_sub(discount_bps)
        .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)? as u128;
    let scaled = (base_value as u128)
        .checked_mul(retained_bps)
        .ok_or(DuoRdContractErrorV1::ArithmeticOverflow)?;
    let ceil_val = scaled.div_ceil(PHASE4_BPS_DENOMINATOR as u128);
    let converted =
        u64::try_from(ceil_val).map_err(|_| DuoRdContractErrorV1::ArithmeticOverflow)?;
    Ok(converted.max(conservation_floor))
}

/// Reserved v2 hook metadata for future mainchain OC escrowed whole-slot swaps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EscrowedRdSlotSwapV2HookSpec {
    pub charter_id: String,
    pub slot_index: u8,
    pub proposed_consideration_oc: u128,
    pub oc_institution_escrow_whitelisted: bool,
}

/// Preflight check rejecting any v1 share transfer carrying positive `consideration_oc`.
pub fn preflight_rd_share_transfer_consideration_v1(
    consideration_oc: u128,
) -> Result<(), DuoRdContractErrorV1> {
    if consideration_oc > 0 {
        return Err(DuoRdContractErrorV1::UnsupportedPaidTransferV1);
    }
    Ok(())
}

/// Deterministic contract errors for `duo-expedition-rd-preset-v1` and `BlueprintEditionV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum DuoRdContractErrorV1 {
    LegacyRuleModeDisabled,
    InvalidPresetIdentifier,
    InvalidPrincipalRoster,
    InvalidEpochOrEnvelopeBounds,
    UnsupportedWeightTemplate,
    AcceptanceIncompleteOrExpired,
    LineageAllocationAlreadyExists,
    InsufficientPayerHoldBalance,
    OperationalHoldExhausted,
    ClosureHoldExhausted,
    InvalidCharterLifecycleState,
    InvalidWorkUnitTransition,
    UnverifiedContributionSource,
    CatalogDigestMismatch,
    NoticeWindowClosedOrNotStarted,
    DisputeEscalationHoldInsufficient,
    BlueprintDiscountExceedsCap { requested_bps: u32, max_bps: u32 },
    PrimaryMassConservationViolation,
    UnsupportedPaidTransferV1,
    InvalidSlotTransferRequest,
    SemanticConflict,
    ArithmeticOverflow,
}

impl DuoRdContractErrorV1 {
    /// Returns stable wire error code string.
    pub const fn wire_code(&self) -> &'static str {
        match self {
            Self::LegacyRuleModeDisabled => "legacy_rule_mode_disabled",
            Self::InvalidPresetIdentifier => "invalid_preset_identifier",
            Self::InvalidPrincipalRoster => "invalid_principal_roster",
            Self::InvalidEpochOrEnvelopeBounds => "invalid_epoch_or_envelope_bounds",
            Self::UnsupportedWeightTemplate => "unsupported_weight_template",
            Self::AcceptanceIncompleteOrExpired => "acceptance_incomplete_or_expired",
            Self::LineageAllocationAlreadyExists => "lineage_allocation_already_exists",
            Self::InsufficientPayerHoldBalance => "insufficient_payer_hold_balance",
            Self::OperationalHoldExhausted => "operational_hold_exhausted",
            Self::ClosureHoldExhausted => "closure_hold_exhausted",
            Self::InvalidCharterLifecycleState => "invalid_charter_lifecycle_state",
            Self::InvalidWorkUnitTransition => "invalid_work_unit_transition",
            Self::UnverifiedContributionSource => "unverified_contribution_source",
            Self::CatalogDigestMismatch => "catalog_digest_mismatch",
            Self::NoticeWindowClosedOrNotStarted => "notice_window_closed_or_not_started",
            Self::DisputeEscalationHoldInsufficient => "dispute_escalation_hold_insufficient",
            Self::BlueprintDiscountExceedsCap { .. } => "blueprint_discount_exceeds_cap",
            Self::PrimaryMassConservationViolation => "primary_mass_conservation_violation",
            Self::UnsupportedPaidTransferV1 => UNSUPPORTED_PAID_TRANSFER_CODE_V1,
            Self::InvalidSlotTransferRequest => "invalid_slot_transfer_request",
            Self::SemanticConflict => "semantic_conflict",
            Self::ArithmeticOverflow => "arithmetic_overflow",
        }
    }
}

impl fmt::Display for DuoRdContractErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.wire_code())
    }
}

impl std::error::Error for DuoRdContractErrorV1 {}

/// Integer 3D chunk coordinates used for 6-face frontier adjacency checks.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct ChunkCoord3iV1 {
    pub x: i32,
    pub y: i32,
    pub z: i32,
}

impl ChunkCoord3iV1 {
    pub const fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// Overflow-safe Manhattan distance across 3D chunk coordinates.
    pub const fn manhattan_distance(self, other: Self) -> u64 {
        let dx = (self.x as i64 - other.x as i64).unsigned_abs();
        let dy = (self.y as i64 - other.y as i64).unsigned_abs();
        let dz = (self.z as i64 - other.z as i64).unsigned_abs();
        dx + dy + dz
    }

    /// Returns `true` iff `self` and `other` share one of the 6 orthogonal chunk faces.
    pub const fn is_six_face_adjacent_to(self, other: Self) -> bool {
        self.manhattan_distance(other) == 1
    }

    /// Formats canonical `"(x,y,z)"` text for slot-bound field notes.
    pub fn canonical_label(self) -> String {
        format!("({},{},{})", self.x, self.y, self.z)
    }
}

/// Four seed-derived spatial anomaly archetypes for adjacent frontier chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BeltAnomalyKindV1 {
    /// Rich rare metals & catalyst precursors paired with elevated radiation wear.
    HighRadiationRarePocket,
    /// Deep `water_ice_fuel` & volatile fracture supporting fleet range and cooling.
    CryoIceFracture,
    /// Non-fictional derelict engineering hulk yielding bounded `hardware_part` salvage or `MicroDepot` anchor discount.
    DormantBeaconHulk,
    /// Periodic hydrothermal power boost paired with deterministic thermal pulse wear.
    ThermalVentCluster,
}

impl BeltAnomalyKindV1 {
    pub const fn zh_label(self) -> &'static str {
        match self {
            Self::HighRadiationRarePocket => "高辐射富脉",
            Self::CryoIceFracture => "深层冰裂隙",
            Self::DormantBeaconHulk => "休眠信标残骸",
            Self::ThermalVentCluster => "热液地热喷口",
        }
    }

    pub const fn en_label(self) -> &'static str {
        match self {
            Self::HighRadiationRarePocket => "High-Radiation Rare Pocket",
            Self::CryoIceFracture => "Cryo-Ice Fracture",
            Self::DormantBeaconHulk => "Dormant Beacon Hulk",
            Self::ThermalVentCluster => "Thermal Vent Cluster",
        }
    }
}

/// Coarse fragment silhouette visible before deep `SensorPack` survey without leaking hidden tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoarseFragmentSilhouetteV1 {
    CompactCluster,
    FracturedRidge,
    DenseMetallicEcho,
}

/// Minimum public safety hazard disclosure tier (`REQ-WR-FI-003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PublicSafetyHazardTierV1 {
    NominalBaseline,
    ThermalPulseAdvisory,
    ElevatedRadiationWarning,
    SevereRadiationHazard,
}

impl PublicSafetyHazardTierV1 {
    pub const fn code_label(self) -> &'static str {
        match self {
            Self::NominalBaseline => "H0-NOMINAL",
            Self::ThermalPulseAdvisory => "H1-THERMAL",
            Self::ElevatedRadiationWarning => "H2-RAD-WARN",
            Self::SevereRadiationHazard => "H3-RAD-SEVERE",
        }
    }
}

/// Authoritative hidden yield/salvage band revealed only after `SensorPack` deep survey settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrontierMineralBandV1 {
    StandardYield,
    EnrichedVein,
    PrimeMotherlode,
}

impl FrontierMineralBandV1 {
    pub const fn code_label(self) -> &'static str {
        match self {
            Self::StandardYield => "B1-STANDARD",
            Self::EnrichedVein => "B2-ENRICHED",
            Self::PrimeMotherlode => "B3-PRIME",
        }
    }
}

/// Authoritative seed-derived frontier anomaly site (`<= 1` per chunk).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeltSurveySiteV1 {
    pub site_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub rules_version: u32,
    pub coarse_silhouette: CoarseFragmentSilhouetteV1,
    pub public_hazard_tier: PublicSafetyHazardTierV1,
    pub hidden_anomaly_kind: BeltAnomalyKindV1,
    pub hidden_mineral_band: FrontierMineralBandV1,
    pub deep_survey_settled: bool,
    pub public_baseline_published: bool,
}

/// Deterministically derives the single `BeltSurveySiteV1` slot for `(world_seed, chunk_coord, rules_version)`.
pub fn derive_belt_survey_site_v1(
    world_seed: u64,
    chunk_coord: ChunkCoord3iV1,
    rules_version: u32,
) -> BeltSurveySiteV1 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.frontier.belt_survey_site.v1:");
    hasher.update(&world_seed.to_le_bytes());
    hasher.update(&chunk_coord.x.to_le_bytes());
    hasher.update(&chunk_coord.y.to_le_bytes());
    hasher.update(&chunk_coord.z.to_le_bytes());
    hasher.update(&rules_version.to_le_bytes());
    let digest = hasher.finalize();
    let bytes = digest.as_bytes();

    let anomaly_kind = match bytes[0] & 0b11 {
        0 => BeltAnomalyKindV1::HighRadiationRarePocket,
        1 => BeltAnomalyKindV1::CryoIceFracture,
        2 => BeltAnomalyKindV1::DormantBeaconHulk,
        _ => BeltAnomalyKindV1::ThermalVentCluster,
    };
    let mineral_band = match bytes[1] % 3 {
        0 => FrontierMineralBandV1::StandardYield,
        1 => FrontierMineralBandV1::EnrichedVein,
        _ => FrontierMineralBandV1::PrimeMotherlode,
    };
    let coarse_silhouette = match bytes[2] % 3 {
        0 => CoarseFragmentSilhouetteV1::CompactCluster,
        1 => CoarseFragmentSilhouetteV1::FracturedRidge,
        _ => CoarseFragmentSilhouetteV1::DenseMetallicEcho,
    };
    let public_hazard_tier = match anomaly_kind {
        BeltAnomalyKindV1::HighRadiationRarePocket => {
            if bytes[3] & 1 == 0 {
                PublicSafetyHazardTierV1::ElevatedRadiationWarning
            } else {
                PublicSafetyHazardTierV1::SevereRadiationHazard
            }
        }
        BeltAnomalyKindV1::ThermalVentCluster => PublicSafetyHazardTierV1::ThermalPulseAdvisory,
        BeltAnomalyKindV1::CryoIceFracture | BeltAnomalyKindV1::DormantBeaconHulk => {
            PublicSafetyHazardTierV1::NominalBaseline
        }
    };
    let short_hex = hex::encode(&bytes[4..8]);
    let site_id = format!(
        "belt-site:{}_{}_{}:{}",
        chunk_coord.x, chunk_coord.y, chunk_coord.z, short_hex
    );

    BeltSurveySiteV1 {
        site_id,
        chunk_coord,
        rules_version,
        coarse_silhouette,
        public_hazard_tier,
        hidden_anomaly_kind: anomaly_kind,
        hidden_mineral_band: mineral_band,
        deep_survey_settled: false,
        public_baseline_published: false,
    }
}

/// Qualified next development step unlocked once by a `PioneerWindowV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PioneerAllowedStepV1 {
    FirstExtractionBatch,
    MicroDepotAnchor,
    DuoRdSampleLock,
}

/// Time-limited, single-step, at-most-once-transferable pioneer opportunity (`REQ-WR-FI-002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PioneerWindowV1 {
    pub site_id: String,
    pub chunk_coord: ChunkCoord3iV1,
    pub anomaly_kind: BeltAnomalyKindV1,
    pub holder_owner_id: String,
    pub allowed_step: PioneerAllowedStepV1,
    pub issued_at_tick: u64,
    pub expires_at_tick: u64,
    pub transfer_remaining: u8,
}

/// Lifecycle state of a `PioneerWindowV1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PioneerWindowLifecycleV1 {
    Active,
    Consumed {
        consumed_at_tick: u64,
        consumed_by_owner_id: String,
        executed_step: PioneerAllowedStepV1,
    },
    ExpiredToPublicBaseline {
        expired_at_tick: u64,
    },
}

/// Stored pioneer window record pairing the frozen contract struct with lifecycle disposition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PioneerWindowRecordV1 {
    pub window: PioneerWindowV1,
    pub lifecycle: PioneerWindowLifecycleV1,
}

/// Coarse three-band replenishment budget waterline signed by an authoritative service snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplenishBudgetWaterlineV1 {
    Low,
    Medium,
    High,
}

/// Authoritative service replenishment band projection (`REQ-WR-FI-003` & `REQ-FRFR-1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum AuthoritativeReplenishBandV1 {
    /// Fail-closed default when authoritative service signature or budget projection is absent.
    Unavailable { reason: String },
    /// Verified coarse replenishment summary derived from a signed committed chunk budget snapshot.
    Verified {
        snapshot_tick: u64,
        enabled: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_window_start_tick: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remaining_budget_band: Option<ReplenishBudgetWaterlineV1>,
        authority_digest_hex: String,
    },
}

/// Audience tier for `SurveyFieldNoteV1` privacy redaction (`REQ-WR-FI-003`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SurveyFieldNoteAudienceV1 {
    /// Private holder view during an active `PioneerWindowV1`, showing `mineral_band` & expiry tick.
    PioneerWindowHolderPrivate,
    /// Public safety baseline before deep survey or while another holder's `PioneerWindowV1` is active.
    PublicSafetyBaselineOnly,
    /// Public geological baseline after `PioneerWindowV1` consumption or natural expiry.
    PublicGeologicalBaseline,
}

/// 100% snapshot-slot-bound bilingual frontier survey field note (`REQ-WR-NARRATIVE-001..002`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SurveyFieldNoteV1 {
    pub site_id: String,
    pub chunk_coord_label: String,
    pub audience: SurveyFieldNoteAudienceV1,
    pub public_hazard_tier: PublicSafetyHazardTierV1,
    pub recorded_storm_count: u32,
    pub settled_depot_plaque_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub anomaly_kind: Option<BeltAnomalyKindV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mineral_band: Option<FrontierMineralBandV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pioneer_expires_at_tick: Option<u64>,
    pub text_zh: String,
    pub text_en: String,
}

/// Deterministic frontier survey & pioneer window contract errors.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "code", rename_all = "snake_case")]
pub enum FrontierSurveyErrorV1 {
    LegacyRuleModeDisabled,
    ChunkAlreadyActiveCore,
    NonAdjacentLeapfrogRejected,
    LogisticsOrCommsLinkMissing,
    ChunkNotAdmitted,
    SensorPackRequired,
    SiteAlreadySurveyed,
    InvalidWindowDuration,
    PioneerWindowNotFound,
    PioneerWindowNotActive,
    PioneerWindowExpired,
    NotWindowHolder,
    SelfTransferRejected,
    TransferLimitExhausted,
    RecipientIneligibleForFrontierStep,
    AllowedStepMismatch,
    SemanticConflict,
    ArithmeticOverflow,
}

impl FrontierSurveyErrorV1 {
    pub const fn wire_code(&self) -> &'static str {
        match self {
            Self::LegacyRuleModeDisabled => "legacy_rule_mode_disabled",
            Self::ChunkAlreadyActiveCore => "chunk_already_active_core",
            Self::NonAdjacentLeapfrogRejected => "non_adjacent_leapfrog_rejected",
            Self::LogisticsOrCommsLinkMissing => "logistics_or_comms_link_missing",
            Self::ChunkNotAdmitted => "chunk_not_admitted",
            Self::SensorPackRequired => "sensor_pack_required",
            Self::SiteAlreadySurveyed => "site_already_surveyed",
            Self::InvalidWindowDuration => "invalid_window_duration",
            Self::PioneerWindowNotFound => "pioneer_window_not_found",
            Self::PioneerWindowNotActive => "pioneer_window_not_active",
            Self::PioneerWindowExpired => "pioneer_window_expired",
            Self::NotWindowHolder => "not_window_holder",
            Self::SelfTransferRejected => "self_transfer_rejected",
            Self::TransferLimitExhausted => "transfer_limit_exhausted",
            Self::RecipientIneligibleForFrontierStep => "recipient_ineligible_for_frontier_step",
            Self::AllowedStepMismatch => "allowed_step_mismatch",
            Self::SemanticConflict => "semantic_conflict",
            Self::ArithmeticOverflow => "arithmetic_overflow",
        }
    }
}

impl fmt::Display for FrontierSurveyErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.wire_code())
    }
}

impl std::error::Error for FrontierSurveyErrorV1 {}
