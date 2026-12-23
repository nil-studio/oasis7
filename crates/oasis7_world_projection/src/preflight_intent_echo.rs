//! Pure read-only `PreFlightIntentEchoV1` derivation for lossy indirect command previews.
//!
//! Computes deterministic bilingual (`zh-CN` / `en-US`) 3-line intent echoes, risk-posture
//! guardrail presets, inline micro-control translation hints, and stale-revision readiness
//! metadata without mutating `WorldState`, appending journal entries, or reserving grants.

use crate::dilemma_inbox::resolve_live_owner_id;
use oasis7_agent_api::standing_policy::{
    PolicyHardGuardrails, StandingPolicyStopConditionV1, StandingPolicyStopKindV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_agent_api::world_quote::AgentDelegationAuthorizationV1;
use oasis7_world_state::WorldState;
use serde::{Deserialize, Serialize};

pub const HALT_MIN_DURABILITY_PPM: u32 = 500_000;
pub const BALANCED_MIN_DURABILITY_PPM: u32 = 200_000;
pub const SPRINT_MIN_DURABILITY_PPM: u32 = 50_000;

pub const HALT_MAX_BATCH_CAP: u32 = 2;
pub const BALANCED_MAX_BATCH_CAP: u32 = 4;
pub const SPRINT_MAX_BATCH_DEFAULT: u32 = 16;

pub const HALT_MAX_TRANSIT_LOSS_BPS: u32 = 0;
pub const BALANCED_MAX_TRANSIT_LOSS_BPS: u32 = 500;
pub const SPRINT_MAX_TRANSIT_LOSS_BPS: u32 = 1_500;

pub const HALT_MIN_ELECTRICITY_RESERVE: u64 = 10;

/// Encounter-risk default disposition selectable in the pre-flight echo card.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RiskPosturePresetV1 {
    HaltOnRisk,
    #[default]
    Balanced,
    SprintToCap,
}

impl RiskPosturePresetV1 {
    pub fn code(self) -> &'static str {
        match self {
            Self::HaltOnRisk => "halt_on_risk",
            Self::Balanced => "balanced",
            Self::SprintToCap => "sprint_to_cap",
        }
    }

    pub fn label(self) -> LocalizedEchoTextV1 {
        match self {
            Self::HaltOnRisk => LocalizedEchoTextV1::new("保守保底", "Halt on Risk"),
            Self::Balanced => LocalizedEchoTextV1::new("平衡推进", "Balanced"),
            Self::SprintToCap => LocalizedEchoTextV1::new("激进冲刺", "Sprint to Cap"),
        }
    }
}

/// Supported locale selector for controlled pre-flight echo strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum EchoLocaleV1 {
    #[default]
    ZhCn,
    EnUs,
}

/// Deterministic bilingual controlled copy without non-deterministic LLM prose.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedEchoTextV1 {
    pub zh_cn: String,
    pub en_us: String,
}

impl LocalizedEchoTextV1 {
    pub fn new(zh_cn: impl Into<String>, en_us: impl Into<String>) -> Self {
        Self {
            zh_cn: zh_cn.into(),
            en_us: en_us.into(),
        }
    }

    pub fn for_locale(&self, locale: EchoLocaleV1) -> &str {
        match locale {
            EchoLocaleV1::ZhCn => &self.zh_cn,
            EchoLocaleV1::EnUs => &self.en_us,
        }
    }
}

/// Inline translation hint when raw draft text requests unexposed micro-control verbs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FineGrainActionTranslationHintV1 {
    pub matched_phrase: String,
    pub supported_agency_class: String,
    pub explanation: LocalizedEchoTextV1,
}

/// Summarized hard guardrail ceiling plus optional delegation grant and stop cap bounds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardGuardrailCeilingEchoV1 {
    pub electricity_floor: u64,
    pub max_batch_per_job: u32,
    pub max_transit_loss_bps: u32,
    pub min_durability_ppm: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_grant_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_remaining_units: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_valid_until_tick: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_condition_cap: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_condition_summary: Option<LocalizedEchoTextV1>,
}

/// Explicit submission lifecycle boundary ensuring `draft != submitted != applied`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionPhaseV1 {
    #[default]
    DraftPreviewOnly,
}

/// Read-only readiness marker attached to every pre-flight echo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionReadinessStateV1 {
    pub phase: SubmissionPhaseV1,
    pub mutates_world_state: bool,
    pub reserves_inventory_or_grant: bool,
    pub requires_fresh_commit_revalidation: bool,
    pub evaluated_at_world_revision: u64,
    pub stale_if_world_revision_past: u64,
}

impl SubmissionReadinessStateV1 {
    pub fn draft_preview(evaluated_at_world_revision: u64) -> Self {
        Self {
            phase: SubmissionPhaseV1::DraftPreviewOnly,
            mutates_world_state: false,
            reserves_inventory_or_grant: false,
            requires_fresh_commit_revalidation: true,
            evaluated_at_world_revision,
            stale_if_world_revision_past: evaluated_at_world_revision,
        }
    }

    pub fn is_stale_for_revision(&self, live_world_revision: u64) -> bool {
        live_world_revision > self.stale_if_world_revision_past
    }
}

/// Three-line read-only pre-flight intent echo derived deterministically from a snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreFlightIntentEchoV1 {
    pub evaluated_at_world_revision: u64,
    pub stale_if_world_revision_past: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controlled_agent_id: Option<String>,
    pub caller_is_authorized_owner: bool,
    pub risk_posture: RiskPosturePresetV1,
    pub resolved_guardrails: PolicyHardGuardrails,
    pub guardrail_ceiling: HardGuardrailCeilingEchoV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fine_grain_action_translation: Option<FineGrainActionTranslationHintV1>,
    pub primary_goal_line: LocalizedEchoTextV1,
    pub guardrail_ceiling_line: LocalizedEchoTextV1,
    pub posture_disposition_line: LocalizedEchoTextV1,
    pub readiness: SubmissionReadinessStateV1,
}

impl PreFlightIntentEchoV1 {
    pub fn is_stale_for_revision(&self, live_world_revision: u64) -> bool {
        live_world_revision > self.stale_if_world_revision_past
    }
}

/// Input parameters for pure `derive_preflight_intent_echo` evaluation.
#[derive(Debug, Clone)]
pub struct PreFlightIntentEchoInputV1<'a> {
    pub state: &'a WorldState,
    pub evaluated_at_world_revision: u64,
    pub authoritative_live_owner_id: Option<Option<&'a str>>,
    pub caller_owner_id: Option<&'a str>,
    pub controlled_agent_id: Option<&'a str>,
    pub raw_goal_text: Option<&'a str>,
    pub target_action_hint: Option<&'a str>,
    pub base_guardrails: PolicyHardGuardrails,
    pub risk_posture: RiskPosturePresetV1,
    pub stop_condition: Option<&'a StandingPolicyStopConditionV1>,
    pub delegation_authorization: Option<&'a AgentDelegationAuthorizationV1>,
}

/// Deterministically map a base guardrail set under the chosen `RiskPosturePresetV1`.
///
/// Pure function: never mutates caller state and always returns valid bounded guardrails.
pub fn apply_risk_posture_to_guardrails(
    base: PolicyHardGuardrails,
    posture: RiskPosturePresetV1,
    available_electricity: u64,
    stop_cap: Option<u64>,
) -> PolicyHardGuardrails {
    let stop_cap_u32 = stop_cap
        .filter(|cap| *cap > 0)
        .map(|cap| u32::try_from(cap.min(u64::from(u32::MAX))).unwrap_or(u32::MAX));
    match posture {
        RiskPosturePresetV1::HaltOnRisk => {
            let reserve_floor = available_electricity.saturating_mul(30) / 100;
            PolicyHardGuardrails {
                electricity_floor: base
                    .electricity_floor
                    .max(reserve_floor)
                    .max(HALT_MIN_ELECTRICITY_RESERVE),
                max_batch_per_job: base.max_batch_per_job.min(HALT_MAX_BATCH_CAP).max(1),
                max_transit_loss_bps: base.max_transit_loss_bps.min(HALT_MAX_TRANSIT_LOSS_BPS),
                min_durability_ppm: base
                    .min_durability_ppm
                    .max(HALT_MIN_DURABILITY_PPM)
                    .min(1_000_000),
            }
        }
        RiskPosturePresetV1::Balanced => {
            let reserve_floor = available_electricity.saturating_mul(15) / 100;
            PolicyHardGuardrails {
                electricity_floor: base.electricity_floor.max(reserve_floor),
                max_batch_per_job: base.max_batch_per_job.min(BALANCED_MAX_BATCH_CAP).max(1),
                max_transit_loss_bps: base.max_transit_loss_bps.min(BALANCED_MAX_TRANSIT_LOSS_BPS),
                min_durability_ppm: base
                    .min_durability_ppm
                    .max(BALANCED_MIN_DURABILITY_PPM)
                    .min(1_000_000),
            }
        }
        RiskPosturePresetV1::SprintToCap => {
            let sprint_floor = base
                .electricity_floor
                .min(available_electricity.saturating_mul(5) / 100);
            let max_batch_per_job = match stop_cap_u32 {
                Some(cap) => base
                    .max_batch_per_job
                    .max(SPRINT_MAX_BATCH_DEFAULT.min(cap))
                    .min(cap)
                    .max(1),
                None => base.max_batch_per_job.max(SPRINT_MAX_BATCH_DEFAULT).max(1),
            };
            PolicyHardGuardrails {
                electricity_floor: sprint_floor,
                max_batch_per_job,
                max_transit_loss_bps: base.max_transit_loss_bps.min(SPRINT_MAX_TRANSIT_LOSS_BPS),
                min_durability_ppm: base
                    .min_durability_ppm
                    .min(SPRINT_MIN_DURABILITY_PPM)
                    .max(1),
            }
        }
    }
}

/// Detect unexposed micro-control verbs and translate them inline to a bounded agency class.
pub fn detect_fine_grain_action_translation(
    raw_goal_text: &str,
) -> Option<FineGrainActionTranslationHintV1> {
    let trimmed = raw_goal_text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    let matched_phrase = [
        "走到坐标",
        "坐标",
        "走过去",
        "一步步",
        "手动移动",
        "手动搬",
        "路径点",
        "槽位",
        "跳过配方",
        "step by step",
        "per-tick",
        "waypoint",
        "coordinate",
        "poke slot",
        "container slot",
        "direct inventory",
        "bypass recipe",
        "walk to",
        "move to (",
        "goto (",
    ]
    .into_iter()
    .find(|needle| trimmed.contains(needle) || lower.contains(needle))?;

    let supported_agency_class = infer_supported_agency_class(trimmed, &lower);
    let explanation = LocalizedEchoTextV1::new(
        format!(
            "已将细粒度指令「{matched_phrase}」折算为受支持的间接目标类型 `{supported_agency_class}`。"
        ),
        format!(
            "Translated fine-grain instruction \"{matched_phrase}\" into supported agency class `{supported_agency_class}`."
        ),
    );
    Some(FineGrainActionTranslationHintV1 {
        matched_phrase: matched_phrase.to_string(),
        supported_agency_class: supported_agency_class.to_string(),
        explanation,
    })
}

fn contains_ascii_term(lower: &str, term: &str) -> bool {
    let bytes = lower.as_bytes();
    let tlen = term.len();
    let mut start = 0;
    while let Some(rel) = lower[start..].find(term) {
        let pos = start + rel;
        let end = pos + tlen;
        let before_ok = pos == 0 || !bytes[pos - 1].is_ascii_alphanumeric();
        let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric();
        if before_ok && after_ok {
            return true;
        }
        start = pos + 1;
    }
    false
}

fn infer_supported_agency_class(text: &str, lower: &str) -> &'static str {
    if text.contains("铁锭")
        || text.contains("冶炼")
        || contains_ascii_term(lower, "iron_ingot")
        || contains_ascii_term(lower, "iron ingot")
        || contains_ascii_term(lower, "smelt")
        || contains_ascii_term(lower, "refine")
    {
        "refine_iron_ingot"
    } else if text.contains("铁矿")
        || text.contains("采矿")
        || text.contains("挖矿")
        || contains_ascii_term(lower, "ore")
        || contains_ascii_term(lower, "mine")
    {
        "mine_ore"
    } else if text.contains("电厂")
        || text.contains("发电")
        || contains_ascii_term(lower, "power_plant")
        || contains_ascii_term(lower, "power plant")
        || contains_ascii_term(lower, "electricity")
    {
        "build_power_plant"
    } else if text.contains("矿渣")
        || text.contains("炉渣")
        || text.contains("副产")
        || contains_ascii_term(lower, "slag")
        || contains_ascii_term(lower, "byproduct")
    {
        "clear_byproduct"
    } else {
        "standing_delegation"
    }
}

/// Pure read-only derivation of `PreFlightIntentEchoV1` from a snapshot and candidate parameters.
pub fn derive_preflight_intent_echo(
    input: &PreFlightIntentEchoInputV1<'_>,
) -> PreFlightIntentEchoV1 {
    let controlled_agent_id = input
        .controlled_agent_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_string);
    let caller_is_authorized_owner = match (controlled_agent_id.as_deref(), input.caller_owner_id) {
        (Some(agent_id), Some(caller)) if !caller.is_empty() => {
            resolve_live_owner_id(input.state, agent_id, input.authoritative_live_owner_id)
                .is_some_and(|live_owner| live_owner == caller)
        }
        _ => false,
    };

    let available_electricity = controlled_agent_id
        .as_deref()
        .and_then(|aid| input.state.agents.get(aid))
        .map(|cell| cell.state.resources.get(ResourceKind::Electricity))
        .map(|qty| u64::try_from(qty.max(0)).unwrap_or(0))
        .unwrap_or(0);

    let stop_cap = input.stop_condition.map(|sc| sc.cap);
    let resolved_guardrails = apply_risk_posture_to_guardrails(
        input.base_guardrails,
        input.risk_posture,
        available_electricity,
        stop_cap,
    );

    let fine_grain_action_translation = input
        .raw_goal_text
        .and_then(detect_fine_grain_action_translation);

    let stop_condition_summary = input.stop_condition.map(format_stop_condition_summary);

    let guardrail_ceiling = HardGuardrailCeilingEchoV1 {
        electricity_floor: resolved_guardrails.electricity_floor,
        max_batch_per_job: resolved_guardrails.max_batch_per_job,
        max_transit_loss_bps: resolved_guardrails.max_transit_loss_bps,
        min_durability_ppm: resolved_guardrails.min_durability_ppm,
        bound_grant_id: input
            .delegation_authorization
            .map(|auth| auth.grant.grant_id.clone()),
        grant_remaining_units: input
            .delegation_authorization
            .map(|auth| auth.remaining_units),
        grant_valid_until_tick: input
            .delegation_authorization
            .map(|auth| auth.grant.valid_until_tick),
        stop_condition_cap: stop_cap,
        stop_condition_summary: stop_condition_summary.clone(),
    };

    let primary_goal_line = build_primary_goal_line(
        input.raw_goal_text,
        input.target_action_hint,
        fine_grain_action_translation.as_ref(),
    );
    let guardrail_ceiling_line = build_guardrail_ceiling_line(&guardrail_ceiling);
    let posture_disposition_line = build_posture_disposition_line(input.risk_posture);
    let readiness = SubmissionReadinessStateV1::draft_preview(input.evaluated_at_world_revision);

    PreFlightIntentEchoV1 {
        evaluated_at_world_revision: input.evaluated_at_world_revision,
        stale_if_world_revision_past: input.evaluated_at_world_revision,
        controlled_agent_id,
        caller_is_authorized_owner,
        risk_posture: input.risk_posture,
        resolved_guardrails,
        guardrail_ceiling,
        fine_grain_action_translation,
        primary_goal_line,
        guardrail_ceiling_line,
        posture_disposition_line,
        readiness,
    }
}

fn build_primary_goal_line(
    raw_goal_text: Option<&str>,
    target_action_hint: Option<&str>,
    translation: Option<&FineGrainActionTranslationHintV1>,
) -> LocalizedEchoTextV1 {
    if let Some(hint) = translation {
        return LocalizedEchoTextV1::new(
            format!(
                "目标：{}（已内联折算为 `{}`）",
                raw_goal_text.unwrap_or("").trim(),
                hint.supported_agency_class
            ),
            format!(
                "Goal: {} (translated inline to `{}`)",
                raw_goal_text.unwrap_or("").trim(),
                hint.supported_agency_class
            ),
        );
    }
    let goal = target_action_hint
        .or(raw_goal_text)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("standing_delegation");
    LocalizedEchoTextV1::new(format!("目标：{goal}"), format!("Goal: {goal}"))
}

fn format_stop_condition_summary(sc: &StandingPolicyStopConditionV1) -> LocalizedEchoTextV1 {
    let mat = sc
        .target_material_kind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match (sc.kind, mat) {
        (StandingPolicyStopKindV1::CumulativeOutputUnits, Some(material)) => {
            LocalizedEchoTextV1::new(
                format!("封顶 {} 单位 {}", sc.cap, material),
                format!("Cap {} {} units", sc.cap, material),
            )
        }
        (StandingPolicyStopKindV1::CumulativeOutputUnits, None) => LocalizedEchoTextV1::new(
            format!("累计产出 {} 单位", sc.cap),
            format!("Cap {} output units", sc.cap),
        ),
        (StandingPolicyStopKindV1::CompletedCycles, Some(material)) => LocalizedEchoTextV1::new(
            format!("封顶 {} 批次周期（目标 {}）", sc.cap, material),
            format!("Cap {} cycles (scope: {})", sc.cap, material),
        ),
        (StandingPolicyStopKindV1::CompletedCycles, None) => LocalizedEchoTextV1::new(
            format!("封顶 {} 批次周期", sc.cap),
            format!("Cap {} cycles", sc.cap),
        ),
    }
}

fn build_guardrail_ceiling_line(ceiling: &HardGuardrailCeilingEchoV1) -> LocalizedEchoTextV1 {
    let grant_zh = match (
        ceiling.grant_remaining_units,
        ceiling.grant_valid_until_tick,
    ) {
        (Some(rem), Some(until)) => format!("，授权剩余 {rem}（截止 tick {until}）"),
        _ => String::new(),
    };
    let grant_en = match (
        ceiling.grant_remaining_units,
        ceiling.grant_valid_until_tick,
    ) {
        (Some(rem), Some(until)) => format!(", grant remaining {rem} (until tick {until})"),
        _ => String::new(),
    };
    let cap_zh = if let Some(summary) = &ceiling.stop_condition_summary {
        format!("，{}", summary.zh_cn)
    } else {
        ceiling
            .stop_condition_cap
            .map(|cap| format!("，止盈封顶 {cap}"))
            .unwrap_or_default()
    };
    let cap_en = if let Some(summary) = &ceiling.stop_condition_summary {
        format!(", {}", summary.en_us)
    } else {
        ceiling
            .stop_condition_cap
            .map(|cap| format!(", stop cap {cap}"))
            .unwrap_or_default()
    };

    LocalizedEchoTextV1::new(
        format!(
            "边界：保留电量 >= {}，单批 <= {}，最大损耗 <= {} bps，最低耐久 >= {} ppm{}{}",
            ceiling.electricity_floor,
            ceiling.max_batch_per_job,
            ceiling.max_transit_loss_bps,
            ceiling.min_durability_ppm,
            grant_zh,
            cap_zh
        ),
        format!(
            "Ceiling: electricity >= {}, max batch <= {}, max loss <= {} bps, min durability >= {} ppm{}{}",
            ceiling.electricity_floor,
            ceiling.max_batch_per_job,
            ceiling.max_transit_loss_bps,
            ceiling.min_durability_ppm,
            grant_en,
            cap_en
        ),
    )
}

fn build_posture_disposition_line(posture: RiskPosturePresetV1) -> LocalizedEchoTextV1 {
    match posture {
        RiskPosturePresetV1::HaltOnRisk => LocalizedEchoTextV1::new(
            "倾向：保守保底 — 遇电量、损耗或耐久触线立即停机请示，优先保住底线资源。",
            "Posture: Halt on Risk — stops and escalates on electricity, loss, or durability threshold to preserve reserves.",
        ),
        RiskPosturePresetV1::Balanced => LocalizedEchoTextV1::new(
            "倾向：平衡推进 — 在小中批量与安全余量间折中，异常触护栏时停机待确认。",
            "Posture: Balanced — balances moderate batch throughput with safety reserves and halts on guardrail trips.",
        ),
        RiskPosturePresetV1::SprintToCap => LocalizedEchoTextV1::new(
            "倾向：激进冲刺 — 满载推进至封顶上限；注意可能压低备用电量并增加副产容器回压风险。",
            "Posture: Sprint to Cap — pushes full-batch throughput up to cap; warns of electricity drawdown and byproduct container backpressure.",
        ),
    }
}

#[cfg(test)]
#[path = "preflight_intent_echo_tests.rs"]
mod tests;
