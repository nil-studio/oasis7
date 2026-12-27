//! Rule-gated Phase-4 Wave P4-1 industrial spatial archetypes, externality byproduct
//! capture postures, site-scoped standing material substitution policies, and
//! same-family validated successor `50% W` stability-window continuity contracts (`#11108`).

use serde::{Deserialize, Serialize};

use crate::recipe_substitution::{SubstitutionResidualV1, SubstitutionRoundingV1};

/// Basis-point denominator (`100% = 10_000 bps`).
pub const PHASE4_BPS_DENOMINATOR: u32 = 10_000;

/// Canonical continuity factor (`50% = 5_000 bps`) for same-family validated successor cutover.
pub const SAME_FAMILY_SUCCESSOR_CONTINUITY_BPS: u32 = 5_000;

/// Maximum haul loss in parts-per-million (`100% = 1_000_000 ppm`).
pub const MAX_HAUL_LOSS_PPM: i64 = 1_000_000;

/// Rule-version gate controlling Phase-4 Wave P4-1 spatial industrial mechanics.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase4SpatialIndustrialRuleModeV1 {
    /// Default disabled mode preserving legacy factory build, externality, and `W = 0` cutover behavior.
    #[default]
    LegacyDisabled,
    /// Enables Wave P4-1 spatial site tradeoff receipts, byproduct capture postures,
    /// standing material substitution, and bounded `50% W` same-family successor inheritance.
    ActiveV1,
}

impl Phase4SpatialIndustrialRuleModeV1 {
    /// Returns `true` when Wave P4-1 spatial industrial rules are enabled.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Physical site topology archetype contrasting near-extraction vs corridor-hub factory placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpatialSiteArchetypeV1 {
    /// Near raw mineral fragment: lowest input haul loss, higher local wear multiplier (`M > 1`),
    /// compact output buffer, and shared local mitigation pool contention.
    ProximityExtractionSite,
    /// Low-wear silicate/corridor hub near `MicroDepot` or `SiteBeacon`: ample output buffer
    /// and co-located zero-hop terminal handoff, at the cost of longer input haul distance.
    CorridorTerminalHubSite,
}

/// Discrete mitigation-capacity contention band at a candidate factory site.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MitigationPressureBandV1 {
    Low,
    Moderate,
    Contested,
    Saturated,
}

/// Classifies local externality mitigation pressure from `(demand_units, available_units)`.
pub const fn classify_mitigation_pressure_band_v1(
    demand_units: u64,
    available_units: u64,
) -> MitigationPressureBandV1 {
    if available_units == 0 || demand_units >= available_units {
        return MitigationPressureBandV1::Saturated;
    }
    let ratio_bps =
        (demand_units as u128 * PHASE4_BPS_DENOMINATOR as u128) / available_units as u128;
    if ratio_bps >= 7_500 {
        MitigationPressureBandV1::Contested
    } else if ratio_bps >= 3_500 {
        MitigationPressureBandV1::Moderate
    } else {
        MitigationPressureBandV1::Low
    }
}

/// Read-only snapshot candidate metrics for comparing legal factory sites under the same goal.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteTopologyCandidateInputV1 {
    pub site_id: String,
    pub archetype: SpatialSiteArchetypeV1,
    pub input_haul_loss_ppm: i64,
    pub output_buffer_headroom_units: u64,
    pub local_wear_multiplier_ppm: i64,
    pub mitigation_pool_available_units: u64,
    pub mitigation_pool_demand_units: u64,
    pub colocated_beacon_or_terminal_ready: bool,
    pub authority_complete: bool,
}

/// Immutable read-only receipt summarizing the spatial tradeoff locked in when `FactoryBuilt` settles.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SiteTradeoffReceiptV1 {
    pub factory_id: String,
    pub chosen_site_id: String,
    pub chosen_archetype: SpatialSiteArchetypeV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_site_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub counterpart_archetype: Option<SpatialSiteArchetypeV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_haul_loss_delta_ppm: Option<i64>,
    pub output_buffer_headroom_units: u64,
    pub local_wear_multiplier_ppm: i64,
    pub mitigation_pressure_band: MitigationPressureBandV1,
    pub colocated_beacon_or_terminal_ready: bool,
    pub evaluated_at_tick: u64,
}

/// Outcome of evaluating candidate sites for a `BuildFactory` decision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum SiteTradeoffEvaluationOutcomeV1 {
    LegacyDisabled,
    NoSafeSiteFallback,
    SiteUnknownOrDegraded { site_id: String, reason: String },
    Evaluated { receipt: SiteTradeoffReceiptV1 },
}

/// Evaluates `chosen_site_id` against same-snapshot `candidates` without mutating world state.
pub fn evaluate_site_tradeoff_receipt_v1(
    mode: Phase4SpatialIndustrialRuleModeV1,
    factory_id: &str,
    chosen_site_id: &str,
    candidates: &[SiteTopologyCandidateInputV1],
    evaluated_at_tick: u64,
) -> SiteTradeoffEvaluationOutcomeV1 {
    if !mode.is_active() {
        return SiteTradeoffEvaluationOutcomeV1::LegacyDisabled;
    }
    if factory_id.trim().is_empty() || chosen_site_id.trim().is_empty() {
        return SiteTradeoffEvaluationOutcomeV1::SiteUnknownOrDegraded {
            site_id: chosen_site_id.to_string(),
            reason: "empty_factory_or_site_identifier".to_string(),
        };
    }
    if candidates.is_empty() || !candidates.iter().any(|c| c.authority_complete) {
        return SiteTradeoffEvaluationOutcomeV1::NoSafeSiteFallback;
    }
    let Some(chosen) = candidates.iter().find(|c| c.site_id == chosen_site_id) else {
        return SiteTradeoffEvaluationOutcomeV1::SiteUnknownOrDegraded {
            site_id: chosen_site_id.to_string(),
            reason: "site_unknown".to_string(),
        };
    };
    if !chosen.authority_complete {
        return SiteTradeoffEvaluationOutcomeV1::SiteUnknownOrDegraded {
            site_id: chosen.site_id.clone(),
            reason: "site_authority_incomplete_or_degraded".to_string(),
        };
    }
    if !(0..=MAX_HAUL_LOSS_PPM).contains(&chosen.input_haul_loss_ppm)
        || chosen.local_wear_multiplier_ppm <= 0
    {
        return SiteTradeoffEvaluationOutcomeV1::SiteUnknownOrDegraded {
            site_id: chosen.site_id.clone(),
            reason: "invalid_site_loss_or_wear_bounds".to_string(),
        };
    }

    let valid_others: Vec<&SiteTopologyCandidateInputV1> = candidates
        .iter()
        .filter(|c| {
            c.site_id != chosen.site_id
                && c.authority_complete
                && (0..=MAX_HAUL_LOSS_PPM).contains(&c.input_haul_loss_ppm)
                && c.local_wear_multiplier_ppm > 0
        })
        .collect();

    let counterpart = valid_others
        .iter()
        .copied()
        .filter(|c| c.archetype != chosen.archetype)
        .min_by(|a, b| a.site_id.cmp(&b.site_id))
        .or_else(|| {
            valid_others
                .iter()
                .copied()
                .min_by(|a, b| a.site_id.cmp(&b.site_id))
        });

    let pressure = classify_mitigation_pressure_band_v1(
        chosen.mitigation_pool_demand_units,
        chosen.mitigation_pool_available_units,
    );

    SiteTradeoffEvaluationOutcomeV1::Evaluated {
        receipt: SiteTradeoffReceiptV1 {
            factory_id: factory_id.to_string(),
            chosen_site_id: chosen.site_id.clone(),
            chosen_archetype: chosen.archetype,
            counterpart_site_id: counterpart.map(|c| c.site_id.clone()),
            counterpart_archetype: counterpart.map(|c| c.archetype),
            input_haul_loss_delta_ppm: counterpart.map(|c| {
                chosen
                    .input_haul_loss_ppm
                    .saturating_sub(c.input_haul_loss_ppm)
            }),
            output_buffer_headroom_units: chosen.output_buffer_headroom_units,
            local_wear_multiplier_ppm: chosen.local_wear_multiplier_ppm,
            mitigation_pressure_band: pressure,
            colocated_beacon_or_terminal_ready: chosen.colocated_beacon_or_terminal_ready,
            evaluated_at_tick,
        },
    }
}

/// Dual externality operating posture declared on an explicit `ExternalityProfileV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalityMitigationPostureV1 {
    /// Consumes higher short-window mitigation quota without capturing secondary byproducts.
    RunHotShortWindow,
    /// Locks extra scrubbing electricity and dedicated site byproduct buffer space to capture
    /// deterministic secondary materials (`slag` / `resin_precursor`) alongside primary output.
    ContainedWithByproductCapture,
}

/// Overflow handling policy when the target site's dedicated byproduct buffer lacks capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByproductOverflowPolicyV1 {
    /// Fail-closed atomic rejection before the first irreversible sink.
    RejectBeforeFirstSink,
    /// Accepts into `held_pending_disposition` obligation without overflowing the site buffer.
    HoldPendingDisposition,
}

/// Profile-declared rational rule governing secondary byproduct capture under containment.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByproductCaptureRuleV1 {
    pub profile_id: String,
    pub captured_material_kind: String,
    pub capture_numerator: u64,
    pub capture_denominator: u64,
    pub target_site_buffer_slot: String,
    pub extra_electricity_cost: u64,
    pub short_window_mitigation_cost: u64,
    pub contained_mitigation_cost: u64,
    pub overflow_policy: ByproductOverflowPolicyV1,
}

impl ByproductCaptureRuleV1 {
    /// Validates non-empty identifiers and positive rational capture parameters.
    pub fn validate(&self) -> Result<(), ExternalityByproductErrorV1> {
        if self.profile_id.trim().is_empty()
            || self.captured_material_kind.trim().is_empty()
            || self.target_site_buffer_slot.trim().is_empty()
        {
            return Err(ExternalityByproductErrorV1::InvalidCaptureRule {
                reason: "empty_profile_material_or_buffer_slot".to_string(),
            });
        }
        if self.capture_numerator == 0 || self.capture_denominator == 0 {
            return Err(ExternalityByproductErrorV1::InvalidCaptureRule {
                reason: "capture_ratio_must_be_positive".to_string(),
            });
        }
        Ok(())
    }
}

/// Settled externality byproduct disposition outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ByproductCaptureDispositionKindV1 {
    ShortWindowUncaptured,
    CapturedToSiteBuffer,
    HeldPendingDisposition,
}

/// Deterministic evaluation / settlement record for one externality byproduct posture execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByproductCaptureSettlementV1 {
    pub operation_id: String,
    pub profile_id: String,
    pub posture: ExternalityMitigationPostureV1,
    pub disposition: ByproductCaptureDispositionKindV1,
    pub primary_output_qty_unchanged: u64,
    pub mitigation_capacity_consumed: u64,
    pub extra_electricity_consumed: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_material_kind: Option<String>,
    pub captured_qty: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_site_buffer_slot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub captured_byproduct_lot_ref: Option<String>,
}

/// Fail-closed rejection categories for externality byproduct capture evaluation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum ExternalityByproductErrorV1 {
    LegacyDisabled,
    ProfileRequiredUnavailable,
    InvalidCaptureRule { reason: String },
    MitigationCapacityUnavailable { required: u64, available: u64 },
    ElectricityInsufficient { required: u64, available: u64 },
    BufferCapacityOverflowRejected { required: u64, available: u64 },
    IdentityConflict { operation_id: String },
    ArithmeticOverflow,
}

/// Input parameters for [`evaluate_byproduct_capture_posture_v1`].
#[derive(Debug, Clone)]
pub struct ByproductCaptureEvalInputV1<'a> {
    pub mode: Phase4SpatialIndustrialRuleModeV1,
    pub operation_id: &'a str,
    pub rule: Option<&'a ByproductCaptureRuleV1>,
    pub posture: ExternalityMitigationPostureV1,
    pub primary_output_qty: u64,
    pub available_mitigation_capacity: u64,
    pub available_extra_electricity: u64,
    pub available_site_buffer_capacity: u64,
}

/// Pure checked evaluation of `RunHotShortWindow` vs `ContainedWithByproductCapture`.
pub fn evaluate_byproduct_capture_posture_v1(
    input: &ByproductCaptureEvalInputV1<'_>,
) -> Result<ByproductCaptureSettlementV1, ExternalityByproductErrorV1> {
    let ByproductCaptureEvalInputV1 {
        mode,
        operation_id,
        rule,
        posture,
        primary_output_qty,
        available_mitigation_capacity,
        available_extra_electricity,
        available_site_buffer_capacity,
    } = *input;
    if !mode.is_active() {
        return Err(ExternalityByproductErrorV1::LegacyDisabled);
    }
    if operation_id.trim().is_empty() {
        return Err(ExternalityByproductErrorV1::InvalidCaptureRule {
            reason: "empty_operation_id".to_string(),
        });
    }
    let Some(rule) = rule else {
        return Err(ExternalityByproductErrorV1::ProfileRequiredUnavailable);
    };
    rule.validate()?;

    match posture {
        ExternalityMitigationPostureV1::RunHotShortWindow => {
            if available_mitigation_capacity < rule.short_window_mitigation_cost {
                return Err(ExternalityByproductErrorV1::MitigationCapacityUnavailable {
                    required: rule.short_window_mitigation_cost,
                    available: available_mitigation_capacity,
                });
            }
            Ok(ByproductCaptureSettlementV1 {
                operation_id: operation_id.to_string(),
                profile_id: rule.profile_id.clone(),
                posture,
                disposition: ByproductCaptureDispositionKindV1::ShortWindowUncaptured,
                primary_output_qty_unchanged: primary_output_qty,
                mitigation_capacity_consumed: rule.short_window_mitigation_cost,
                extra_electricity_consumed: 0,
                captured_material_kind: None,
                captured_qty: 0,
                target_site_buffer_slot: None,
                captured_byproduct_lot_ref: None,
            })
        }
        ExternalityMitigationPostureV1::ContainedWithByproductCapture => {
            if available_mitigation_capacity < rule.contained_mitigation_cost {
                return Err(ExternalityByproductErrorV1::MitigationCapacityUnavailable {
                    required: rule.contained_mitigation_cost,
                    available: available_mitigation_capacity,
                });
            }
            if available_extra_electricity < rule.extra_electricity_cost {
                return Err(ExternalityByproductErrorV1::ElectricityInsufficient {
                    required: rule.extra_electricity_cost,
                    available: available_extra_electricity,
                });
            }
            let prod = u128::from(primary_output_qty)
                .checked_mul(u128::from(rule.capture_numerator))
                .ok_or(ExternalityByproductErrorV1::ArithmeticOverflow)?;
            let captured_u128 = prod / u128::from(rule.capture_denominator);
            let captured_qty = u64::try_from(captured_u128)
                .map_err(|_| ExternalityByproductErrorV1::ArithmeticOverflow)?;

            if captured_qty > available_site_buffer_capacity {
                match rule.overflow_policy {
                    ByproductOverflowPolicyV1::RejectBeforeFirstSink => {
                        return Err(
                            ExternalityByproductErrorV1::BufferCapacityOverflowRejected {
                                required: captured_qty,
                                available: available_site_buffer_capacity,
                            },
                        );
                    }
                    ByproductOverflowPolicyV1::HoldPendingDisposition => {
                        return Ok(ByproductCaptureSettlementV1 {
                            operation_id: operation_id.to_string(),
                            profile_id: rule.profile_id.clone(),
                            posture,
                            disposition: ByproductCaptureDispositionKindV1::HeldPendingDisposition,
                            primary_output_qty_unchanged: primary_output_qty,
                            mitigation_capacity_consumed: rule.contained_mitigation_cost,
                            extra_electricity_consumed: rule.extra_electricity_cost,
                            captured_material_kind: Some(rule.captured_material_kind.clone()),
                            captured_qty,
                            target_site_buffer_slot: Some(rule.target_site_buffer_slot.clone()),
                            captured_byproduct_lot_ref: None,
                        });
                    }
                }
            }

            let lot_ref = if captured_qty > 0 {
                Some(format!(
                    "byproduct-lot:{operation_id}:{}",
                    rule.target_site_buffer_slot
                ))
            } else {
                None
            };
            Ok(ByproductCaptureSettlementV1 {
                operation_id: operation_id.to_string(),
                profile_id: rule.profile_id.clone(),
                posture,
                disposition: ByproductCaptureDispositionKindV1::CapturedToSiteBuffer,
                primary_output_qty_unchanged: primary_output_qty,
                mitigation_capacity_consumed: rule.contained_mitigation_cost,
                extra_electricity_consumed: rule.extra_electricity_cost,
                captured_material_kind: Some(rule.captured_material_kind.clone()),
                captured_qty,
                target_site_buffer_slot: Some(rule.target_site_buffer_slot.clone()),
                captured_byproduct_lot_ref: lot_ref,
            })
        }
    }
}

/// Site-scoped standing material substitution authorization posture.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum StandingSubstitutionModeV1 {
    /// Default disabled mode: never auto-substitutes alternate inputs.
    #[default]
    Forbidden,
    /// Permits whitelisted rules only when all causal output/quality/terminal dimensions match.
    ConservativeSameCausal,
    /// Permits whitelisted profile-declared conversions/blends including controlled causal cutover.
    OpportunisticProfileBlend,
}

/// Site- or root-scoped standing material substitution delegation policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StandingSubstitutionPolicyV1 {
    pub policy_id: String,
    pub world_id: String,
    pub site_or_root_id: String,
    pub owner_id: String,
    pub owner_generation: u64,
    pub policy_revision: u64,
    #[serde(default)]
    pub mode: StandingSubstitutionModeV1,
    #[serde(default)]
    pub allowed_rule_refs: Vec<String>,
    pub max_extra_loss_bps: u32,
    pub max_extra_power_units: u64,
    pub stall_trigger_ticks: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_tick: Option<u64>,
    #[serde(default)]
    pub revoked: bool,
}

/// Quantitative specification for a whitelisted substitution rule evaluated at execution time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedSubstitutionRuleSpecV1 {
    pub rule_ref: String,
    pub recipe_id: String,
    pub source_material: String,
    pub target_material: String,
    pub ratio_numerator: u64,
    pub ratio_denominator: u64,
    pub executable_target_quantum: u64,
    pub rounding: SubstitutionRoundingV1,
    pub residual_policy: SubstitutionResidualV1,
    pub source_loss_numerator: u64,
    pub source_loss_denominator: u64,
    pub extra_power_units: u64,
    pub conversion_required: bool,
    pub causal_impact_changed: bool,
}

/// Read-only adaptation summary emitted for `OutcomeDispatchV1` / offline return dispatches.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubstitutionAdaptationNoteV1 {
    pub request_id: String,
    pub policy_id: String,
    pub decision_ref: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion_settlement_ref: Option<String>,
    pub rule_ref: String,
    pub ratio_numerator: u64,
    pub ratio_denominator: u64,
    pub target_material: String,
    pub target_qty: u64,
    pub residual_qty: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual_lot_ref: Option<String>,
    pub saved_baseline_stall_ticks: u64,
}

/// Recipe lifecycle states relevant to successor cutover admission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeLifecycleCutoverStateV1 {
    PendingValidation,
    ValidatedPendingAdmission,
    Active,
    Restricted,
    Retiring,
    Retired,
}

/// Input parameters for evaluating bounded `50% W` same-family successor cutover inheritance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SameFamilySuccessorCutoverCheckV1 {
    pub mode: Phase4SpatialIndustrialRuleModeV1,
    pub declared_continuity_bps: u32,
    pub source_lifecycle_state: RecipeLifecycleCutoverStateV1,
    pub target_lifecycle_state: RecipeLifecycleCutoverStateV1,
    pub is_verified_direct_successor: bool,
    pub source_recipe_family_id: String,
    pub target_recipe_family_id: String,
    pub source_factory_id: String,
    pub target_factory_id: String,
    pub source_factory_kind: String,
    pub target_factory_kind: String,
    pub source_terminal_purpose: String,
    pub target_terminal_purpose: String,
    pub explicit_cutover_confirmed: bool,
    pub prior_inheritance_unsettled: bool,
    pub stability_window_before: u32,
}

/// Computes `(w_new, inherited_half_window)` under strict same-family successor rules.
pub fn compute_same_family_successor_window_v1(
    check: &SameFamilySuccessorCutoverCheckV1,
) -> (u32, bool) {
    if !check.mode.is_active()
        || check.declared_continuity_bps != SAME_FAMILY_SUCCESSOR_CONTINUITY_BPS
        || !matches!(
            check.source_lifecycle_state,
            RecipeLifecycleCutoverStateV1::Active | RecipeLifecycleCutoverStateV1::Retiring
        )
        || check.target_lifecycle_state != RecipeLifecycleCutoverStateV1::Active
        || !check.is_verified_direct_successor
        || !check.explicit_cutover_confirmed
        || check.prior_inheritance_unsettled
        || check.source_recipe_family_id.trim().is_empty()
        || check.source_recipe_family_id != check.target_recipe_family_id
        || check.source_factory_id.trim().is_empty()
        || check.source_factory_id != check.target_factory_id
        || check.source_factory_kind.trim().is_empty()
        || check.source_factory_kind != check.target_factory_kind
        || check.source_terminal_purpose != check.target_terminal_purpose
    {
        return (0, false);
    }
    let w_new = ((u64::from(check.stability_window_before)
        * u64::from(SAME_FAMILY_SUCCESSOR_CONTINUITY_BPS))
        / u64::from(PHASE4_BPS_DENOMINATOR)) as u32;
    (w_new, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn site_tradeoff_contrasts_proximity_vs_corridor_and_fails_closed_on_unknown() {
        let cands = vec![
            SiteTopologyCandidateInputV1 {
                site_id: "site-ore".into(),
                archetype: SpatialSiteArchetypeV1::ProximityExtractionSite,
                input_haul_loss_ppm: 10_000,
                output_buffer_headroom_units: 24,
                local_wear_multiplier_ppm: 3_000_000,
                mitigation_pool_available_units: 100,
                mitigation_pool_demand_units: 80,
                colocated_beacon_or_terminal_ready: false,
                authority_complete: true,
            },
            SiteTopologyCandidateInputV1 {
                site_id: "site-hub".into(),
                archetype: SpatialSiteArchetypeV1::CorridorTerminalHubSite,
                input_haul_loss_ppm: 85_000,
                output_buffer_headroom_units: 160,
                local_wear_multiplier_ppm: 1_000_000,
                mitigation_pool_available_units: 100,
                mitigation_pool_demand_units: 20,
                colocated_beacon_or_terminal_ready: true,
                authority_complete: true,
            },
        ];
        assert_eq!(
            evaluate_site_tradeoff_receipt_v1(
                Phase4SpatialIndustrialRuleModeV1::LegacyDisabled,
                "fac-1",
                "site-ore",
                &cands,
                15,
            ),
            SiteTradeoffEvaluationOutcomeV1::LegacyDisabled
        );
        let SiteTradeoffEvaluationOutcomeV1::Evaluated { receipt } =
            evaluate_site_tradeoff_receipt_v1(
                Phase4SpatialIndustrialRuleModeV1::ActiveV1,
                "fac-1",
                "site-ore",
                &cands,
                15,
            )
        else {
            panic!("expected evaluated site tradeoff receipt");
        };
        assert_eq!(receipt.counterpart_site_id.as_deref(), Some("site-hub"));
        assert_eq!(receipt.input_haul_loss_delta_ppm, Some(-75_000));
        assert_eq!(
            receipt.mitigation_pressure_band,
            MitigationPressureBandV1::Contested
        );
        assert!(matches!(
            evaluate_site_tradeoff_receipt_v1(
                Phase4SpatialIndustrialRuleModeV1::ActiveV1,
                "fac-1",
                "site-missing",
                &cands,
                15,
            ),
            SiteTradeoffEvaluationOutcomeV1::SiteUnknownOrDegraded { .. }
        ));
    }

    #[test]
    fn byproduct_capture_and_same_family_half_window_inheritance_enforce_guards() {
        let rule = ByproductCaptureRuleV1 {
            profile_id: "ext.smelt.v1".into(),
            captured_material_kind: "slag".into(),
            capture_numerator: 3,
            capture_denominator: 2,
            target_site_buffer_slot: "buf.slag".into(),
            extra_electricity_cost: 6,
            short_window_mitigation_cost: 25,
            contained_mitigation_cost: 10,
            overflow_policy: ByproductOverflowPolicyV1::RejectBeforeFirstSink,
        };
        let hot = evaluate_byproduct_capture_posture_v1(&ByproductCaptureEvalInputV1 {
            mode: Phase4SpatialIndustrialRuleModeV1::ActiveV1,
            operation_id: "op-hot",
            rule: Some(&rule),
            posture: ExternalityMitigationPostureV1::RunHotShortWindow,
            primary_output_qty: 10,
            available_mitigation_capacity: 30,
            available_extra_electricity: 0,
            available_site_buffer_capacity: 0,
        })
        .unwrap();
        assert_eq!(hot.captured_qty, 0);
        assert_eq!(hot.mitigation_capacity_consumed, 25);

        let cap = evaluate_byproduct_capture_posture_v1(&ByproductCaptureEvalInputV1 {
            mode: Phase4SpatialIndustrialRuleModeV1::ActiveV1,
            operation_id: "op-cap",
            rule: Some(&rule),
            posture: ExternalityMitigationPostureV1::ContainedWithByproductCapture,
            primary_output_qty: 10,
            available_mitigation_capacity: 30,
            available_extra_electricity: 8,
            available_site_buffer_capacity: 15,
        })
        .unwrap();
        assert_eq!(cap.captured_qty, 15);
        assert_eq!(cap.primary_output_qty_unchanged, 10);
        assert!(matches!(
            evaluate_byproduct_capture_posture_v1(&ByproductCaptureEvalInputV1 {
                mode: Phase4SpatialIndustrialRuleModeV1::ActiveV1,
                operation_id: "op-full",
                rule: Some(&rule),
                posture: ExternalityMitigationPostureV1::ContainedWithByproductCapture,
                primary_output_qty: 10,
                available_mitigation_capacity: 30,
                available_extra_electricity: 8,
                available_site_buffer_capacity: 14,
            }),
            Err(
                ExternalityByproductErrorV1::BufferCapacityOverflowRejected {
                    required: 15,
                    available: 14
                }
            )
        ));

        let mut chk = SameFamilySuccessorCutoverCheckV1 {
            mode: Phase4SpatialIndustrialRuleModeV1::ActiveV1,
            declared_continuity_bps: 5_000,
            source_lifecycle_state: RecipeLifecycleCutoverStateV1::Retiring,
            target_lifecycle_state: RecipeLifecycleCutoverStateV1::Active,
            is_verified_direct_successor: true,
            source_recipe_family_id: "fam.iron_smelt".into(),
            target_recipe_family_id: "fam.iron_smelt".into(),
            source_factory_id: "fac.smelter.1".into(),
            target_factory_id: "fac.smelter.1".into(),
            source_factory_kind: "factory.smelter.mk1".into(),
            target_factory_kind: "factory.smelter.mk1".into(),
            source_terminal_purpose: "industrial_feedstock".into(),
            target_terminal_purpose: "industrial_feedstock".into(),
            explicit_cutover_confirmed: true,
            prior_inheritance_unsettled: false,
            stability_window_before: 9,
        };
        assert_eq!(compute_same_family_successor_window_v1(&chk), (4, true));
        chk.prior_inheritance_unsettled = true;
        assert_eq!(compute_same_family_successor_window_v1(&chk), (0, false));
    }
}
