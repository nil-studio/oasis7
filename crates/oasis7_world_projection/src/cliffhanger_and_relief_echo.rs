//! Pure read-only `NextDispatchCliffhangerViewV1` and `AsyncReliefEchoV1` projections.
//!
//! Derives deterministic return cliffhangers restricted to the `70%..=95%` committed
//! progress window and privacy-scoped asynchronous relief echoes stripped of private
//! counterparty state and `owner_private` custom callsigns.

use crate::dilemma_inbox::resolve_live_owner_id;
use crate::outcome_dispatch::format_readable_agency_action_label;
use crate::preflight_intent_echo::LocalizedEchoTextV1;
use oasis7_agent_api::spatial_beacon::{
    CrisisInstanceV2, SiteBeaconFulfilledReceiptV1, SpatialCrisisAnchor, SpatialCrisisStatusV2,
};
use oasis7_agent_api::standing_policy::{StandingPolicyStatusV1, StandingPolicyV1};
use oasis7_world_state::{MaterialStack, WorldState};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Lower inclusive bound (70.00%) for Zeigarnik return cliffhanger eligibility.
pub const CLIFFHANGER_MIN_PROGRESS_BPS: u32 = 7_000;

/// Upper inclusive bound (95.00%) for Zeigarnik return cliffhanger eligibility.
pub const CLIFFHANGER_MAX_PROGRESS_BPS: u32 = 9_500;

/// Full progress basis-points ceiling (100.00%).
const FULL_PROGRESS_BPS: u32 = 10_000;

/// Canonical anonymized public label for relief counterparties.
pub const ANONYMIZED_COUNTERPARTY_ZH_CN: &str = "过境远征行动体";
pub const ANONYMIZED_COUNTERPARTY_EN_US: &str = "Passing expedition unit";

/// Keys that must never appear in external `/v1/game/*` or public `WorldFeed` relief echo JSON.
pub const ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS: &[&str] = &[
    "taker_balance",
    "taker_electricity",
    "taker_route",
    "taker_intent",
    "custom_callsign",
    "provider_custom_callsign",
    "taker_custom_callsign",
    "taker_agent_id",
    "taker_material_ledger",
    "taker_private_state",
];

/// Supported committed milestone sources for `NextDispatchCliffhangerViewV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CliffhangerMilestoneKindV1 {
    PendingRecipeJob,
    StandingPolicyCap,
    ConfiguredMiningCycle,
}

impl CliffhangerMilestoneKindV1 {
    pub fn trigger_event_kind(self) -> &'static str {
        match self {
            Self::PendingRecipeJob => "recipe_job_completed",
            Self::StandingPolicyCap => "standing_policy_cap_reached",
            Self::ConfiguredMiningCycle => "configured_mining_milestone_reached",
        }
    }
}

/// Publicly configured (non-hidden) mining cycle milestone input.
///
/// Callers must never populate `target_cycles` from an unrevealed
/// `SubsurfaceDiscoverySlot` threshold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfiguredMiningMilestoneInputV1 {
    pub milestone_id: String,
    pub agent_id: String,
    pub action_or_label_hint: String,
    pub completed_cycles: u64,
    pub target_cycles: u64,
}

/// Deterministic Zeigarnik return cliffhanger view for the `70%..=95%` window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextDispatchCliffhangerViewV1 {
    pub milestone_id: String,
    pub milestone_kind: CliffhangerMilestoneKindV1,
    pub completed_units: u64,
    pub target_units: u64,
    pub progress_bps: u32,
    pub remaining_ticks_or_units: u64,
    pub trigger_event_kind: String,
    pub milestone_summary: LocalizedEchoTextV1,
    pub headline: LocalizedEchoTextV1,
    pub evaluated_at_world_revision: u64,
}

/// Input parameters for pure `derive_next_dispatch_cliffhanger` evaluation.
#[derive(Debug, Clone)]
pub struct NextDispatchCliffhangerInputV1<'a> {
    pub state: &'a WorldState,
    pub evaluated_at_world_revision: u64,
    pub current_tick: u64,
    pub authoritative_live_owner_id: Option<Option<&'a str>>,
    pub caller_owner_id: Option<&'a str>,
    pub controlled_agent_id: Option<&'a str>,
    pub standing_policies: &'a [StandingPolicyV1],
    pub configured_mining_milestones: &'a [ConfiguredMiningMilestoneInputV1],
}

struct CliffhangerCandidate {
    milestone_id: String,
    milestone_kind: CliffhangerMilestoneKindV1,
    completed_units: u64,
    target_units: u64,
    progress_bps: u32,
    remaining_ticks_or_units: u64,
    action_or_label_hint: String,
}

/// Pure read-only derivation of the single top `NextDispatchCliffhangerViewV1`.
///
/// Returns `None` when the caller is not the authorized live owner or when no
/// committed milestone falls within `7_000..=9_500` basis points.
pub fn derive_next_dispatch_cliffhanger(
    input: &NextDispatchCliffhangerInputV1<'_>,
) -> Option<NextDispatchCliffhangerViewV1> {
    let agent_id = input
        .controlled_agent_id
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let caller_owner_id = input
        .caller_owner_id
        .map(str::trim)
        .filter(|id| !id.is_empty())?;
    let live_owner_id =
        resolve_live_owner_id(input.state, agent_id, input.authoritative_live_owner_id)?;
    if live_owner_id != caller_owner_id {
        return None;
    }

    let mut candidates: Vec<CliffhangerCandidate> = Vec::new();
    for job in input.state.pending_recipe_jobs.values() {
        let total_ticks = u64::from(job.duration_ticks);
        if job.requester_agent_id != agent_id || total_ticks == 0 {
            continue;
        }
        let start_tick = job.ready_at.saturating_sub(total_ticks);
        let elapsed_ticks = input
            .current_tick
            .saturating_sub(start_tick)
            .min(total_ticks);
        let progress_bps = compute_progress_bps(elapsed_ticks, total_ticks);
        if in_cliffhanger_window(progress_bps) {
            candidates.push(CliffhangerCandidate {
                milestone_id: job.job_id.to_string(),
                milestone_kind: CliffhangerMilestoneKindV1::PendingRecipeJob,
                completed_units: elapsed_ticks,
                target_units: total_ticks,
                progress_bps,
                remaining_ticks_or_units: job.ready_at.saturating_sub(input.current_tick),
                action_or_label_hint: job.recipe_id.clone(),
            });
        }
    }

    for policy in input.standing_policies {
        let cap = policy.stop_condition.cap;
        if policy.status != StandingPolicyStatusV1::Active
            || policy.owner_id != caller_owner_id
            || policy.agent_id != agent_id
            || cap == 0
        {
            continue;
        }
        let settled = policy.settled_progress.min(cap);
        let progress_bps = compute_progress_bps(settled, cap);
        if in_cliffhanger_window(progress_bps) {
            let hint = policy
                .target_scope
                .recipe_id
                .as_deref()
                .or_else(|| {
                    policy
                        .target_scope
                        .allowed_action_kinds
                        .first()
                        .map(String::as_str)
                })
                .unwrap_or(policy.target_scope.object_id.as_str());
            candidates.push(CliffhangerCandidate {
                milestone_id: policy.policy_id.clone(),
                milestone_kind: CliffhangerMilestoneKindV1::StandingPolicyCap,
                completed_units: settled,
                target_units: cap,
                progress_bps,
                remaining_ticks_or_units: cap.saturating_sub(policy.settled_progress),
                action_or_label_hint: hint.to_string(),
            });
        }
    }

    for milestone in input.configured_mining_milestones {
        if milestone.agent_id != agent_id || milestone.target_cycles == 0 {
            continue;
        }
        let completed = milestone.completed_cycles.min(milestone.target_cycles);
        let progress_bps = compute_progress_bps(completed, milestone.target_cycles);
        if in_cliffhanger_window(progress_bps) {
            candidates.push(CliffhangerCandidate {
                milestone_id: milestone.milestone_id.clone(),
                milestone_kind: CliffhangerMilestoneKindV1::ConfiguredMiningCycle,
                completed_units: completed,
                target_units: milestone.target_cycles,
                progress_bps,
                remaining_ticks_or_units: milestone
                    .target_cycles
                    .saturating_sub(milestone.completed_cycles),
                action_or_label_hint: milestone.action_or_label_hint.clone(),
            });
        }
    }

    candidates.sort_by(|a, b| {
        b.progress_bps
            .cmp(&a.progress_bps)
            .then_with(|| a.remaining_ticks_or_units.cmp(&b.remaining_ticks_or_units))
            .then_with(|| a.milestone_id.cmp(&b.milestone_id))
    });
    candidates
        .into_iter()
        .next()
        .map(|cand| build_cliffhanger_view(cand, input.evaluated_at_world_revision))
}

fn compute_progress_bps(completed: u64, target: u64) -> u32 {
    if target == 0 {
        return 0;
    }
    let numerator = u128::from(completed.min(target)).saturating_mul(u128::from(FULL_PROGRESS_BPS));
    u32::try_from(numerator / u128::from(target))
        .unwrap_or(FULL_PROGRESS_BPS)
        .min(FULL_PROGRESS_BPS)
}

fn in_cliffhanger_window(progress_bps: u32) -> bool {
    (CLIFFHANGER_MIN_PROGRESS_BPS..=CLIFFHANGER_MAX_PROGRESS_BPS).contains(&progress_bps)
}

fn build_cliffhanger_view(
    cand: CliffhangerCandidate,
    evaluated_at_world_revision: u64,
) -> NextDispatchCliffhangerViewV1 {
    let CliffhangerCandidate {
        milestone_id,
        milestone_kind,
        completed_units,
        target_units,
        progress_bps,
        remaining_ticks_or_units,
        action_or_label_hint,
    } = cand;
    let milestone_summary = format_readable_agency_action_label(&action_or_label_hint);
    let pct_whole = progress_bps / 100;
    let (unit_label_zh, unit_label_en) = match milestone_kind {
        CliffhangerMilestoneKindV1::PendingRecipeJob => ("tick", "tick(s)"),
        CliffhangerMilestoneKindV1::StandingPolicyCap => ("单位", "unit(s)"),
        CliffhangerMilestoneKindV1::ConfiguredMiningCycle => ("周期", "cycle(s)"),
    };
    let headline = LocalizedEchoTextV1::new(
        format!(
            "待拆封进度预告：{} 已完成 {pct_whole}%（距触发还差 {remaining_ticks_or_units} {unit_label_zh}）。",
            milestone_summary.zh_cn
        ),
        format!(
            "Next dispatch preview: {} at {pct_whole}% ({remaining_ticks_or_units} {unit_label_en} remaining to trigger).",
            milestone_summary.en_us
        ),
    );
    NextDispatchCliffhangerViewV1 {
        milestone_id,
        milestone_kind,
        completed_units,
        target_units,
        progress_bps,
        remaining_ticks_or_units,
        trigger_event_kind: milestone_kind.trigger_event_kind().to_string(),
        milestone_summary,
        headline,
        evaluated_at_world_revision,
    }
}

/// Kind of asynchronous relief service represented by an `AsyncReliefEchoV1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AsyncReliefKindV1 {
    EscrowBeaconFulfilled,
    MicroDepotResupplyServed,
}

/// Privacy-scoped asynchronous beacon or micro-depot relief echo.
///
/// Physically excludes taker private balances, battery state, private intent,
/// downstream routes, raw counterparty IDs, and any `owner_private` `custom_callsign`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AsyncReliefEchoV1 {
    pub settlement_id: String,
    pub facility_or_beacon_id: String,
    pub site_or_location_id: String,
    pub relief_kind: AsyncReliefKindV1,
    #[serde(default)]
    pub delivered_stacks: Vec<MaterialStack>,
    pub settled_at_tick: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crisis_context_tag: Option<String>,
    pub cumulative_unique_assisted_count: u32,
    pub counterparty_public_label: LocalizedEchoTextV1,
    pub summary_line: LocalizedEchoTextV1,
    pub issues_ledger_reward: bool,
}

/// Authoritative input record for deriving an `AsyncReliefEchoV1`.
///
/// `taker_agent_id` is used strictly in memory to deduplicate unique assisted
/// counterparties and is never copied into `AsyncReliefEchoV1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsyncReliefSettlementRecordV1 {
    pub settlement_id: String,
    pub facility_or_beacon_id: String,
    pub site_id: String,
    pub location_id: String,
    pub provider_owner_id: String,
    pub taker_agent_id: String,
    pub relief_kind: AsyncReliefKindV1,
    pub delivered_stacks: Vec<MaterialStack>,
    pub settled_at_tick: u64,
}

impl AsyncReliefSettlementRecordV1 {
    /// Build a relief settlement input directly from an authoritative `SiteBeaconFulfilledReceiptV1`.
    pub fn from_site_beacon_fulfilled(
        receipt: &SiteBeaconFulfilledReceiptV1,
        relief_kind: AsyncReliefKindV1,
    ) -> Self {
        Self {
            settlement_id: receipt.receipt_id.clone(),
            facility_or_beacon_id: receipt.beacon_id.clone(),
            site_id: receipt.site_id.clone(),
            location_id: receipt.location_id.clone(),
            provider_owner_id: receipt.maker_owner_id.clone(),
            taker_agent_id: receipt.taker_agent_id.clone(),
            relief_kind,
            delivered_stacks: vec![MaterialStack {
                kind: receipt.material_kind.clone(),
                amount: receipt.filled_qty.max(0),
            }],
            settled_at_tick: receipt.fulfilled_at_tick,
        }
    }
}

/// Input parameters for pure `derive_async_relief_echoes` evaluation.
#[derive(Debug, Clone)]
pub struct AsyncReliefEchoInputV1<'a> {
    pub provider_owner_id: &'a str,
    pub settlements: &'a [AsyncReliefSettlementRecordV1],
    pub spatial_crises: &'a [CrisisInstanceV2],
    /// Optional mapping from `site_id` or `location_id` to canonical crisis anchor labels
    /// (such as `"chunk:1:2:0"` or `"edge:corridor-a"`).
    pub site_anchor_labels: &'a BTreeMap<String, String>,
}

/// Derive deterministic, privacy-stripped `AsyncReliefEchoV1` entries in chronological order.
pub fn derive_async_relief_echoes(input: &AsyncReliefEchoInputV1<'_>) -> Vec<AsyncReliefEchoV1> {
    let provider_owner_id = input.provider_owner_id.trim();
    if provider_owner_id.is_empty() {
        return Vec::new();
    }

    let mut relevant: Vec<&AsyncReliefSettlementRecordV1> = input
        .settlements
        .iter()
        .filter(|rec| rec.provider_owner_id == provider_owner_id)
        .collect();

    relevant.sort_by(|a, b| {
        a.settled_at_tick
            .cmp(&b.settled_at_tick)
            .then_with(|| a.settlement_id.cmp(&b.settlement_id))
    });

    let mut seen_counterparties: BTreeSet<&str> = BTreeSet::new();
    let mut echoes: Vec<AsyncReliefEchoV1> = Vec::with_capacity(relevant.len());

    for record in relevant {
        let taker_id = record.taker_agent_id.trim();
        if !taker_id.is_empty() {
            seen_counterparties.insert(taker_id);
        }
        let unique_count = u32::try_from(seen_counterparties.len()).unwrap_or(u32::MAX);
        let crisis_context_tag =
            match_crisis_context_tag(record, input.spatial_crises, input.site_anchor_labels);
        let site_or_location_id = if !record.site_id.trim().is_empty() {
            record.site_id.trim().to_string()
        } else {
            record.location_id.trim().to_string()
        };
        let delivered_stacks = aggregate_positive_stacks(&record.delivered_stacks);
        let counterparty_public_label =
            LocalizedEchoTextV1::new(ANONYMIZED_COUNTERPARTY_ZH_CN, ANONYMIZED_COUNTERPARTY_EN_US);
        let summary_line = build_relief_summary_line(
            record.relief_kind,
            &delivered_stacks,
            crisis_context_tag.as_deref(),
            unique_count,
            &counterparty_public_label,
        );

        echoes.push(AsyncReliefEchoV1 {
            settlement_id: record.settlement_id.trim().to_string(),
            facility_or_beacon_id: record.facility_or_beacon_id.trim().to_string(),
            site_or_location_id,
            relief_kind: record.relief_kind,
            delivered_stacks,
            settled_at_tick: record.settled_at_tick,
            crisis_context_tag,
            cumulative_unique_assisted_count: unique_count,
            counterparty_public_label,
            summary_line,
            issues_ledger_reward: false,
        });
    }

    echoes
}

fn match_crisis_context_tag(
    record: &AsyncReliefSettlementRecordV1,
    spatial_crises: &[CrisisInstanceV2],
    site_anchor_labels: &BTreeMap<String, String>,
) -> Option<String> {
    let site_anchor = site_anchor_labels
        .get(&record.site_id)
        .or_else(|| site_anchor_labels.get(&record.location_id))
        .map(String::as_str);

    let mut matches: Vec<&CrisisInstanceV2> = spatial_crises
        .iter()
        .filter(|crisis| {
            matches!(
                crisis.status,
                SpatialCrisisStatusV2::Active | SpatialCrisisStatusV2::Forecast
            ) && crisis.forecast_tick <= record.settled_at_tick
                && record.settled_at_tick <= crisis.active_until_tick
                && crisis_matches_site(crisis, record, site_anchor)
        })
        .collect();

    matches.sort_by(|a, b| {
        crisis_status_rank(b.status)
            .cmp(&crisis_status_rank(a.status))
            .then_with(|| b.severity.cmp(&a.severity))
            .then_with(|| a.crisis_id.cmp(&b.crisis_id))
    });

    matches.first().map(|crisis| crisis.kind.clone())
}

fn crisis_status_rank(status: SpatialCrisisStatusV2) -> u8 {
    match status {
        SpatialCrisisStatusV2::Active => 2,
        SpatialCrisisStatusV2::Forecast => 1,
        SpatialCrisisStatusV2::PendingForecast
        | SpatialCrisisStatusV2::Resolved
        | SpatialCrisisStatusV2::Expired => 0,
    }
}

fn crisis_matches_site(
    crisis: &CrisisInstanceV2,
    record: &AsyncReliefSettlementRecordV1,
    site_anchor: Option<&str>,
) -> bool {
    let canonical = crisis.anchor.canonical_label();
    if let Some(anchor_label) = site_anchor
        && canonical == anchor_label
    {
        return true;
    }
    if canonical == record.site_id || canonical == record.location_id {
        return true;
    }
    matches!(
        &crisis.anchor,
        SpatialCrisisAnchor::LogisticsEdge(edge_id)
            if edge_id == &record.site_id || edge_id == &record.location_id
    )
}

fn aggregate_positive_stacks(stacks: &[MaterialStack]) -> Vec<MaterialStack> {
    let mut totals: BTreeMap<String, i64> = BTreeMap::new();
    for stack in stacks {
        let kind = stack.kind.trim();
        if !kind.is_empty() && stack.amount > 0 {
            let entry = totals.entry(kind.to_string()).or_insert(0);
            *entry = entry.saturating_add(stack.amount);
        }
    }
    totals
        .into_iter()
        .map(|(kind, amount)| MaterialStack { kind, amount })
        .collect()
}

fn build_relief_summary_line(
    relief_kind: AsyncReliefKindV1,
    delivered_stacks: &[MaterialStack],
    crisis_context_tag: Option<&str>,
    unique_assisted_count: u32,
    counterparty_label: &LocalizedEchoTextV1,
) -> LocalizedEchoTextV1 {
    let items_zh = format_stacks(delivered_stacks, "、", "补给物资");
    let items_en = format_stacks(delivered_stacks, ", ", "resupply");
    let (service_zh, service_en) = match relief_kind {
        AsyncReliefKindV1::EscrowBeaconFulfilled => ("托管信标履约", "escrow beacon fulfilled"),
        AsyncReliefKindV1::MicroDepotResupplyServed => {
            ("微仓补给服务", "micro-depot resupply served")
        }
    };
    let (ctx_zh, ctx_en) = match crisis_context_tag {
        Some(tag) => (format!("在 {tag} 语境下"), format!(" under {tag} context")),
        None => (String::new(), String::new()),
    };
    LocalizedEchoTextV1::new(
        format!(
            "异步救援回响：{zh}{ctx_zh}完成{service_zh}（{items_zh}），累计独立协助 {unique_assisted_count} 个行动体。",
            zh = counterparty_label.zh_cn
        ),
        format!(
            "Async relief echo: {en} completed {service_en} ({items_en}){ctx_en}; cumulative unique units assisted: {unique_assisted_count}.",
            en = counterparty_label.en_us
        ),
    )
}

fn format_stacks(stacks: &[MaterialStack], sep: &str, empty_label: &str) -> String {
    if stacks.is_empty() {
        return empty_label.to_string();
    }
    stacks
        .iter()
        .map(|s| format!("{} x{}", s.kind, s.amount))
        .collect::<Vec<_>>()
        .join(sep)
}

/// Recursively strips private/disallowed keys from an `AsyncReliefEchoV1` JSON payload
/// so `/v1/game/*` and public `WorldFeed` consumers share identical privacy-safe fields.
pub fn sanitize_async_relief_echo_for_external_api(value: &serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut cleaned = serde_json::Map::new();
            for (key, val) in map {
                if ASYNC_RELIEF_ECHO_FORBIDDEN_KEYS
                    .iter()
                    .any(|forbidden| forbidden == key)
                {
                    continue;
                }
                cleaned.insert(
                    key.clone(),
                    sanitize_async_relief_echo_for_external_api(val),
                );
            }
            serde_json::Value::Object(cleaned)
        }
        serde_json::Value::Array(items) => serde_json::Value::Array(
            items
                .iter()
                .map(sanitize_async_relief_echo_for_external_api)
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Serialize an `AsyncReliefEchoV1` and pass it through `sanitize_async_relief_echo_for_external_api`.
pub fn serialize_async_relief_echo_sanitized(
    echo: &AsyncReliefEchoV1,
) -> Result<serde_json::Value, serde_json::Error> {
    let raw = serde_json::to_value(echo)?;
    Ok(sanitize_async_relief_echo_for_external_api(&raw))
}

#[cfg(test)]
#[path = "cliffhanger_and_relief_echo_tests.rs"]
mod tests;
