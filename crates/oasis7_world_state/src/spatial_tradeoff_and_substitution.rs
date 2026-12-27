//! Rule-gated Phase-4 Wave P4-1 world-state reducers & replay-deterministic ledgers (`#11108`):
//! - Immutable `SiteTradeoffReceiptV1` recording on `FactoryBuilt` with semantic conflict checks.
//! - Atomic joint externality mitigation & dedicated site byproduct buffer settlement
//!   (`RunHotShortWindow` vs `ContainedWithByproductCapture`) isolated from primary output & `W`.
//! - Site-scoped `StandingSubstitutionPolicyV1` (`owner_generation`-fenced) and single-transaction
//!   `execute_authorized_substitution_and_start_v1` producing distinct `SubstitutionDecisionRecordV1`,
//!   optional `ConversionSettlementRecordV1`, residual buffer credits, and `SubstitutionAdaptationNoteV1`.
//! - Bounded `50% W` (`W_new = floor(W_old * 5000 / 10000)`) same-family validated successor cutover
//!   with single-hop anti-wash lock until at least one real settled production cycle completes.

use std::collections::BTreeMap;
use std::fmt;

use oasis7_agent_api::phase4_spatial_and_substitution::{
    AuthorizedSubstitutionRuleSpecV1, ByproductCaptureDispositionKindV1,
    ByproductCaptureEvalInputV1, ByproductCaptureRuleV1, ByproductCaptureSettlementV1,
    ExternalityByproductErrorV1, ExternalityMitigationPostureV1, PHASE4_BPS_DENOMINATOR,
    Phase4SpatialIndustrialRuleModeV1, RecipeLifecycleCutoverStateV1,
    SameFamilySuccessorCutoverCheckV1, SiteTopologyCandidateInputV1,
    SiteTradeoffEvaluationOutcomeV1, SiteTradeoffReceiptV1, StandingSubstitutionModeV1,
    StandingSubstitutionPolicyV1, SubstitutionAdaptationNoteV1,
    compute_same_family_successor_window_v1, evaluate_byproduct_capture_posture_v1,
    evaluate_site_tradeoff_receipt_v1,
};
use oasis7_agent_api::recipe_substitution::{SubstitutionResidualV1, SubstitutionRoundingV1};
use serde::{Deserialize, Serialize};

use crate::{FactoryProductionState, WorldState};

/// Canonical `WorldState::module_states` key storing [`Phase4SpatialSubstitutionLedgerV1`].
pub const M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY: &str = "m4.phase4_spatial_substitution.v1";

/// Reads the active [`Phase4SpatialIndustrialRuleModeV1`] from `state.module_states`.
pub fn world_phase4_spatial_industrial_rule_mode(
    state: &WorldState,
) -> Phase4SpatialIndustrialRuleModeV1 {
    state
        .module_states
        .get(M4_PHASE4_SPATIAL_SUBSTITUTION_STATE_KEY)
        .and_then(|raw| serde_json::from_slice::<Phase4SpatialSubstitutionLedgerV1>(raw).ok())
        .map(|ledger| ledger.mode)
        .unwrap_or_default()
}

/// Distinct decision record written during [`Phase4SpatialSubstitutionLedgerV1::execute_authorized_substitution_and_start_v1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubstitutionDecisionRecordV1 {
    pub decision_id: String,
    pub request_id: String,
    pub effect_role: String,
    pub policy_id: String,
    pub policy_revision: u64,
    pub owner_id: String,
    pub owner_generation: u64,
    pub site_or_root_id: String,
    pub rule_ref: String,
    pub recipe_id: String,
    pub source_material: String,
    pub target_material: String,
    pub target_qty: u64,
    pub decided_at_tick: u64,
}

/// Distinct conversion settlement record written only when `rule.conversion_required == true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConversionSettlementRecordV1 {
    pub settlement_id: String,
    pub decision_id: String,
    pub request_id: String,
    pub effect_role: String,
    pub source_lot_id: String,
    pub source_material: String,
    pub source_debited_total_qty: u64,
    pub source_converted_base_qty: u64,
    pub explicit_loss_qty: u64,
    pub residual_retained_qty: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub residual_lot_ref: Option<String>,
    pub target_material: String,
    pub target_credited_qty: u64,
    pub extra_power_spent: u64,
    pub settled_at_tick: u64,
}

/// Complete atomic bundle produced by `execute_authorized_substitution_and_start_v1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthorizedSubstitutionExecutionReceiptV1 {
    pub request_id: String,
    pub request_fingerprint: String,
    pub decision: SubstitutionDecisionRecordV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversion_settlement: Option<ConversionSettlementRecordV1>,
    pub adaptation_note: SubstitutionAdaptationNoteV1,
    pub root_start_ready: bool,
    pub causal_cutover_triggered: bool,
}

/// Held byproduct obligation created when `ByproductOverflowPolicyV1::HoldPendingDisposition` triggers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldByproductObligationV1 {
    pub operation_id: String,
    pub profile_id: String,
    pub target_site_buffer_slot: String,
    pub material_kind: String,
    pub held_qty: u64,
}

/// Per-factory recipe lineage state enforcing the single-hop `50% W` anti-wash lock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FactoryRecipeWindowLineageV1 {
    pub factory_id: String,
    pub factory_kind: String,
    pub active_recipe_id: String,
    pub recipe_family_id: String,
    pub terminal_purpose: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_recipe_id: Option<String>,
    pub stability_window_w: u32,
    pub inherited_without_settled_cycle: bool,
    pub settled_cycles_on_active_recipe: u32,
}

/// Deterministic receipt emitted on a controlled successor recipe cutover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SameFamilySuccessorCutoverReceiptV1 {
    pub cutover_id: String,
    pub factory_id: String,
    pub parent_recipe_id: String,
    pub successor_recipe_id: String,
    pub recipe_family_id: String,
    pub stability_window_before: u32,
    pub stability_window_after: u32,
    pub inherited_half_window: bool,
    pub settled_at_tick: u64,
}

/// Input command for [`Phase4SpatialSubstitutionLedgerV1::execute_authorized_substitution_and_start_v1`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExecuteAuthorizedSubstitutionInputV1<'a> {
    pub request_id: &'a str,
    pub policy_id: &'a str,
    pub caller_owner_id: &'a str,
    pub current_owner_generation: u64,
    pub site_or_root_id: &'a str,
    pub source_lot_id: &'a str,
    pub target_qty: u64,
    pub offered_source_lot_qty: u64,
    pub available_extra_power_units: u64,
    pub residual_buffer_slot: &'a str,
    pub observed_stall_ticks: u64,
    pub current_tick: u64,
    pub rule: &'a AuthorizedSubstitutionRuleSpecV1,
}

/// Input command for [`Phase4SpatialSubstitutionLedgerV1::apply_same_family_successor_cutover_v1`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApplySameFamilySuccessorCutoverInputV1<'a> {
    pub cutover_id: &'a str,
    pub factory_id: &'a str,
    pub source_factory_kind: &'a str,
    pub target_factory_kind: &'a str,
    pub parent_recipe_id: &'a str,
    pub successor_recipe_id: &'a str,
    pub source_recipe_family_id: &'a str,
    pub target_recipe_family_id: &'a str,
    pub source_terminal_purpose: &'a str,
    pub target_terminal_purpose: &'a str,
    pub source_lifecycle_state: RecipeLifecycleCutoverStateV1,
    pub target_lifecycle_state: RecipeLifecycleCutoverStateV1,
    pub is_verified_direct_successor: bool,
    pub declared_continuity_bps: u32,
    pub explicit_cutover_confirmed: bool,
    pub settled_at_tick: u64,
}

/// Deterministic domain errors for Wave P4-1 spatial & substitution state transitions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "error", rename_all = "snake_case")]
pub enum Phase4SpatialSubstitutionErrorV1 {
    LegacyDisabled,
    EmptyIdentifier {
        field: String,
    },
    IdentityConflict {
        key: String,
    },
    SiteEvaluationFailed {
        outcome: SiteTradeoffEvaluationOutcomeV1,
    },
    ExternalityRejected {
        source: ExternalityByproductErrorV1,
    },
    PolicyNotFound {
        policy_id: String,
    },
    PolicyRevokedOrExpired {
        policy_id: String,
    },
    OwnerOrScopeMismatch {
        policy_id: String,
    },
    OwnerGenerationRotated {
        expected: u64,
        actual: u64,
    },
    SubstitutionForbidden,
    RuleNotWhitelisted {
        rule_ref: String,
    },
    StallTriggerNotReached {
        observed: u64,
        trigger: u64,
    },
    CausalChangeRejectedInConservativeMode {
        rule_ref: String,
    },
    InvalidRuleParameters {
        reason: String,
    },
    QuantizationBlocked,
    ExtraLossCeilingBreached {
        computed_bps: u32,
        max_bps: u32,
    },
    ExtraPowerCeilingBreached {
        required: u64,
        max_allowed: u64,
    },
    InsufficientExtraPower {
        required: u64,
        available: u64,
    },
    InsufficientSourceLot {
        required: u64,
        available: u64,
    },
    ResidualNotPermitted {
        residual_qty: u64,
    },
    ResidualBufferOverflow {
        required: u64,
        available: u64,
    },
    ArithmeticOverflow,
}

impl fmt::Display for Phase4SpatialSubstitutionErrorV1 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "phase4 spatial/substitution rejected: {self:?}")
    }
}

impl std::error::Error for Phase4SpatialSubstitutionErrorV1 {}

/// Replay-deterministic ledger for Wave P4-1 site tradeoffs, externality byproduct capture,
/// standing material substitution, and same-family successor `50% W` continuity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phase4SpatialSubstitutionLedgerV1 {
    #[serde(default)]
    pub mode: Phase4SpatialIndustrialRuleModeV1,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_tradeoff_receipts_by_factory: BTreeMap<String, SiteTradeoffReceiptV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub mitigation_pools_available: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_byproduct_buffers: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_byproduct_buffer_caps: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub held_byproduct_obligations: BTreeMap<String, HeldByproductObligationV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub externality_settlements: BTreeMap<String, (String, ByproductCaptureSettlementV1)>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub standing_substitution_policies: BTreeMap<String, StandingSubstitutionPolicyV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub source_lot_balances: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub target_slot_balances: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_residual_buffers: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub site_residual_buffer_caps: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub substitution_executions: BTreeMap<String, AuthorizedSubstitutionExecutionReceiptV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub factory_recipe_lineage: BTreeMap<String, FactoryRecipeWindowLineageV1>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub successor_cutover_receipts: BTreeMap<String, (String, SameFamilySuccessorCutoverReceiptV1)>,
}

impl Phase4SpatialSubstitutionLedgerV1 {
    /// Creates a new Wave P4-1 ledger configured with `mode`.
    pub fn new(mode: Phase4SpatialIndustrialRuleModeV1) -> Self {
        Self {
            mode,
            ..Self::default()
        }
    }

    /// Evaluates and records an immutable `SiteTradeoffReceiptV1` for `factory_id` (replay-idempotent).
    pub fn record_factory_site_tradeoff_v1(
        &mut self,
        factory_id: &str,
        chosen_site_id: &str,
        candidates: &[SiteTopologyCandidateInputV1],
        evaluated_at_tick: u64,
    ) -> Result<SiteTradeoffReceiptV1, Phase4SpatialSubstitutionErrorV1> {
        let outcome = evaluate_site_tradeoff_receipt_v1(
            self.mode,
            factory_id,
            chosen_site_id,
            candidates,
            evaluated_at_tick,
        );
        let SiteTradeoffEvaluationOutcomeV1::Evaluated { receipt } = outcome else {
            return Err(Phase4SpatialSubstitutionErrorV1::SiteEvaluationFailed { outcome });
        };
        if let Some(existing) = self.site_tradeoff_receipts_by_factory.get(factory_id) {
            if existing == &receipt {
                return Ok(existing.clone());
            }
            return Err(Phase4SpatialSubstitutionErrorV1::IdentityConflict {
                key: factory_id.to_string(),
            });
        }
        self.site_tradeoff_receipts_by_factory
            .insert(factory_id.to_string(), receipt.clone());
        Ok(receipt)
    }

    /// Atomically evaluates and commits one externality mitigation & byproduct capture disposition.
    pub fn commit_externality_byproduct_disposition_v1(
        &mut self,
        operation_id: &str,
        mitigation_pool_id: &str,
        rule: Option<&ByproductCaptureRuleV1>,
        posture: ExternalityMitigationPostureV1,
        primary_output_qty: u64,
        available_extra_electricity: u64,
    ) -> Result<ByproductCaptureSettlementV1, Phase4SpatialSubstitutionErrorV1> {
        if mitigation_pool_id.trim().is_empty() {
            return Err(Phase4SpatialSubstitutionErrorV1::EmptyIdentifier {
                field: "mitigation_pool_id".to_string(),
            });
        }
        let fp = hash_semantic_json(&(
            operation_id,
            mitigation_pool_id,
            rule,
            posture,
            primary_output_qty,
        ));
        if let Some((prior_fp, prior_rec)) = self.externality_settlements.get(operation_id) {
            if prior_fp == &fp {
                return Ok(prior_rec.clone());
            }
            return Err(Phase4SpatialSubstitutionErrorV1::IdentityConflict {
                key: operation_id.to_string(),
            });
        }

        let pool_avail = self
            .mitigation_pools_available
            .get(mitigation_pool_id)
            .copied()
            .unwrap_or(0);
        let buf_rem = if let Some(r) = rule {
            let cap = self
                .site_byproduct_buffer_caps
                .get(&r.target_site_buffer_slot)
                .copied()
                .unwrap_or(0);
            let used = self
                .site_byproduct_buffers
                .get(&r.target_site_buffer_slot)
                .copied()
                .unwrap_or(0);
            cap.saturating_sub(used)
        } else {
            0
        };

        let settlement = evaluate_byproduct_capture_posture_v1(&ByproductCaptureEvalInputV1 {
            mode: self.mode,
            operation_id,
            rule,
            posture,
            primary_output_qty,
            available_mitigation_capacity: pool_avail,
            available_extra_electricity,
            available_site_buffer_capacity: buf_rem,
        })
        .map_err(|source| Phase4SpatialSubstitutionErrorV1::ExternalityRejected { source })?;

        let next_byproduct_buf = match settlement.disposition {
            ByproductCaptureDispositionKindV1::CapturedToSiteBuffer
                if settlement.captured_qty > 0 =>
            {
                if let Some(slot) = &settlement.target_site_buffer_slot {
                    let cur = self.site_byproduct_buffers.get(slot).copied().unwrap_or(0);
                    Some((
                        slot.clone(),
                        cur.checked_add(settlement.captured_qty)
                            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        };

        self.mitigation_pools_available.insert(
            mitigation_pool_id.to_string(),
            pool_avail - settlement.mitigation_capacity_consumed,
        );
        match settlement.disposition {
            ByproductCaptureDispositionKindV1::ShortWindowUncaptured => {}
            ByproductCaptureDispositionKindV1::CapturedToSiteBuffer => {
                if let Some((slot, next_val)) = next_byproduct_buf {
                    self.site_byproduct_buffers.insert(slot, next_val);
                }
            }
            ByproductCaptureDispositionKindV1::HeldPendingDisposition => {
                if let (Some(slot), Some(mat)) = (
                    &settlement.target_site_buffer_slot,
                    &settlement.captured_material_kind,
                ) {
                    self.held_byproduct_obligations.insert(
                        operation_id.to_string(),
                        HeldByproductObligationV1 {
                            operation_id: operation_id.to_string(),
                            profile_id: settlement.profile_id.clone(),
                            target_site_buffer_slot: slot.clone(),
                            material_kind: mat.clone(),
                            held_qty: settlement.captured_qty,
                        },
                    );
                }
            }
        }
        self.externality_settlements
            .insert(operation_id.to_string(), (fp, settlement.clone()));
        Ok(settlement)
    }

    /// Installs or updates a site-scoped [`StandingSubstitutionPolicyV1`].
    pub fn install_standing_substitution_policy_v1(
        &mut self,
        policy: StandingSubstitutionPolicyV1,
    ) -> Result<(), Phase4SpatialSubstitutionErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4SpatialSubstitutionErrorV1::LegacyDisabled);
        }
        for (field, val) in [
            ("policy_id", policy.policy_id.as_str()),
            ("world_id", policy.world_id.as_str()),
            ("site_or_root_id", policy.site_or_root_id.as_str()),
            ("owner_id", policy.owner_id.as_str()),
        ] {
            if val.trim().is_empty() {
                return Err(Phase4SpatialSubstitutionErrorV1::EmptyIdentifier {
                    field: field.to_string(),
                });
            }
        }
        self.standing_substitution_policies
            .insert(policy.policy_id.clone(), policy);
        Ok(())
    }

    /// Atomically re-validates a standing substitution policy and commits decision, optional
    /// conversion + residual lot, target material credit, and adaptation note in one transaction.
    pub fn execute_authorized_substitution_and_start_v1(
        &mut self,
        input: &ExecuteAuthorizedSubstitutionInputV1<'_>,
    ) -> Result<AuthorizedSubstitutionExecutionReceiptV1, Phase4SpatialSubstitutionErrorV1> {
        if !self.mode.is_active() {
            return Err(Phase4SpatialSubstitutionErrorV1::LegacyDisabled);
        }
        for (field, val) in [
            ("request_id", input.request_id),
            ("policy_id", input.policy_id),
            ("caller_owner_id", input.caller_owner_id),
            ("site_or_root_id", input.site_or_root_id),
            ("source_lot_id", input.source_lot_id),
            ("residual_buffer_slot", input.residual_buffer_slot),
        ] {
            if val.trim().is_empty() {
                return Err(Phase4SpatialSubstitutionErrorV1::EmptyIdentifier {
                    field: field.to_string(),
                });
            }
        }

        let fp = hash_semantic_json(&(
            input.request_id,
            input.policy_id,
            input.caller_owner_id,
            input.current_owner_generation,
            input.site_or_root_id,
            input.source_lot_id,
            input.target_qty,
            input.offered_source_lot_qty,
            input.residual_buffer_slot,
            input.rule,
        ));
        if let Some(existing) = self.substitution_executions.get(input.request_id) {
            if existing.request_fingerprint == fp {
                return Ok(existing.clone());
            }
            return Err(Phase4SpatialSubstitutionErrorV1::IdentityConflict {
                key: input.request_id.to_string(),
            });
        }

        let Some(policy) = self.standing_substitution_policies.get(input.policy_id) else {
            return Err(Phase4SpatialSubstitutionErrorV1::PolicyNotFound {
                policy_id: input.policy_id.to_string(),
            });
        };
        if policy.revoked
            || policy
                .expires_at_tick
                .is_some_and(|exp| input.current_tick > exp)
        {
            return Err(Phase4SpatialSubstitutionErrorV1::PolicyRevokedOrExpired {
                policy_id: policy.policy_id.clone(),
            });
        }
        if policy.owner_id != input.caller_owner_id
            || policy.site_or_root_id != input.site_or_root_id
        {
            return Err(Phase4SpatialSubstitutionErrorV1::OwnerOrScopeMismatch {
                policy_id: policy.policy_id.clone(),
            });
        }
        if policy.owner_generation != input.current_owner_generation {
            return Err(Phase4SpatialSubstitutionErrorV1::OwnerGenerationRotated {
                expected: policy.owner_generation,
                actual: input.current_owner_generation,
            });
        }
        if policy.mode == StandingSubstitutionModeV1::Forbidden {
            return Err(Phase4SpatialSubstitutionErrorV1::SubstitutionForbidden);
        }
        if !policy
            .allowed_rule_refs
            .iter()
            .any(|r| r == &input.rule.rule_ref)
        {
            return Err(Phase4SpatialSubstitutionErrorV1::RuleNotWhitelisted {
                rule_ref: input.rule.rule_ref.clone(),
            });
        }
        if input.observed_stall_ticks < policy.stall_trigger_ticks {
            return Err(Phase4SpatialSubstitutionErrorV1::StallTriggerNotReached {
                observed: input.observed_stall_ticks,
                trigger: policy.stall_trigger_ticks,
            });
        }
        if policy.mode == StandingSubstitutionModeV1::ConservativeSameCausal
            && input.rule.causal_impact_changed
        {
            return Err(
                Phase4SpatialSubstitutionErrorV1::CausalChangeRejectedInConservativeMode {
                    rule_ref: input.rule.rule_ref.clone(),
                },
            );
        }

        let rule = input.rule;
        if input.target_qty == 0
            || rule.ratio_numerator == 0
            || rule.ratio_denominator == 0
            || rule.executable_target_quantum == 0
            || rule.source_loss_denominator == 0
        {
            return Err(Phase4SpatialSubstitutionErrorV1::InvalidRuleParameters {
                reason: "zero_quantity_ratio_quantum_or_loss_denominator".to_string(),
            });
        }
        if !input
            .target_qty
            .is_multiple_of(rule.executable_target_quantum)
        {
            return Err(Phase4SpatialSubstitutionErrorV1::QuantizationBlocked);
        }
        if rule.extra_power_units > policy.max_extra_power_units {
            return Err(
                Phase4SpatialSubstitutionErrorV1::ExtraPowerCeilingBreached {
                    required: rule.extra_power_units,
                    max_allowed: policy.max_extra_power_units,
                },
            );
        }
        if input.available_extra_power_units < rule.extra_power_units {
            return Err(Phase4SpatialSubstitutionErrorV1::InsufficientExtraPower {
                required: rule.extra_power_units,
                available: input.available_extra_power_units,
            });
        }

        let raw_num = u128::from(input.target_qty)
            .checked_mul(u128::from(rule.ratio_numerator))
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let den = u128::from(rule.ratio_denominator);
        let base_source_u128 = match rule.rounding {
            SubstitutionRoundingV1::Exact => {
                if !raw_num.is_multiple_of(den) {
                    return Err(Phase4SpatialSubstitutionErrorV1::QuantizationBlocked);
                }
                raw_num / den
            }
            SubstitutionRoundingV1::Ceil => raw_num.div_ceil(den),
        };
        let loss_num = u128::from(input.target_qty)
            .checked_mul(u128::from(rule.source_loss_numerator))
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let loss_den = u128::from(rule.source_loss_denominator);
        if !loss_num.is_multiple_of(loss_den) {
            return Err(Phase4SpatialSubstitutionErrorV1::QuantizationBlocked);
        }
        let explicit_loss_u128 = loss_num / loss_den;
        let required_source_u128 = base_source_u128
            .checked_add(explicit_loss_u128)
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;

        let base_source_qty = u64::try_from(base_source_u128)
            .map_err(|_| Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let explicit_loss_qty = u64::try_from(explicit_loss_u128)
            .map_err(|_| Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let required_source_qty = u64::try_from(required_source_u128)
            .map_err(|_| Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;

        // Compute effective extra loss in basis points: (rounding_overhead + explicit_loss) / ideal_base
        let rounding_overhead_scaled = base_source_u128
            .checked_mul(den)
            .and_then(|v| v.checked_sub(raw_num))
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let explicit_loss_scaled = explicit_loss_u128
            .checked_mul(den)
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let total_extra_scaled = rounding_overhead_scaled
            .checked_add(explicit_loss_scaled)
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let computed_loss_bps_u128 = total_extra_scaled
            .checked_mul(u128::from(PHASE4_BPS_DENOMINATOR))
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?
            .div_ceil(raw_num);
        let computed_loss_bps = u32::try_from(computed_loss_bps_u128).unwrap_or(u32::MAX);
        if computed_loss_bps > policy.max_extra_loss_bps {
            return Err(Phase4SpatialSubstitutionErrorV1::ExtraLossCeilingBreached {
                computed_bps: computed_loss_bps,
                max_bps: policy.max_extra_loss_bps,
            });
        }

        let ledger_lot_avail = self
            .source_lot_balances
            .get(input.source_lot_id)
            .copied()
            .unwrap_or(input.offered_source_lot_qty);
        if input.offered_source_lot_qty < required_source_qty {
            return Err(Phase4SpatialSubstitutionErrorV1::InsufficientSourceLot {
                required: required_source_qty,
                available: input.offered_source_lot_qty,
            });
        }
        if ledger_lot_avail < input.offered_source_lot_qty {
            return Err(Phase4SpatialSubstitutionErrorV1::InsufficientSourceLot {
                required: input.offered_source_lot_qty,
                available: ledger_lot_avail,
            });
        }
        let residual_qty = input.offered_source_lot_qty - required_source_qty;
        let next_residual_balance = if residual_qty > 0 {
            if rule.residual_policy == SubstitutionResidualV1::Reject {
                return Err(Phase4SpatialSubstitutionErrorV1::ResidualNotPermitted {
                    residual_qty,
                });
            }
            let cap = self
                .site_residual_buffer_caps
                .get(input.residual_buffer_slot)
                .copied()
                .unwrap_or(0);
            let used = self
                .site_residual_buffers
                .get(input.residual_buffer_slot)
                .copied()
                .unwrap_or(0);
            let rem = cap.saturating_sub(used);
            if residual_qty > rem {
                return Err(Phase4SpatialSubstitutionErrorV1::ResidualBufferOverflow {
                    required: residual_qty,
                    available: rem,
                });
            }
            Some(
                used.checked_add(residual_qty)
                    .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?,
            )
        } else {
            None
        };
        let target_slot_key = format!("{}:{}", input.site_or_root_id, rule.target_material);
        let cur_target_balance = self
            .target_slot_balances
            .get(&target_slot_key)
            .copied()
            .unwrap_or(0);
        let next_target_balance = cur_target_balance
            .checked_add(input.target_qty)
            .ok_or(Phase4SpatialSubstitutionErrorV1::ArithmeticOverflow)?;
        let remaining_in_source_lot = ledger_lot_avail - input.offered_source_lot_qty;

        // All preconditions & checked balances verified — commit atomic ledger updates & distinct linked records.
        self.source_lot_balances
            .insert(input.source_lot_id.to_string(), remaining_in_source_lot);
        if let Some(next_res) = next_residual_balance {
            self.site_residual_buffers
                .insert(input.residual_buffer_slot.to_string(), next_res);
        }
        self.target_slot_balances
            .insert(target_slot_key, next_target_balance);

        let decision_id = format!("sub-dec:{}", input.request_id);
        let residual_lot_ref = (residual_qty > 0).then(|| {
            format!(
                "res-lot:{}:{}",
                input.request_id, input.residual_buffer_slot
            )
        });

        let decision = SubstitutionDecisionRecordV1 {
            decision_id: decision_id.clone(),
            request_id: input.request_id.to_string(),
            effect_role: "substitution_decision".to_string(),
            policy_id: policy.policy_id.clone(),
            policy_revision: policy.policy_revision,
            owner_id: policy.owner_id.clone(),
            owner_generation: policy.owner_generation,
            site_or_root_id: policy.site_or_root_id.clone(),
            rule_ref: rule.rule_ref.clone(),
            recipe_id: rule.recipe_id.clone(),
            source_material: rule.source_material.clone(),
            target_material: rule.target_material.clone(),
            target_qty: input.target_qty,
            decided_at_tick: input.current_tick,
        };

        let conversion_settlement =
            rule.conversion_required
                .then(|| ConversionSettlementRecordV1 {
                    settlement_id: format!("conv-settle:{}", input.request_id),
                    decision_id: decision_id.clone(),
                    request_id: input.request_id.to_string(),
                    effect_role: "conversion_settlement".to_string(),
                    source_lot_id: input.source_lot_id.to_string(),
                    source_material: rule.source_material.clone(),
                    source_debited_total_qty: input.offered_source_lot_qty,
                    source_converted_base_qty: base_source_qty,
                    explicit_loss_qty,
                    residual_retained_qty: residual_qty,
                    residual_lot_ref: residual_lot_ref.clone(),
                    target_material: rule.target_material.clone(),
                    target_credited_qty: input.target_qty,
                    extra_power_spent: rule.extra_power_units,
                    settled_at_tick: input.current_tick,
                });

        let adaptation_note = SubstitutionAdaptationNoteV1 {
            request_id: input.request_id.to_string(),
            policy_id: policy.policy_id.clone(),
            decision_ref: decision_id,
            conversion_settlement_ref: conversion_settlement
                .as_ref()
                .map(|c| c.settlement_id.clone()),
            rule_ref: rule.rule_ref.clone(),
            ratio_numerator: rule.ratio_numerator,
            ratio_denominator: rule.ratio_denominator,
            target_material: rule.target_material.clone(),
            target_qty: input.target_qty,
            residual_qty,
            residual_lot_ref,
            saved_baseline_stall_ticks: input.observed_stall_ticks,
        };

        let receipt = AuthorizedSubstitutionExecutionReceiptV1 {
            request_id: input.request_id.to_string(),
            request_fingerprint: fp,
            decision,
            conversion_settlement,
            adaptation_note,
            root_start_ready: true,
            causal_cutover_triggered: rule.causal_impact_changed,
        };
        self.substitution_executions
            .insert(input.request_id.to_string(), receipt.clone());
        Ok(receipt)
    }

    /// Applies a controlled successor recipe cutover on `factory_id`, enforcing single-hop `50% W`
    /// anti-wash inheritance and updating `production` cleanly without migrating parent receipts.
    pub fn apply_same_family_successor_cutover_v1(
        &mut self,
        production: &FactoryProductionState,
        input: &ApplySameFamilySuccessorCutoverInputV1<'_>,
    ) -> Result<
        (FactoryProductionState, SameFamilySuccessorCutoverReceiptV1),
        Phase4SpatialSubstitutionErrorV1,
    > {
        for (field, val) in [
            ("cutover_id", input.cutover_id),
            ("factory_id", input.factory_id),
            ("parent_recipe_id", input.parent_recipe_id),
            ("successor_recipe_id", input.successor_recipe_id),
        ] {
            if val.trim().is_empty() {
                return Err(Phase4SpatialSubstitutionErrorV1::EmptyIdentifier {
                    field: field.to_string(),
                });
            }
        }
        let cut_fp = hash_semantic_json(input);
        if let Some((prior_fp, existing)) = self.successor_cutover_receipts.get(input.cutover_id) {
            if prior_fp == &cut_fp {
                return Ok((production.clone(), existing.clone()));
            }
            return Err(Phase4SpatialSubstitutionErrorV1::IdentityConflict {
                key: input.cutover_id.to_string(),
            });
        }

        let prior_lineage = self.factory_recipe_lineage.get(input.factory_id);
        let prior_inheritance_unsettled =
            prior_lineage.is_some_and(|lin| lin.inherited_without_settled_cycle);
        let w_before = prior_lineage
            .map(|lin| lin.stability_window_w)
            .unwrap_or(production.same_recipe_repeat_count);

        let check = SameFamilySuccessorCutoverCheckV1 {
            mode: self.mode,
            declared_continuity_bps: input.declared_continuity_bps,
            source_lifecycle_state: input.source_lifecycle_state,
            target_lifecycle_state: input.target_lifecycle_state,
            is_verified_direct_successor: input.is_verified_direct_successor,
            source_recipe_family_id: input.source_recipe_family_id.to_string(),
            target_recipe_family_id: input.target_recipe_family_id.to_string(),
            source_factory_id: input.factory_id.to_string(),
            target_factory_id: input.factory_id.to_string(),
            source_factory_kind: input.source_factory_kind.to_string(),
            target_factory_kind: input.target_factory_kind.to_string(),
            source_terminal_purpose: input.source_terminal_purpose.to_string(),
            target_terminal_purpose: input.target_terminal_purpose.to_string(),
            explicit_cutover_confirmed: input.explicit_cutover_confirmed,
            prior_inheritance_unsettled,
            stability_window_before: w_before,
        };
        let (w_after, inherited) = compute_same_family_successor_window_v1(&check);

        self.factory_recipe_lineage.insert(
            input.factory_id.to_string(),
            FactoryRecipeWindowLineageV1 {
                factory_id: input.factory_id.to_string(),
                factory_kind: input.target_factory_kind.to_string(),
                active_recipe_id: input.successor_recipe_id.to_string(),
                recipe_family_id: input.target_recipe_family_id.to_string(),
                terminal_purpose: input.target_terminal_purpose.to_string(),
                parent_recipe_id: Some(input.parent_recipe_id.to_string()),
                stability_window_w: w_after,
                inherited_without_settled_cycle: inherited,
                settled_cycles_on_active_recipe: 0,
            },
        );

        let mut next_prod = production.clone();
        next_prod.same_recipe_repeat_count = w_after;
        next_prod.last_completed_recipe_id =
            (w_after > 0).then(|| input.successor_recipe_id.to_string());
        next_prod.last_completed_canonical_snapshot = None;

        let receipt = SameFamilySuccessorCutoverReceiptV1 {
            cutover_id: input.cutover_id.to_string(),
            factory_id: input.factory_id.to_string(),
            parent_recipe_id: input.parent_recipe_id.to_string(),
            successor_recipe_id: input.successor_recipe_id.to_string(),
            recipe_family_id: input.target_recipe_family_id.to_string(),
            stability_window_before: w_before,
            stability_window_after: w_after,
            inherited_half_window: inherited,
            settled_at_tick: input.settled_at_tick,
        };
        self.successor_cutover_receipts
            .insert(input.cutover_id.to_string(), (cut_fp, receipt.clone()));
        Ok((next_prod, receipt))
    }

    /// Records a real settled production cycle on `factory_id`, advancing `W` and clearing
    /// any pending single-hop successor inheritance lock.
    pub fn record_settled_recipe_cycle_on_lineage_v1(
        &mut self,
        factory_id: &str,
        factory_kind: &str,
        recipe_id: &str,
        recipe_family_id: &str,
        terminal_purpose: &str,
    ) -> u32 {
        let entry = self
            .factory_recipe_lineage
            .entry(factory_id.to_string())
            .or_insert_with(|| FactoryRecipeWindowLineageV1 {
                factory_id: factory_id.to_string(),
                factory_kind: factory_kind.to_string(),
                active_recipe_id: recipe_id.to_string(),
                recipe_family_id: recipe_family_id.to_string(),
                terminal_purpose: terminal_purpose.to_string(),
                parent_recipe_id: None,
                stability_window_w: 0,
                inherited_without_settled_cycle: false,
                settled_cycles_on_active_recipe: 0,
            });
        if entry.active_recipe_id != recipe_id {
            entry.active_recipe_id = recipe_id.to_string();
            entry.recipe_family_id = recipe_family_id.to_string();
            entry.terminal_purpose = terminal_purpose.to_string();
            entry.stability_window_w = 1;
            entry.inherited_without_settled_cycle = false;
            entry.settled_cycles_on_active_recipe = 1;
        } else {
            entry.stability_window_w = entry.stability_window_w.saturating_add(1);
            entry.inherited_without_settled_cycle = false;
            entry.settled_cycles_on_active_recipe =
                entry.settled_cycles_on_active_recipe.saturating_add(1);
        }
        entry.stability_window_w
    }
}

fn hash_semantic_json<T: Serialize>(value: &T) -> String {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    let mut h = blake3::Hasher::new();
    h.update(b"oasis7.m4.phase4_spatial_substitution.semantic_key.v1:");
    h.update(&bytes);
    h.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests;
