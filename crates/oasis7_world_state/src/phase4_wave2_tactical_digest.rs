//! Audience-scoped Wave P4-2 `TacticalDigestV1` (`<= 8,192 B`) extractor over authoritative
//! `WorldState` before service observation projection drops private `module_states` (`#11109`).

use std::collections::BTreeMap;

use oasis7_agent_api::phase4_playability_escort::classify_power_runway_band;
use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    DoctrineCardStateV1, OperationalDoctrineKindV1, TacticalDigestV1, TacticalDilemmaPinV1,
    TacticalFleetStatusSummaryV1, TacticalReportTripletV1, TacticalWindowCountdownV1,
    enforce_tactical_digest_budget_v1,
};
use oasis7_agent_api::spatial_beacon::{
    CrisisRuleModifier, SpatialBeaconRegistryV1, SpatialCrisisStatusV2,
};
use oasis7_agent_api::world_action::ResourceKind;
use serde::{Deserialize, de::DeserializeOwned};

use crate::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR, PioneerWindowLifecycleV1,
};
use crate::merit_reputation_tracks::{
    M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR, MeritReputationLedgerV1,
};
use crate::state::WorldState;
use crate::veteran_doctrine_and_corridor::{
    M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC, VeteranDoctrineAndCorridorLedgerV1,
};

pub const WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1: &str = "phase4_wave2_tactical_digest";
const STORAGE_POWER_MODULE_ID: &str = "m1.power.storage";
const STORAGE_POWER_CAPACITY: i64 = 1_000;
const MILESTONE_PREVIEW_MIN_BPS: u32 = 7_000;
const MILESTONE_PREVIEW_MAX_BPS: u32 = 9_000;

#[derive(Debug, Clone)]
pub struct WorldStateTacticalDigestQueryV1<'a> {
    pub world_id: &'a str,
    pub subject_agent_id: Option<&'a str>,
    pub is_authorized_owner_or_executor: bool,
    pub since_tick: u64,
    pub idle_cost_per_tick: i64,
}

#[derive(Debug, Deserialize)]
struct StoragePowerStateView {
    #[serde(default)]
    agents: BTreeMap<String, StoragePowerAgentView>,
}

#[derive(Debug, Deserialize)]
struct StoragePowerAgentView {
    level: i64,
}

fn decode_module_blob<T: DeserializeOwned>(raw: &[u8]) -> Option<T> {
    serde_json::from_slice(raw).ok()
}

pub fn storm_countdowns_from_spatial_registry_v1(
    reg: Option<&SpatialBeaconRegistryV1>,
    now: u64,
) -> Vec<TacticalWindowCountdownV1> {
    let Some(reg) = reg else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for c in reg.spatial_crises_v2.values() {
        if c.modifier == CrisisRuleModifier::identity()
            || matches!(c.status, SpatialCrisisStatusV2::Resolved)
            || c.resolved_at_tick.is_some()
        {
            continue;
        }
        if now >= c.forecast_tick && now < c.active_from_tick {
            out.push(TacticalWindowCountdownV1 {
                kind: "storm_warning".into(),
                subject_id: c.crisis_id.clone(),
                remaining_ticks: c.active_from_tick - now,
            });
        } else if now >= c.active_from_tick && now < c.active_until_tick {
            out.push(TacticalWindowCountdownV1 {
                kind: "storm_warning".into(),
                subject_id: c.crisis_id.clone(),
                remaining_ticks: c.active_until_tick - now,
            });
        }
    }
    out
}

pub fn derive_power_runway_band_label_v1(power_level: i64, idle_cost_per_tick: i64) -> String {
    let clamped_level = power_level.max(0);
    let (survival_ticks, net_delta) = if idle_cost_per_tick > 0 {
        (
            u64::try_from(clamped_level / idle_cost_per_tick).ok(),
            -idle_cost_per_tick,
        )
    } else {
        (None, 0)
    };
    let band = classify_power_runway_band(survival_ticks, net_delta);
    format!("{band:?}").to_ascii_lowercase()
}

fn storage_power_level_from_world_state(state: &WorldState, agent_id: &str) -> Option<i64> {
    let mut keys: Vec<&str> = state
        .module_instances
        .iter()
        .filter(|(_, inst)| inst.active && inst.module_id == STORAGE_POWER_MODULE_ID)
        .map(|(id, _)| id.as_str())
        .collect();
    if keys.is_empty() && state.module_states.contains_key(STORAGE_POWER_MODULE_ID) {
        keys.push(STORAGE_POWER_MODULE_ID);
    }
    keys.sort_unstable();
    for key in keys {
        let Some(raw) = state.module_states.get(key) else {
            continue;
        };
        let parsed = serde_cbor::from_slice::<StoragePowerStateView>(raw)
            .ok()
            .or_else(|| serde_json::from_slice::<StoragePowerStateView>(raw).ok());
        if let Some(level) = parsed.and_then(|m| m.agents.get(agent_id).map(|a| a.level))
            && (0..=STORAGE_POWER_CAPACITY).contains(&level)
        {
            return Some(level);
        }
    }
    None
}

pub fn active_doctrine_role_tag_v1(
    dc: Option<&VeteranDoctrineAndCorridorLedgerV1>,
    subj: &str,
) -> String {
    dc.filter(|l| l.mode.is_active())
        .and_then(|l| l.agent_doctrines.get(subj))
        .and_then(|p| {
            p.cards.values().find(|c| {
                c.owner_generation == p.current_owner_generation
                    && c.state == DoctrineCardStateV1::Active
            })
        })
        .map_or_else(
            || "general_operator".into(),
            |c| format!("{:?}", c.doctrine_kind),
        )
}

pub fn project_tactical_digest_from_ledgers_v1(
    dc: Option<&VeteranDoctrineAndCorridorLedgerV1>,
    mr: Option<&MeritReputationLedgerV1>,
    fr: Option<&FrontierSurveyLedgerV1>,
    current_tick: u64,
    storm_countdowns: Vec<TacticalWindowCountdownV1>,
    fleet_status: Vec<TacticalFleetStatusSummaryV1>,
    query: &WorldStateTacticalDigestQueryV1<'_>,
) -> Option<TacticalDigestV1> {
    let dc_active = dc.filter(|l| l.mode.is_active());
    let mr_active = mr.filter(|l| l.mode.is_active());
    if dc_active.is_none() && mr_active.is_none() {
        return None;
    }

    let since_tick = query.since_tick.min(current_tick);
    if !query.is_authorized_owner_or_executor {
        let mut public_storms: Vec<TacticalWindowCountdownV1> = storm_countdowns
            .into_iter()
            .filter(|c| c.remaining_ticks > 0 && c.kind == "storm_warning")
            .collect();
        public_storms.sort_by(|a, b| {
            a.remaining_ticks
                .cmp(&b.remaining_ticks)
                .then_with(|| a.subject_id.cmp(&b.subject_id))
        });
        let mut digest = TacticalDigestV1 {
            world_id: query.world_id.to_string(),
            source_cut_tick: current_tick,
            since_tick,
            prior_outcome_unknown_count: 0,
            recent_triplets: Vec::new(),
            pinned_dilemmas: Vec::new(),
            fleet_status: Vec::new(),
            active_countdowns: public_storms,
            next_milestone_preview: None,
            truncated: false,
        };
        enforce_tactical_digest_budget_v1(&mut digest).ok()?;
        return Some(digest);
    }

    let mut triplets = Vec::new();
    let mut dilemmas = Vec::new();
    let mut countdowns = storm_countdowns;
    let mut milestones: Vec<(u32, String)> = Vec::new();
    let mut unknown_count: u32 = 0;

    if let Some(subj) = query.subject_agent_id {
        if let Some(dc_led) = dc_active {
            if let Some(prof) = dc_led.agent_doctrines.get(subj) {
                unknown_count = prof.frozen_pending_requests_requiring_reconfirm.len() as u32;
                for req_id in prof
                    .frozen_pending_requests_requiring_reconfirm
                    .iter()
                    .take(2)
                {
                    dilemmas.push(TacticalDilemmaPinV1 {
                        dilemma_id: format!("doctrine_reconfirm:{req_id}"),
                        headline: format!(
                            "Reconfirm pending request `{req_id}` after doctrine shift"
                        ),
                        deadline_tick: None,
                    });
                }
                for kind in [
                    OperationalDoctrineKindV1::StormHardenedHauler,
                    OperationalDoctrineKindV1::FrugalSmelterVeteran,
                    OperationalDoctrineKindV1::FrontierScoutInstinct,
                    OperationalDoctrineKindV1::CorridorRelayAnchor,
                ] {
                    let already_unlocked = prof.cards.values().any(|c| {
                        c.owner_generation == prof.current_owner_generation
                            && c.doctrine_kind == kind
                            && c.state != DoctrineCardStateV1::Retired
                    });
                    if !already_unlocked {
                        let have = prof
                            .milestone_receipt_pool
                            .get(&kind)
                            .map_or(0, |s| s.len() as u32);
                        let req = kind.required_milestone_receipts() as u32;
                        if req > 0 && have > 0 && have < req {
                            let bps = (have * 10_000) / req;
                            if (MILESTONE_PREVIEW_MIN_BPS..=MILESTONE_PREVIEW_MAX_BPS)
                                .contains(&bps)
                            {
                                milestones.push((bps, format!("{kind:?} ({have}/{req})")));
                            }
                        }
                    }
                }
            }

            for (_, del) in dc_led.corridor_delivery_receipts.values() {
                if del.delivered_at_tick >= since_tick
                    && del.delivered_at_tick <= current_tick
                    && let Some(cor) = dc_led.corridors.get(&del.corridor_id)
                    && (cor.template.provider_principal_id == subj
                        || cor.template.receiver_principal_id == subj)
                {
                    triplets.push(TacticalReportTripletV1 {
                        receipt_id: del.request_id.clone(),
                        settled_at_tick: del.delivered_at_tick,
                        action_label: format!(
                            "corridor:{}:cp{}",
                            del.corridor_id, del.checkpoint_index
                        ),
                        outcome_label: format!("delivered[{}, {})", del.unit_start, del.unit_end),
                        impact_label: format!("+{} Data", del.paid_to_provider_data),
                    });
                }
            }
            for (req_id, tail) in dc_led.corridor_tail_receipts.values() {
                if tail.settled_at_tick >= since_tick
                    && tail.settled_at_tick <= current_tick
                    && let Some(cor) = dc_led.corridors.get(&tail.corridor_id)
                    && (cor.template.provider_principal_id == subj
                        || cor.template.receiver_principal_id == subj)
                {
                    triplets.push(TacticalReportTripletV1 {
                        receipt_id: req_id.clone(),
                        settled_at_tick: tail.settled_at_tick,
                        action_label: format!(
                            "corridor_tail:{}:cp{}",
                            tail.corridor_id, tail.checkpoint_index
                        ),
                        outcome_label: format!("{:?}", tail.disposition),
                        impact_label: format!(
                            "refund={} comp={}",
                            tail.refunded_to_receiver_price_data,
                            tail.compensated_to_receiver_collateral_data
                        ),
                    });
                }
            }
            for cor in dc_led.corridors.values() {
                if cor.template.provider_principal_id == subj
                    || cor.template.receiver_principal_id == subj
                {
                    for cp in &cor.checkpoints {
                        let close = cp
                            .spec
                            .due_at_tick
                            .saturating_add(cor.template.grace_ticks_q);
                        if !cp.tail_closed && close > current_tick {
                            countdowns.push(TacticalWindowCountdownV1 {
                                kind: "corridor_checkpoint".into(),
                                subject_id: format!(
                                    "{}:cp{}",
                                    cor.template.corridor_id, cp.spec.checkpoint_index
                                ),
                                remaining_ticks: close - current_tick,
                            });
                        }
                    }
                }
            }
        }

        if let Some(fr_led) = fr.filter(|l| l.mode.is_active()) {
            for rec in fr_led.pioneer_windows.values() {
                if rec.lifecycle == PioneerWindowLifecycleV1::Active
                    && rec.window.holder_owner_id == subj
                    && rec.window.expires_at_tick > current_tick
                {
                    countdowns.push(TacticalWindowCountdownV1 {
                        kind: "pioneer_window".into(),
                        subject_id: rec.window.window_id.clone(),
                        remaining_ticks: rec.window.expires_at_tick - current_tick,
                    });
                }
            }
        }
    }

    triplets.sort_by(|a, b| {
        b.settled_at_tick
            .cmp(&a.settled_at_tick)
            .then_with(|| a.receipt_id.cmp(&b.receipt_id))
    });
    countdowns.retain(|c| c.remaining_ticks > 0);
    countdowns.sort_by(|a, b| {
        a.remaining_ticks
            .cmp(&b.remaining_ticks)
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.subject_id.cmp(&b.subject_id))
    });
    let preview = milestones
        .into_iter()
        .max_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)))
        .map(|(bps, label)| format!("{}%: {label}", bps / 100));

    let mut digest = TacticalDigestV1 {
        world_id: query.world_id.to_string(),
        source_cut_tick: current_tick,
        since_tick,
        prior_outcome_unknown_count: unknown_count,
        recent_triplets: triplets,
        pinned_dilemmas: dilemmas,
        fleet_status,
        active_countdowns: countdowns,
        next_milestone_preview: preview,
        truncated: false,
    };
    enforce_tactical_digest_budget_v1(&mut digest).ok()?;
    Some(digest)
}

pub fn project_tactical_digest_from_world_state_v1(
    state: &WorldState,
    query: &WorldStateTacticalDigestQueryV1<'_>,
) -> Option<TacticalDigestV1> {
    let dc = state
        .module_states
        .get(KEY_DC)
        .and_then(|b| decode_module_blob::<VeteranDoctrineAndCorridorLedgerV1>(b));
    let mr = state
        .module_states
        .get(KEY_MR)
        .and_then(|b| decode_module_blob::<MeritReputationLedgerV1>(b));
    if !dc.as_ref().is_some_and(|l| l.mode.is_active())
        && !mr.as_ref().is_some_and(|l| l.mode.is_active())
    {
        return None;
    }
    let fr = state
        .module_states
        .get(KEY_FR)
        .and_then(|b| decode_module_blob::<FrontierSurveyLedgerV1>(b));
    let spatial_reg = state
        .has_spatial_beacon_registry()
        .then(|| state.spatial_beacon_registry().ok())
        .flatten();
    let storms = storm_countdowns_from_spatial_registry_v1(spatial_reg.as_ref(), state.time);

    let mut fleet = Vec::new();
    if let Some(subj) = query.subject_agent_id
        && let Some(ag) = state.agents.get(subj)
    {
        let power_level = storage_power_level_from_world_state(state, subj)
            .unwrap_or_else(|| ag.state.resources.get(ResourceKind::Electricity));
        fleet.push(TacticalFleetStatusSummaryV1 {
            agent_id: subj.to_string(),
            role_tag: active_doctrine_role_tag_v1(dc.as_ref(), subj),
            durability_band: "healthy".into(),
            power_runway_band: derive_power_runway_band_label_v1(
                power_level,
                query.idle_cost_per_tick,
            ),
        });
    }

    project_tactical_digest_from_ledgers_v1(
        dc.as_ref(),
        mr.as_ref(),
        fr.as_ref(),
        state.time,
        storms,
        fleet,
        query,
    )
}
