//! Shared read-model DTOs for `DilemmaInboxView` (`DES-WR-IA-014`) and starter
//! progressive cognitive folding + 4-state pipeline summary (`Viewer §8.5`).
// dark: #9838

use oasis7_wasm_abi::MaterialStack;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_DILEMMA_INBOX_CARDS: usize = 2;

/// Deterministic priority order:
/// `PriorOutcomeUnknown > GrantOrControlRisk > GuardrailEscalated > OutputContainerOrDurabilityBlocked`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DilemmaPriorityClassV1 {
    PriorOutcomeUnknown,
    GrantOrControlRisk,
    GuardrailEscalated,
    OutputContainerOrDurabilityBlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DilemmaWindowCompletenessV1 {
    #[default]
    CompleteSinceAck,
    SnapshotFallbackWithGap,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DilemmaSettledProgressSummaryV1 {
    pub window_completeness: DilemmaWindowCompletenessV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_acknowledged_seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub earliest_retained_event_seq: Option<u64>,
    #[serde(default)]
    pub settled_output_stacks: Vec<MaterialStack>,
    pub settled_grant_spent_units: u64,
    #[serde(default)]
    pub current_authoritative_balances: BTreeMap<String, u64>,
    #[serde(default)]
    pub receipt_refs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DilemmaEscalationCauseV1 {
    pub priority_class: DilemmaPriorityClassV1,
    pub trigger_kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_object_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_value: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threshold_value: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocking_cut_seq: Option<u64>,
    pub summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DilemmaOptionKindV1 {
    ReconcileOriginalRequest,
    AdjustGuardrailOnce,
    SwitchToPowerOrMaintenancePrep,
    RenewOrExpandGrant,
    ClearOutputOrRepairFactory,
    HoldAndKeepSettledOutput,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DilemmaOptionV1 {
    pub option_id: String,
    pub kind: DilemmaOptionKindV1,
    pub label: String,
    pub action_ref: String,
    pub creates_new_request_identity: bool,
    pub allowed: bool,
    pub estimated_cost_summary: String,
    pub risk_summary: String,
    pub recommended: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DilemmaCardV1 {
    pub card_id: String,
    pub agent_id: String,
    pub settled_progress_summary: DilemmaSettledProgressSummaryV1,
    pub escalation_cause: DilemmaEscalationCauseV1,
    pub verified_options: Vec<DilemmaOptionV1>,
}

impl DilemmaCardV1 {
    /// Enforces `DES-WR-IA-014`: 1..=3 options, and `PriorOutcomeUnknown`
    /// exposes `ReconcileOriginalRequest` as the sole option with zero new-ID creation.
    pub fn validate_contract(&self) -> Result<(), &'static str> {
        if self.verified_options.is_empty() || self.verified_options.len() > 3 {
            return Err("DilemmaCardV1 verified_options must contain 1..=3 items");
        }
        if self.escalation_cause.priority_class == DilemmaPriorityClassV1::PriorOutcomeUnknown
            || self.escalation_cause.trigger_kind == "prior_outcome_unknown"
        {
            if self.verified_options.len() != 1 {
                return Err(
                    "PriorOutcomeUnknown DilemmaCardV1 must expose only ReconcileOriginalRequest",
                );
            }
            let sole = &self.verified_options[0];
            if sole.kind != DilemmaOptionKindV1::ReconcileOriginalRequest
                || sole.creates_new_request_identity
            {
                return Err(
                    "PriorOutcomeUnknown sole option must be read-only ReconcileOriginalRequest",
                );
            }
        }
        if self.settled_progress_summary.window_completeness
            == DilemmaWindowCompletenessV1::SnapshotFallbackWithGap
            && !self
                .settled_progress_summary
                .settled_output_stacks
                .is_empty()
        {
            return Err(
                "SnapshotFallbackWithGap must not report synthesized offline output stacks",
            );
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct DilemmaInboxView {
    pub window_completeness: DilemmaWindowCompletenessV1,
    pub total_pending_dilemmas: usize,
    #[serde(default)]
    pub cards: Vec<DilemmaCardV1>,
}

impl DilemmaInboxView {
    /// Deterministically sort and truncate candidate cards to `<= 2` per `DES-WR-IA-014`.
    pub fn from_candidates(
        window_completeness: DilemmaWindowCompletenessV1,
        mut candidates: Vec<DilemmaCardV1>,
    ) -> Self {
        candidates.sort_by(|left, right| {
            left.escalation_cause
                .priority_class
                .cmp(&right.escalation_cause.priority_class)
                .then_with(|| {
                    left.escalation_cause
                        .blocking_cut_seq
                        .unwrap_or(u64::MAX)
                        .cmp(&right.escalation_cause.blocking_cut_seq.unwrap_or(u64::MAX))
                })
                .then_with(|| left.card_id.cmp(&right.card_id))
        });
        let total_pending_dilemmas = candidates.len();
        candidates.truncate(MAX_DILEMMA_INBOX_CARDS);
        Self {
            window_completeness,
            total_pending_dilemmas,
            cards: candidates,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FoldedResourceReadoutV1 {
    pub kind: String,
    pub label: String,
    pub amount: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u64>,
    #[serde(default)]
    pub is_byproduct: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecondaryMetricKindV1 {
    RestrictedSlot1Claim,
    LiquidOc,
    CapabilityGrantBudget,
    DataResource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecondaryMetricReadoutV1 {
    pub kind: SecondaryMetricKindV1,
    pub metric_id: String,
    pub label: String,
    pub current_value: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit_or_cap: Option<u64>,
    pub attention_elevation: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub elevation_reason: Option<String>,
}

/// The 7 internal M4 lifecycle buckets mapped deterministically into 4 player-readable badges.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum M4LifecycleBucketKindV1 {
    QueuedIndustrialAdmission,
    PendingFactoryBuild,
    PendingRecipeExecution,
    PendingMaterialTransit,
    SettledRecipeOutput,
    SettledLogisticsTransfer,
    BlockedProductionOrLifecycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PipelineFourStateKindV1 {
    Queued,
    Executing,
    OutputReady,
    BlockedNeedsDecision,
}

impl PipelineFourStateKindV1 {
    pub const ALL: [Self; 4] = [
        Self::Queued,
        Self::Executing,
        Self::OutputReady,
        Self::BlockedNeedsDecision,
    ];
}

impl M4LifecycleBucketKindV1 {
    pub const ALL: [Self; 7] = [
        Self::QueuedIndustrialAdmission,
        Self::PendingFactoryBuild,
        Self::PendingRecipeExecution,
        Self::PendingMaterialTransit,
        Self::SettledRecipeOutput,
        Self::SettledLogisticsTransfer,
        Self::BlockedProductionOrLifecycle,
    ];

    pub fn four_state_stage(self) -> PipelineFourStateKindV1 {
        match self {
            Self::QueuedIndustrialAdmission => PipelineFourStateKindV1::Queued,
            Self::PendingFactoryBuild
            | Self::PendingRecipeExecution
            | Self::PendingMaterialTransit => PipelineFourStateKindV1::Executing,
            Self::SettledRecipeOutput | Self::SettledLogisticsTransfer => {
                PipelineFourStateKindV1::OutputReady
            }
            Self::BlockedProductionOrLifecycle => PipelineFourStateKindV1::BlockedNeedsDecision,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct M4LifecycleBucketEntryV1 {
    pub bucket: M4LifecycleBucketKindV1,
    pub entry_id: String,
    pub target_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lineage_ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub blocker_code: Option<String>,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PipelineFourStateStageSummaryV1 {
    pub stage: PipelineFourStateKindV1,
    pub count: usize,
    #[serde(default)]
    pub entries: Vec<M4LifecycleBucketEntryV1>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct FourStatePipelineSummaryV1 {
    #[serde(default)]
    pub stages: Vec<PipelineFourStateStageSummaryV1>,
    pub total_entries: usize,
}

impl FourStatePipelineSummaryV1 {
    pub fn from_bucket_entries(mut entries: Vec<M4LifecycleBucketEntryV1>) -> Self {
        entries.sort_by(|left, right| {
            left.bucket
                .cmp(&right.bucket)
                .then_with(|| left.entry_id.cmp(&right.entry_id))
        });
        let total_entries = entries.len();
        let stages = PipelineFourStateKindV1::ALL
            .into_iter()
            .map(|stage| {
                let stage_entries: Vec<_> = entries
                    .iter()
                    .filter(|entry| entry.bucket.four_state_stage() == stage)
                    .cloned()
                    .collect();
                PipelineFourStateStageSummaryV1 {
                    stage,
                    count: stage_entries.len(),
                    entries: stage_entries,
                }
            })
            .collect();
        Self {
            stages,
            total_entries,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StarterCognitiveFoldingViewV1 {
    pub starter_folding_active: bool,
    pub owner_electricity: u64,
    #[serde(default)]
    pub foreground_materials: Vec<FoldedResourceReadoutV1>,
    pub secondary_drawer_default_collapsed: bool,
    #[serde(default)]
    pub secondary_metrics: Vec<SecondaryMetricReadoutV1>,
    #[serde(default)]
    pub elevated_metric_ids: Vec<String>,
    pub pipeline_summary: FourStatePipelineSummaryV1,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_option(kind: DilemmaOptionKindV1, creates_new_id: bool) -> DilemmaOptionV1 {
        DilemmaOptionV1 {
            option_id: format!("{kind:?}"),
            kind,
            label: "Option".into(),
            action_ref: "reconcile".into(),
            creates_new_request_identity: creates_new_id,
            allowed: true,
            estimated_cost_summary: "0 electricity".into(),
            risk_summary: "read-only".into(),
            recommended: true,
        }
    }

    #[test]
    fn prior_outcome_unknown_enforces_sole_reconcile_option() {
        let mut card = DilemmaCardV1 {
            card_id: "card-unknown".into(),
            agent_id: "agent-0".into(),
            settled_progress_summary: DilemmaSettledProgressSummaryV1::default(),
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class: DilemmaPriorityClassV1::PriorOutcomeUnknown,
                trigger_kind: "prior_outcome_unknown".into(),
                policy_id: Some("policy-1".into()),
                intent_id: None,
                target_object_id: Some("factory-1".into()),
                blocking_request_id: Some("req-42".into()),
                observed_value: None,
                threshold_value: None,
                blocking_cut_seq: Some(7),
                summary: "Prior request outcome is unknown.".into(),
            },
            verified_options: vec![sample_option(
                DilemmaOptionKindV1::ReconcileOriginalRequest,
                false,
            )],
        };
        assert!(card.validate_contract().is_ok());

        card.verified_options.push(sample_option(
            DilemmaOptionKindV1::AdjustGuardrailOnce,
            true,
        ));
        assert!(card.validate_contract().is_err());
    }

    #[test]
    fn inbox_orders_by_priority_and_caps_at_two_cards() {
        let make = |id: &str, prio: DilemmaPriorityClassV1, seq: u64| DilemmaCardV1 {
            card_id: id.into(),
            agent_id: "agent-0".into(),
            settled_progress_summary: DilemmaSettledProgressSummaryV1::default(),
            escalation_cause: DilemmaEscalationCauseV1 {
                priority_class: prio,
                trigger_kind: "test".into(),
                policy_id: None,
                intent_id: None,
                target_object_id: None,
                blocking_request_id: None,
                observed_value: None,
                threshold_value: None,
                blocking_cut_seq: Some(seq),
                summary: id.into(),
            },
            verified_options: vec![sample_option(
                DilemmaOptionKindV1::ReconcileOriginalRequest,
                false,
            )],
        };
        let inbox = DilemmaInboxView::from_candidates(
            DilemmaWindowCompletenessV1::CompleteSinceAck,
            vec![
                make(
                    "durability",
                    DilemmaPriorityClassV1::OutputContainerOrDurabilityBlocked,
                    1,
                ),
                make("guardrail", DilemmaPriorityClassV1::GuardrailEscalated, 2),
                make("unknown", DilemmaPriorityClassV1::PriorOutcomeUnknown, 9),
                make("grant", DilemmaPriorityClassV1::GrantOrControlRisk, 4),
            ],
        );
        assert_eq!(inbox.total_pending_dilemmas, 4);
        assert_eq!(inbox.cards.len(), 2);
        assert_eq!(inbox.cards[0].card_id, "unknown");
        assert_eq!(inbox.cards[1].card_id, "grant");
    }

    #[test]
    fn seven_m4_buckets_map_deterministically_into_four_stages() {
        let entries: Vec<_> = M4LifecycleBucketKindV1::ALL
            .into_iter()
            .enumerate()
            .map(|(idx, bucket)| M4LifecycleBucketEntryV1 {
                bucket,
                entry_id: format!("entry-{idx}"),
                target_id: "factory-1".into(),
                lineage_ref: Some(format!("lineage-{idx}")),
                receipt_id: Some(format!("receipt-{idx}")),
                blocker_code: None,
                summary: format!("{bucket:?}"),
            })
            .collect();
        let summary = FourStatePipelineSummaryV1::from_bucket_entries(entries);
        assert_eq!(summary.total_entries, 7);
        assert_eq!(summary.stages.len(), 4);
        assert_eq!(summary.stages[0].stage, PipelineFourStateKindV1::Queued);
        assert_eq!(summary.stages[0].count, 1);
        assert_eq!(summary.stages[1].stage, PipelineFourStateKindV1::Executing);
        assert_eq!(summary.stages[1].count, 3);
        assert_eq!(
            summary.stages[2].stage,
            PipelineFourStateKindV1::OutputReady
        );
        assert_eq!(summary.stages[2].count, 2);
        assert_eq!(
            summary.stages[3].stage,
            PipelineFourStateKindV1::BlockedNeedsDecision
        );
        assert_eq!(summary.stages[3].count, 1);
    }
}
