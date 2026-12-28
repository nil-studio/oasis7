//! Pure read-only `OutcomeDispatchV1` and `HarvestUnpackHeaderV1` projections.
//!
//! Derives deterministic 3-tuple outcome dispatches (net settled outcome, unique
//! primary causal pivot, and symmetric policy credit / literal-compliance posture
//! tradeoff) plus peak-end return unpacking headers strictly from authoritative
//! committed receipts and `DilemmaInboxView` without mutating world state,
//! issuing rewards, or generating non-deterministic LLM prose.

use crate::preflight_intent_echo::{LocalizedEchoTextV1, RiskPosturePresetV1};
use oasis7_agent_api::dilemma_projection::{
    DilemmaInboxView, DilemmaPriorityClassV1, DilemmaWindowCompletenessV1,
};
use oasis7_agent_api::standing_policy::PolicyHardGuardrails;
use oasis7_world_state::MaterialStack;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Durability floor below which a standing-policy halt is classified as saving the asset.
pub const CRITICAL_DURABILITY_FLOOR_PPM: u32 = 200_000;

/// Banned anthropomorphic emotion terms forbidden in controlled bilingual templates.
pub const BANNED_ANTHROPOMORPHIC_TERMS: &[&str] = &[
    "感激", "忠诚", "委屈", "抱歉", "开心", "grateful", "loyal", "sorry",
];

/// Unique highest-priority causal pivot extracted deterministically from a settled receipt.
///
/// Ordered from highest priority to lowest priority:
/// 1. `SubsurfacePocketRevealed`
/// 2. `CrisisWindowWeathered` / `BeaconReliefFulfilled`
/// 3. `GuardrailSavedAsset`
/// 4. `BackpressureOrDurabilityPivot`
/// 5. `SteadyBatchCompleted`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrimaryCausalPivotKindV1 {
    SubsurfacePocketRevealed,
    CrisisWindowWeathered,
    BeaconReliefFulfilled,
    GuardrailSavedAsset,
    BackpressureOrDurabilityPivot,
    SteadyBatchCompleted,
}

impl PrimaryCausalPivotKindV1 {
    /// Returns the fixed 1-based priority tier (`1` is highest, `5` is baseline).
    pub fn priority_tier(self) -> u8 {
        match self {
            Self::SubsurfacePocketRevealed => 1,
            Self::CrisisWindowWeathered | Self::BeaconReliefFulfilled => 2,
            Self::GuardrailSavedAsset => 3,
            Self::BackpressureOrDurabilityPivot => 4,
            Self::SteadyBatchCompleted => 5,
        }
    }
}

/// Deterministic unguarded single-step default baseline at the same snapshot cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CounterfactualBaselineV1 {
    pub electricity_after: u64,
    pub durability_loss_ppm: u32,
    pub transit_loss_units: u64,
}

/// Positive counterfactual delta earned by active standing-policy guardrails or posture.
///
/// Only emitted when at least one conserved metric is strictly greater than zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyCreditDeltaV1 {
    pub preserved_electricity_units: u64,
    pub avoided_durability_loss_ppm: u32,
    pub avoided_transit_loss_units: u64,
    pub summary: LocalizedEchoTextV1,
}

impl PolicyCreditDeltaV1 {
    pub fn has_positive_delta(&self) -> bool {
        self.preserved_electricity_units > 0
            || self.avoided_durability_loss_ppm > 0
            || self.avoided_transit_loss_units > 0
    }
}

/// Classification of factual cost exchange incurred by literal execution of an owner posture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostureTradeoffKindV1 {
    ElectricityDrawdownNearFloor,
    OutputContainerBackpressureReached,
}

/// Symmetric literal-compliance tradeoff note explaining expected costs of `SprintToCap`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PostureTradeoffNoteV1 {
    pub posture: RiskPosturePresetV1,
    pub tradeoff_kind: PostureTradeoffKindV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_value: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_threshold: Option<u64>,
    pub summary: LocalizedEchoTextV1,
}

/// Deterministic 3-tuple player-readable outcome dispatch derived from authoritative receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutcomeDispatchV1 {
    pub receipt_id: String,
    pub evaluated_at_world_revision: u64,
    #[serde(default)]
    pub net_outcome_stacks: Vec<MaterialStack>,
    pub electricity_net_delta: i64,
    #[serde(default)]
    pub settled_receipt_refs: Vec<String>,
    pub primary_causal_pivot: PrimaryCausalPivotKindV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy_credit: Option<PolicyCreditDeltaV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posture_tradeoff: Option<PostureTradeoffNoteV1>,
    pub headline: LocalizedEchoTextV1,
    pub causal_pivot_line: LocalizedEchoTextV1,
    pub issues_ledger_reward: bool,
}

/// Input facts for pure `derive_outcome_dispatch` evaluation.
#[derive(Debug, Clone)]
pub struct OutcomeDispatchInputV1<'a> {
    pub receipt_id: &'a str,
    pub evaluated_at_world_revision: u64,
    pub net_outcome_stacks: &'a [MaterialStack],
    pub electricity_net_delta: i64,
    pub settled_receipt_refs: &'a [String],
    pub risk_posture: RiskPosturePresetV1,
    pub active_guardrails: PolicyHardGuardrails,
    pub subsurface_pocket_revealed: bool,
    pub crisis_window_weathered: bool,
    pub beacon_relief_fulfilled: bool,
    pub guardrail_halted_before_collapse: bool,
    pub output_container_full: bool,
    pub output_buffer_held: bool,
    pub durability_ppm_after: u32,
    pub durability_loss_ppm_actual: u32,
    pub electricity_after: u64,
    pub electricity_transfer_or_build_threshold: Option<u64>,
    pub transit_loss_units_actual: u64,
    pub output_container_used_units: Option<u64>,
    pub output_container_capacity_units: Option<u64>,
    pub unguarded_baseline: Option<CounterfactualBaselineV1>,
}

/// Display ordering for `HarvestUnpackHeaderV1` relative to `DilemmaInboxView`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HarvestHeaderPriorityV1 {
    TopHarvestFirst,
    DeferredBehindSafetyReconciliation,
}

/// Pure read-only peak-end return unpacking header over already-settled receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HarvestUnpackHeaderV1 {
    pub display_priority: HarvestHeaderPriorityV1,
    pub yielded_to_safety_reconciliation: bool,
    pub window_completeness: DilemmaWindowCompletenessV1,
    pub last_acknowledged_seq: u64,
    #[serde(default)]
    pub net_outcome_stacks: Vec<MaterialStack>,
    pub revealed_subsurface_count: u64,
    pub relief_beacon_ack_count: u64,
    pub total_preserved_electricity_units: u64,
    pub total_avoided_durability_loss_ppm: u32,
    pub total_avoided_transit_loss_units: u64,
    #[serde(default)]
    pub settled_receipt_refs: Vec<String>,
    pub headline: LocalizedEchoTextV1,
    pub issues_ledger_reward: bool,
}

/// Input facts for pure `derive_harvest_unpack_header` evaluation.
#[derive(Debug, Clone)]
pub struct HarvestUnpackHeaderInputV1<'a> {
    pub inbox: &'a DilemmaInboxView,
    pub caller_is_authorized_owner: bool,
    pub last_acknowledged_seq: Option<u64>,
    pub dispatches_since_ack: &'a [OutcomeDispatchV1],
    pub relief_beacon_ack_count: u64,
}

/// Derive a deterministic `OutcomeDispatchV1` from authoritative settled facts.
pub fn derive_outcome_dispatch(input: &OutcomeDispatchInputV1<'_>) -> OutcomeDispatchV1 {
    let net_outcome_stacks = aggregate_material_stacks(input.net_outcome_stacks);
    let settled_receipt_refs = dedup_sorted_refs(input.settled_receipt_refs);
    let primary_causal_pivot = select_primary_causal_pivot(input);
    let policy_credit = compute_policy_credit(input);
    let posture_tradeoff = compute_posture_tradeoff(input);
    let headline = build_dispatch_headline(&net_outcome_stacks, input.electricity_net_delta);
    let causal_pivot_line = build_causal_pivot_line(
        primary_causal_pivot,
        input.durability_ppm_after,
        input.electricity_after,
        input.active_guardrails.electricity_floor,
    );

    OutcomeDispatchV1 {
        receipt_id: input.receipt_id.trim().to_string(),
        evaluated_at_world_revision: input.evaluated_at_world_revision,
        net_outcome_stacks,
        electricity_net_delta: input.electricity_net_delta,
        settled_receipt_refs,
        primary_causal_pivot,
        policy_credit,
        posture_tradeoff,
        headline,
        causal_pivot_line,
        issues_ledger_reward: false,
    }
}

/// Derive a pure read-only `HarvestUnpackHeaderV1` with cold-cursor and safety-precedence guards.
///
/// Returns `None` when:
/// - `last_acknowledged_seq` is `None` (cold-cursor guard: never report lifetime balances as fresh harvest);
/// - `dispatches_since_ack` is empty under `SnapshotFallbackWithGap` (zero virtual yields);
/// - there are zero verified dispatches and zero relief beacon acknowledgments.
pub fn derive_harvest_unpack_header(
    input: &HarvestUnpackHeaderInputV1<'_>,
) -> Option<HarvestUnpackHeaderV1> {
    let last_acknowledged_seq = input.last_acknowledged_seq?;

    let is_gap_window =
        input.inbox.window_completeness == DilemmaWindowCompletenessV1::SnapshotFallbackWithGap;
    if is_gap_window && input.dispatches_since_ack.is_empty() {
        return None;
    }
    if input.dispatches_since_ack.is_empty() && input.relief_beacon_ack_count == 0 {
        return None;
    }

    let mut stack_totals: BTreeMap<String, i64> = BTreeMap::new();
    let mut receipt_refs: Vec<String> = Vec::new();
    let mut revealed_subsurface_count: u64 = 0;
    let mut total_preserved_electricity_units: u64 = 0;
    let mut total_avoided_durability_loss_ppm: u32 = 0;
    let mut total_avoided_transit_loss_units: u64 = 0;

    for dispatch in input.dispatches_since_ack {
        for stack in &dispatch.net_outcome_stacks {
            if stack.amount != 0 {
                let entry = stack_totals.entry(stack.kind.clone()).or_insert(0);
                *entry = entry.saturating_add(stack.amount);
            }
        }
        receipt_refs.extend(dispatch.settled_receipt_refs.iter().cloned());
        if dispatch.primary_causal_pivot == PrimaryCausalPivotKindV1::SubsurfacePocketRevealed {
            revealed_subsurface_count = revealed_subsurface_count.saturating_add(1);
        }
        if let Some(credit) = &dispatch.policy_credit {
            total_preserved_electricity_units = total_preserved_electricity_units
                .saturating_add(credit.preserved_electricity_units);
            total_avoided_durability_loss_ppm = total_avoided_durability_loss_ppm
                .saturating_add(credit.avoided_durability_loss_ppm);
            total_avoided_transit_loss_units =
                total_avoided_transit_loss_units.saturating_add(credit.avoided_transit_loss_units);
        }
    }

    let net_outcome_stacks: Vec<MaterialStack> = stack_totals
        .into_iter()
        .filter(|(_, amount)| *amount != 0)
        .map(|(kind, amount)| MaterialStack::new(kind, amount))
        .collect();
    let settled_receipt_refs = dedup_sorted_refs(&receipt_refs);

    let yielded_to_safety_reconciliation = has_safety_reconciliation_precedence(input);
    let display_priority = if yielded_to_safety_reconciliation {
        HarvestHeaderPriorityV1::DeferredBehindSafetyReconciliation
    } else {
        HarvestHeaderPriorityV1::TopHarvestFirst
    };

    let headline = build_harvest_headline(
        yielded_to_safety_reconciliation,
        input.inbox.window_completeness,
        settled_receipt_refs.len(),
        revealed_subsurface_count,
        input.relief_beacon_ack_count,
    );

    Some(HarvestUnpackHeaderV1 {
        display_priority,
        yielded_to_safety_reconciliation,
        window_completeness: input.inbox.window_completeness,
        last_acknowledged_seq,
        net_outcome_stacks,
        revealed_subsurface_count,
        relief_beacon_ack_count: input.relief_beacon_ack_count,
        total_preserved_electricity_units,
        total_avoided_durability_loss_ppm,
        total_avoided_transit_loss_units,
        settled_receipt_refs,
        headline,
        issues_ledger_reward: false,
    })
}

/// Maps raw internal machine action identifiers into clean player-readable bilingual labels.
pub fn format_readable_agency_action_label(raw_action_or_hint: &str) -> LocalizedEchoTextV1 {
    let trimmed = raw_action_or_hint.trim();
    let lower = trimmed.to_ascii_lowercase();

    if lower.contains("build_factory_smelter_mk1") || lower.contains("smelter_mk1") {
        LocalizedEchoTextV1::new("排产建造初阶冶炼厂", "Queue Smelter Mk1 Construction")
    } else if lower.contains("m4_factory_miner_mk1") || lower.contains("miner_mk1") {
        LocalizedEchoTextV1::new("建造初阶采矿厂", "Build Miner Mk1 Facility")
    } else if lower.contains("refine_iron_ingot") {
        LocalizedEchoTextV1::new("精炼铁锭批次", "Refine Iron Ingot Batch")
    } else if lower.contains("clearbyproducttosink") || lower.contains("clear_byproduct_to_sink") {
        LocalizedEchoTextV1::new("清理副产物至处置槽", "Clear Byproduct to Sink")
    } else if lower.contains("backfillslagsubgrade") || lower.contains("backfill_slag_subgrade") {
        LocalizedEchoTextV1::new("炉渣回填金属路基", "Backfill Slag Subgrade")
    } else if lower.contains("build_power_plant") {
        LocalizedEchoTextV1::new("建造发电设施", "Build Power Plant")
    } else if lower.contains("mine_ore") {
        LocalizedEchoTextV1::new("开采矿石批次", "Mine Ore Batch")
    } else {
        let cleaned = trimmed
            .strip_prefix("Queue ")
            .or_else(|| trimmed.strip_prefix("queue "))
            .unwrap_or(trimmed);
        let readable = cleaned.replace('_', " ");
        let zh = if readable.is_empty() {
            "执行常驻委托任务".to_string()
        } else {
            format!("执行受控行动：{readable}")
        };
        let en = if readable.is_empty() {
            "Execute Standing Delegation Task".to_string()
        } else {
            format!("Execute Agency Action: {readable}")
        };
        LocalizedEchoTextV1::new(zh, en)
    }
}

fn select_primary_causal_pivot(input: &OutcomeDispatchInputV1<'_>) -> PrimaryCausalPivotKindV1 {
    if input.subsurface_pocket_revealed {
        PrimaryCausalPivotKindV1::SubsurfacePocketRevealed
    } else if input.crisis_window_weathered {
        PrimaryCausalPivotKindV1::CrisisWindowWeathered
    } else if input.beacon_relief_fulfilled {
        PrimaryCausalPivotKindV1::BeaconReliefFulfilled
    } else if input.guardrail_halted_before_collapse {
        PrimaryCausalPivotKindV1::GuardrailSavedAsset
    } else if input.output_container_full || input.output_buffer_held {
        PrimaryCausalPivotKindV1::BackpressureOrDurabilityPivot
    } else {
        PrimaryCausalPivotKindV1::SteadyBatchCompleted
    }
}

fn compute_policy_credit(input: &OutcomeDispatchInputV1<'_>) -> Option<PolicyCreditDeltaV1> {
    let baseline = input.unguarded_baseline?;
    let preserved_electricity_units = input
        .electricity_after
        .saturating_sub(baseline.electricity_after);
    let avoided_durability_loss_ppm = baseline
        .durability_loss_ppm
        .saturating_sub(input.durability_loss_ppm_actual);
    let avoided_transit_loss_units = baseline
        .transit_loss_units
        .saturating_sub(input.transit_loss_units_actual);

    if preserved_electricity_units == 0
        && avoided_durability_loss_ppm == 0
        && avoided_transit_loss_units == 0
    {
        return None;
    }

    let summary = LocalizedEchoTextV1::new(
        format!(
            "护栏与基线对比已保住：电量 +{preserved_electricity_units}，耐久损耗 -{avoided_durability_loss_ppm} ppm，运输损耗 -{avoided_transit_loss_units}"
        ),
        format!(
            "Policy credit vs unguarded baseline: +{preserved_electricity_units} electricity preserved, -{avoided_durability_loss_ppm} ppm wear avoided, -{avoided_transit_loss_units} transit loss avoided"
        ),
    );

    Some(PolicyCreditDeltaV1 {
        preserved_electricity_units,
        avoided_durability_loss_ppm,
        avoided_transit_loss_units,
        summary,
    })
}

fn compute_posture_tradeoff(input: &OutcomeDispatchInputV1<'_>) -> Option<PostureTradeoffNoteV1> {
    if input.risk_posture != RiskPosturePresetV1::SprintToCap {
        return None;
    }

    if let Some(threshold) = input.electricity_transfer_or_build_threshold
        && input.electricity_after <= threshold
    {
        let summary = LocalizedEchoTextV1::new(
            format!(
                "按已选「激进冲刺」倾向字面执行：当前电量 {} 已压至转移/建厂参考阈值 {} 或以下，属预期成本交换。",
                input.electricity_after, threshold
            ),
            format!(
                "Expected cost exchange of executing selected Sprint to Cap posture: electricity {} is at or below transfer/build threshold {}.",
                input.electricity_after, threshold
            ),
        );
        return Some(PostureTradeoffNoteV1 {
            posture: input.risk_posture,
            tradeoff_kind: PostureTradeoffKindV1::ElectricityDrawdownNearFloor,
            observed_value: Some(input.electricity_after),
            reference_threshold: Some(threshold),
            summary,
        });
    }

    if input.output_container_full || input.output_buffer_held {
        let observed = input.output_container_used_units;
        let threshold = input.output_container_capacity_units;
        let summary = match (observed, threshold) {
            (Some(used), Some(cap)) => LocalizedEchoTextV1::new(
                format!(
                    "按已选「激进冲刺」倾向字面执行：产出容器达到上限（{used}/{cap}），属预期回压代价交换。"
                ),
                format!(
                    "Expected cost exchange of executing selected Sprint to Cap posture: output container reached capacity ({used}/{cap})."
                ),
            ),
            (Some(used), None) => LocalizedEchoTextV1::new(
                format!(
                    "按已选「激进冲刺」倾向字面执行：产出容器触发回压（已占用 {used}），属预期回压代价交换。"
                ),
                format!(
                    "Expected cost exchange of executing selected Sprint to Cap posture: output container backpressure reached (occupied: {used})."
                ),
            ),
            (None, Some(cap)) => LocalizedEchoTextV1::new(
                format!(
                    "按已选「激进冲刺」倾向字面执行：产出容器触发回压（参考上限 {cap}），属预期回压代价交换。"
                ),
                format!(
                    "Expected cost exchange of executing selected Sprint to Cap posture: output container backpressure reached (capacity threshold: {cap})."
                ),
            ),
            (None, None) => LocalizedEchoTextV1::new(
                "按已选「激进冲刺」倾向字面执行：产出容器触发回压或缓冲暂存，属预期回压代价交换。",
                "Expected cost exchange of executing selected Sprint to Cap posture: output container backpressure or buffer hold reached.",
            ),
        };
        return Some(PostureTradeoffNoteV1 {
            posture: input.risk_posture,
            tradeoff_kind: PostureTradeoffKindV1::OutputContainerBackpressureReached,
            observed_value: observed,
            reference_threshold: threshold,
            summary,
        });
    }

    None
}

fn has_safety_reconciliation_precedence(input: &HarvestUnpackHeaderInputV1<'_>) -> bool {
    if !input.caller_is_authorized_owner {
        return true;
    }
    input.inbox.cards.first().is_some_and(|card| {
        matches!(
            card.escalation_cause.priority_class,
            DilemmaPriorityClassV1::PriorOutcomeUnknown
                | DilemmaPriorityClassV1::GrantOrControlRisk
        ) || card.escalation_cause.trigger_kind == "prior_outcome_unknown"
    })
}

fn aggregate_material_stacks(stacks: &[MaterialStack]) -> Vec<MaterialStack> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for stack in stacks {
        if stack.amount != 0 {
            let entry = totals.entry(stack.kind.clone()).or_insert(0);
            *entry = entry.saturating_add(stack.amount);
        }
    }
    totals
        .into_iter()
        .filter(|(_, amount)| *amount != 0)
        .map(|(kind, amount)| MaterialStack::new(kind, amount))
        .collect()
}

fn dedup_sorted_refs(refs: &[String]) -> Vec<String> {
    let mut out: Vec<String> = refs
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

fn build_dispatch_headline(
    net_outcome_stacks: &[MaterialStack],
    electricity_net_delta: i64,
) -> LocalizedEchoTextV1 {
    if net_outcome_stacks.is_empty() {
        return LocalizedEchoTextV1::new(
            format!("已结算回执：电量净变化 {electricity_net_delta:+}"),
            format!("Settled receipt: net electricity delta {electricity_net_delta:+}"),
        );
    }
    let zh_items: Vec<String> = net_outcome_stacks
        .iter()
        .map(|s| format!("{} {:+}", s.kind, s.amount))
        .collect();
    let en_items: Vec<String> = net_outcome_stacks
        .iter()
        .map(|s| format!("{} {:+}", s.kind, s.amount))
        .collect();
    LocalizedEchoTextV1::new(
        format!(
            "已结算：{}，电量 {electricity_net_delta:+}",
            zh_items.join("、")
        ),
        format!(
            "Settled: {}, electricity {electricity_net_delta:+}",
            en_items.join(", ")
        ),
    )
}

fn build_causal_pivot_line(
    pivot: PrimaryCausalPivotKindV1,
    durability_ppm_after: u32,
    electricity_after: u64,
    electricity_floor: u64,
) -> LocalizedEchoTextV1 {
    match pivot {
        PrimaryCausalPivotKindV1::SubsurfacePocketRevealed => LocalizedEchoTextV1::new(
            "关键转折：本次结算揭晓了新的深层矿袋或可回收储层。",
            "Causal pivot: execution revealed a subsurface pocket or salvage deposit.",
        ),
        PrimaryCausalPivotKindV1::CrisisWindowWeathered => LocalizedEchoTextV1::new(
            "关键转折：在生效空间危机窗口内完成了本次结算。",
            "Causal pivot: batch settled under an active spatial crisis window.",
        ),
        PrimaryCausalPivotKindV1::BeaconReliefFulfilled => LocalizedEchoTextV1::new(
            "关键转折：本次结算履约了异步救援信标挂单。",
            "Causal pivot: execution fulfilled an asynchronous relief beacon.",
        ),
        PrimaryCausalPivotKindV1::GuardrailSavedAsset => LocalizedEchoTextV1::new(
            format!(
                "关键转折：硬护栏及时停机保住底线（耐久 {durability_ppm_after} ppm，电量 {electricity_after} / 底线 {electricity_floor}）。"
            ),
            format!(
                "Causal pivot: hard guardrail halted to preserve floor (durability {durability_ppm_after} ppm, electricity {electricity_after} / floor {electricity_floor})."
            ),
        ),
        PrimaryCausalPivotKindV1::BackpressureOrDurabilityPivot => LocalizedEchoTextV1::new(
            "关键转折：产出容器回压或缓冲暂存触发本批收束。",
            "Causal pivot: output container backpressure or buffer hold capped this batch.",
        ),
        PrimaryCausalPivotKindV1::SteadyBatchCompleted => LocalizedEchoTextV1::new(
            "关键转折：按既定护栏边界完成常规批次。",
            "Causal pivot: completed baseline batch cleanly within guardrails.",
        ),
    }
}

fn build_harvest_headline(
    yielded_to_safety: bool,
    completeness: DilemmaWindowCompletenessV1,
    receipt_count: usize,
    subsurface_count: u64,
    relief_count: u64,
) -> LocalizedEchoTextV1 {
    if yielded_to_safety {
        return LocalizedEchoTextV1::new(
            format!("已折叠 {receipt_count} 条已结算回执摘要；请先处理置顶安全对账或授权核查。"),
            format!(
                "Deferred summary of {receipt_count} settled receipt(s); resolve top-priority safety reconciliation first."
            ),
        );
    }
    match completeness {
        DilemmaWindowCompletenessV1::SnapshotFallbackWithGap => LocalizedEchoTextV1::new(
            format!("部分窗口汇总：仅统计 {receipt_count} 条权威已验证回执（未合成离线产出）。"),
            format!(
                "Partial window summary: {receipt_count} verified authoritative receipt(s) only (no synthesized offline yields)."
            ),
        ),
        DilemmaWindowCompletenessV1::CompleteSinceAck => LocalizedEchoTextV1::new(
            format!(
                "离线已结算 {receipt_count} 条回执（深层揭晓 {subsurface_count}，信标履约 {relief_count}）。"
            ),
            format!(
                "Settled {receipt_count} receipt(s) since ack (subsurface reveals: {subsurface_count}, beacon reliefs: {relief_count})."
            ),
        ),
    }
}

#[cfg(test)]
#[path = "outcome_dispatch_tests.rs"]
mod tests;
