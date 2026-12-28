use oasis7_agent_api::spatial_beacon::SpatialCrisisStatusV2;
use oasis7_agent_api::standing_policy::{PolicyHardGuardrails, StandingPolicyV1};
use oasis7_runtime::DomainEvent;
use oasis7_world_gameplay_projection::outcome_dispatch::CounterfactualBaselineV1;
use oasis7_world_gameplay_projection::preflight_intent_echo::RiskPosturePresetV1;
use oasis7_world_state::{MaterialLedgerId, WorldState};
use std::collections::BTreeSet;

const CRISIS_AVOIDED_WEAR_PPM: u32 = 50_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CounterfactualOutcomeContext {
    pub risk_posture: RiskPosturePresetV1,
    pub durability_ppm_after: u32,
    pub durability_loss_ppm_actual: u32,
    pub output_container_full: bool,
    pub output_buffer_held: bool,
    pub output_container_used_units: Option<u64>,
    pub output_container_capacity_units: Option<u64>,
    pub electricity_transfer_or_build_threshold: Option<u64>,
    pub crisis_window_weathered: bool,
    pub unguarded_baseline: Option<CounterfactualBaselineV1>,
}

pub(super) fn infer_risk_posture(
    standing_policies: &[StandingPolicyV1],
    active_guardrails: PolicyHardGuardrails,
    default_guardrails: PolicyHardGuardrails,
) -> RiskPosturePresetV1 {
    if standing_policies.is_empty() {
        return RiskPosturePresetV1::Balanced;
    }
    if active_guardrails.electricity_floor < default_guardrails.electricity_floor
        || active_guardrails.min_durability_ppm < default_guardrails.min_durability_ppm
    {
        RiskPosturePresetV1::SprintToCap
    } else if active_guardrails.electricity_floor > default_guardrails.electricity_floor
        || active_guardrails.min_durability_ppm > default_guardrails.min_durability_ppm
    {
        RiskPosturePresetV1::HaltOnRisk
    } else {
        RiskPosturePresetV1::Balanced
    }
}

fn ledger_material_balance(state: &WorldState, ledger: &MaterialLedgerId, kind: &str) -> u64 {
    let map = if *ledger == MaterialLedgerId::World {
        state
            .material_ledgers
            .get(&MaterialLedgerId::World)
            .filter(|m| !m.is_empty())
            .unwrap_or(&state.materials)
    } else {
        let Some(m) = state.material_ledgers.get(ledger) else {
            return 0;
        };
        m
    };
    map.get(kind).copied().unwrap_or(0).max(0) as u64
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_counterfactual_outcome_context(
    runtime_state: &WorldState,
    agent_id: &str,
    electricity_after: u64,
    standing_policies: &[StandingPolicyV1],
    active_guardrails: PolicyHardGuardrails,
    default_guardrails: PolicyHardGuardrails,
    escalated: bool,
    retained_domain_events: &[(u64, DomainEvent)],
    subsurface_output_buffer_held: bool,
) -> CounterfactualOutcomeContext {
    let risk_posture = infer_risk_posture(standing_policies, active_guardrails, default_guardrails);

    let mut factory_ids: BTreeSet<String> = runtime_state
        .factories
        .iter()
        .filter(|(_, f)| f.builder_agent_id == agent_id)
        .map(|(id, _)| id.clone())
        .collect();
    for (_, event) in retained_domain_events {
        if let DomainEvent::RecipeCompleted {
            requester_agent_id,
            factory_id,
            ..
        } = event
            && requester_agent_id == agent_id
        {
            factory_ids.insert(factory_id.clone());
        }
    }

    let mut min_durability_ppm: Option<u32> = None;
    let mut output_container_full = false;
    let mut output_buffer_held = subsurface_output_buffer_held;
    let mut output_container_used_units: Option<u64> = None;
    let mut output_container_capacity_units: Option<u64> = None;
    let mut best_ratio: Option<(u128, u64, u64)> = None;
    let bp_registry = runtime_state.capability_backpressure_registry().ok();

    for fid in &factory_ids {
        let Some(factory) = runtime_state.factories.get(fid) else {
            continue;
        };
        let dur_ppm = factory.durability_ppm.clamp(0, 1_000_000) as u32;
        min_durability_ppm = Some(min_durability_ppm.map_or(dur_ppm, |cur| cur.min(dur_ppm)));

        if let Some(reg) = &bp_registry {
            if reg.buffer_held_outputs.values().any(|h| {
                h.factory_id == factory.factory_id || h.output_ledger == factory.output_ledger
            }) {
                output_buffer_held = true;
            }
            if let Some(spec) = reg.output_container_specs.get(&factory.factory_id) {
                for (kind, &cap) in &spec.per_kind_capacity {
                    if cap == 0 {
                        continue;
                    }
                    let used = ledger_material_balance(runtime_state, &factory.output_ledger, kind);
                    if used >= cap {
                        output_container_full = true;
                        output_container_used_units = Some(used);
                        output_container_capacity_units = Some(cap);
                    } else if !output_container_full && used > 0 {
                        let score = (used as u128).saturating_mul(10_000) / (cap as u128);
                        if best_ratio.is_none_or(|(best, _, _)| score > best) {
                            best_ratio = Some((score, used, cap));
                        }
                    }
                }
            }
        }
    }
    if !output_container_full && let Some((_, used, cap)) = best_ratio {
        output_container_used_units = Some(used);
        output_container_capacity_units = Some(cap);
    }

    let durability_ppm_after = min_durability_ppm.unwrap_or(active_guardrails.min_durability_ppm);
    let durability_loss_ppm_actual =
        min_durability_ppm.map_or(0, |d| 1_000_000u32.saturating_sub(d));

    let electricity_transfer_or_build_threshold = if risk_posture
        == RiskPosturePresetV1::SprintToCap
        && electricity_after < default_guardrails.electricity_floor
    {
        Some(default_guardrails.electricity_floor)
    } else {
        None
    };

    let now = runtime_state.time;
    let crisis_window_weathered = runtime_state.spatial_beacon_registry().is_ok_and(|reg| {
        reg.spatial_crises_v2
            .values()
            .any(|crisis| match crisis.status {
                SpatialCrisisStatusV2::Active => {
                    crisis.active_from_tick <= now && now <= crisis.active_until_tick
                }
                SpatialCrisisStatusV2::Resolved => {
                    crisis.active_from_tick <= now
                        && crisis
                            .resolved_at_tick
                            .is_none_or(|resolved_at| resolved_at >= crisis.active_from_tick)
                }
                SpatialCrisisStatusV2::PendingForecast
                | SpatialCrisisStatusV2::Forecast
                | SpatialCrisisStatusV2::Expired => false,
            })
    });

    let unguarded_baseline = if !standing_policies.is_empty()
        && (escalated || crisis_window_weathered || active_guardrails.electricity_floor > 0)
    {
        let baseline_electricity_after = if escalated || active_guardrails.electricity_floor > 0 {
            electricity_after.saturating_sub(active_guardrails.electricity_floor.max(1))
        } else {
            electricity_after
        };
        let baseline_durability_loss_ppm = if escalated || crisis_window_weathered {
            durability_loss_ppm_actual.saturating_add(CRISIS_AVOIDED_WEAR_PPM)
        } else {
            durability_loss_ppm_actual
        };
        Some(CounterfactualBaselineV1 {
            electricity_after: baseline_electricity_after,
            durability_loss_ppm: baseline_durability_loss_ppm,
            transit_loss_units: 0,
        })
    } else {
        None
    };

    CounterfactualOutcomeContext {
        risk_posture,
        durability_ppm_after,
        durability_loss_ppm_actual,
        output_container_full,
        output_buffer_held,
        output_container_used_units,
        output_container_capacity_units,
        electricity_transfer_or_build_threshold,
        crisis_window_weathered,
        unguarded_baseline,
    }
}
