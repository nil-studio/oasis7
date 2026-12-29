//! Replay-deterministic `WorldState` -> `<= 8,192 B` `TacticalDigestV1` projection (`#11109`).

use std::collections::{BTreeMap, BTreeSet};

use oasis7_agent_api::dilemma_projection::{DilemmaInboxView, DilemmaPriorityClassV1 as Prio};
use oasis7_agent_api::phase4_playability_escort::classify_power_runway_band;
use oasis7_agent_api::phase4_veteran_corridor_reputation::{
    DoctrineCardStateV1, MAX_TACTICAL_DILEMMA_PINS, OperationalDoctrineKindV1 as DocKind,
    TacticalDigestV1, TacticalDilemmaPinV1, TacticalFleetStatusSummaryV1, TacticalReportTripletV1,
    TacticalWindowCountdownV1, enforce_tactical_digest_budget_v1,
};
use oasis7_agent_api::spatial_beacon::{
    CrisisRuleModifier, SpatialBeaconRegistryV1, SpatialCrisisStatusV2,
};
use oasis7_agent_api::standing_policy::{
    StandingPolicyEscalationTriggerKindV1 as Trig, StandingPolicyRequestDispositionV1 as ReqDisp,
    StandingPolicyStatusV1 as PolStatus, StandingPolicyV1,
};
use oasis7_agent_api::world_action::ResourceKind;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::frontier_survey_ledger::{
    FrontierSurveyLedgerV1, M4_PHASE4_FRONTIER_SURVEY_STATE_KEY as KEY_FR, PioneerWindowLifecycleV1,
};
use crate::merit_reputation_tracks::{
    M4_PHASE4_MERIT_REPUTATION_STATE_KEY as KEY_MR, MeritReputationLedgerV1,
};
use crate::state::{FactoryProductionStatus, WorldState};
use crate::veteran_doctrine_and_corridor::{
    M4_PHASE4_DOCTRINE_CORRIDOR_STATE_KEY as KEY_DC, VeteranDoctrineAndCorridorLedgerV1,
};

pub const WORLD_RULE_STATUS_TACTICAL_DIGEST_KEY_V1: &str = "phase4_wave2_tactical_digest";
pub const M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY: &str = "m4.phase4_corridor_credited_ticks.v1";
const STORAGE_POWER_MODULE_ID: &str = "m1.power.storage";
const STORAGE_POWER_CAPACITY: i64 = 1_000;
const PREVIEW_RANGE_BPS: std::ops::RangeInclusive<u32> = 7_000..=9_000;
const CRIT_DURABILITY_PPM: i64 = 200_000;

pub type PinCand = (Prio, u64, TacticalDilemmaPinV1);

#[derive(Debug, Clone)]
pub struct WorldStateTacticalDigestQueryV1<'a> {
    pub world_id: &'a str,
    pub subject_agent_id: Option<&'a str>,
    pub authoritative_owner_id: Option<Option<&'a str>>,
    pub is_authorized_owner_or_executor: bool,
    pub since_tick: u64,
    pub idle_cost_per_tick: i64,
    pub standing_policies: &'a [StandingPolicyV1],
    pub dilemma_inbox: Option<&'a DilemmaInboxView>,
}

fn dec<T: DeserializeOwned>(raw: &[u8]) -> Option<T> {
    serde_json::from_slice(raw).ok()
}

fn mk_pin(dilemma_id: String, headline: String) -> TacticalDilemmaPinV1 {
    TacticalDilemmaPinV1 {
        dilemma_id,
        headline,
        deadline_tick: None,
    }
}

fn mk_cd(kind: &str, subject_id: String, remaining_ticks: u64) -> TacticalWindowCountdownV1 {
    TacticalWindowCountdownV1 {
        kind: kind.into(),
        subject_id,
        remaining_ticks,
    }
}

fn storm_countdowns(
    reg: Option<&SpatialBeaconRegistryV1>,
    now: u64,
) -> Vec<TacticalWindowCountdownV1> {
    let Some(reg) = reg else { return Vec::new() };
    reg.spatial_crises_v2
        .values()
        .filter(|c| {
            c.modifier != CrisisRuleModifier::identity()
                && !matches!(c.status, SpatialCrisisStatusV2::Resolved)
                && c.resolved_at_tick.is_none()
        })
        .filter_map(|c| {
            let rem = if now >= c.forecast_tick && now < c.active_from_tick {
                c.active_from_tick - now
            } else if now >= c.active_from_tick && now < c.active_until_tick {
                c.active_until_tick - now
            } else {
                return None;
            };
            Some(mk_cd("storm_warning", c.crisis_id.clone(), rem))
        })
        .collect()
}

fn runway_band(power: i64, idle: i64) -> String {
    let (s, d) = if idle > 0 {
        (u64::try_from(power.max(0) / idle).ok(), -idle)
    } else {
        (None, 0)
    };
    serde_json::to_string(&classify_power_runway_band(s, d))
        .unwrap_or_default()
        .trim_matches('"')
        .into()
}

fn storage_power_level(state: &WorldState, agent_id: &str) -> Option<i64> {
    let mut keys: Vec<&str> = state
        .module_instances
        .iter()
        .filter(|(_, i)| i.active && i.module_id == STORAGE_POWER_MODULE_ID)
        .map(|(k, _)| k.as_str())
        .collect();
    if keys.is_empty() && state.module_states.contains_key(STORAGE_POWER_MODULE_ID) {
        keys.push(STORAGE_POWER_MODULE_ID);
    }
    keys.sort_unstable();
    keys.into_iter().find_map(|k| {
        let raw = state.module_states.get(k)?;
        let v = serde_cbor::from_slice::<Value>(raw)
            .ok()
            .or_else(|| dec::<Value>(raw))?;
        let lvl = v.get("agents")?.get(agent_id)?.get("level")?.as_i64()?;
        (0..=STORAGE_POWER_CAPACITY).contains(&lvl).then_some(lvl)
    })
}

fn role_tag(dc: Option<&VeteranDoctrineAndCorridorLedgerV1>, subj: &str) -> String {
    let card = dc
        .filter(|l| l.mode.is_active())
        .and_then(|l| l.agent_doctrines.get(subj))
        .and_then(|p| {
            p.cards.values().find(|c| {
                c.owner_generation == p.current_owner_generation
                    && c.state == DoctrineCardStateV1::Active
            })
        });
    card.map_or_else(
        || "general_operator".into(),
        |c| format!("{:?}", c.doctrine_kind),
    )
}

pub fn extract_dilemma_pins_and_unknown_count_v1(
    subj: &str,
    owner_id: Option<&str>,
    owner_revoked: bool,
    inbox: Option<&DilemmaInboxView>,
    policies: &[StandingPolicyV1],
    frozen_reconfirm: Option<&BTreeSet<String>>,
    extra_cands: Vec<PinCand>,
) -> (u32, Vec<TacticalDilemmaPinV1>) {
    let (mut seen, mut covered, mut unk) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    let mut cands: Vec<PinCand> = Vec::new();
    if let Some(view) = inbox {
        for card in &view.cards {
            let ec = &card.escalation_cause;
            if ec.priority_class == Prio::PriorOutcomeUnknown
                || ec.trigger_kind == "prior_outcome_unknown"
            {
                let k = ec.policy_id.as_ref().map_or_else(
                    || format!("card:{}", card.card_id),
                    |p| format!("policy:{p}"),
                );
                unk.insert(k);
                if let Some(r) = &ec.blocking_request_id {
                    covered.insert(r.clone());
                }
            }
            if seen.insert(card.card_id.clone()) {
                let cut = ec.blocking_cut_seq.unwrap_or(u64::MAX);
                cands.push((
                    ec.priority_class,
                    cut,
                    mk_pin(card.card_id.clone(), ec.summary.clone()),
                ));
            }
        }
    }
    if !owner_revoked {
        for pol in policies {
            if pol.agent_id != subj || owner_id.is_some_and(|oid| pol.owner_id != oid) {
                continue;
            }
            let rec = match (&pol.status, &pol.last_submitted_request) {
                (PolStatus::Escalated(r), _) => Some((
                    r.trigger_kind,
                    r.blocking_cut_seq,
                    r.blocking_request_id.clone(),
                    r.detail.clone(),
                )),
                (PolStatus::Active | PolStatus::PausedByOwner, Some(req))
                    if matches!(req.disposition, ReqDisp::OutcomeUnknown) =>
                {
                    let msg = format!(
                        "Original request {} outcome is unresolved; reconcile before continuing.",
                        req.request_id
                    );
                    Some((
                        Trig::PriorOutcomeUnknown,
                        pol.last_event_seq,
                        Some(req.request_id.clone()),
                        msg,
                    ))
                }
                _ => None,
            };
            let Some((trig, cut, req_id, headline)) = rec else {
                continue;
            };
            let prio = match trig {
                Trig::PriorOutcomeUnknown => Prio::PriorOutcomeUnknown,
                Trig::GrantBudgetExhausted | Trig::GrantInvalidOrRevoked => {
                    Prio::GrantOrControlRisk
                }
                _ => Prio::GuardrailEscalated,
            };
            if prio == Prio::PriorOutcomeUnknown {
                unk.insert(format!("policy:{}", pol.policy_id));
                if let Some(r) = &req_id {
                    covered.insert(r.clone());
                }
            }
            let cid = format!("dilemma:policy:{}:{}", pol.policy_id, trig.as_str());
            if seen.insert(cid.clone()) {
                cands.push((prio, cut, mk_pin(cid, headline)));
            }
        }
        for (prio, cut, pin) in extra_cands {
            if seen.insert(pin.dilemma_id.clone()) {
                cands.push((prio, cut, pin));
            }
        }
    }
    if let Some(frozen) = frozen_reconfirm {
        for req_id in frozen.iter().filter(|r| !covered.contains(*r)) {
            unk.insert(format!("reconfirm:{req_id}"));
            let cid = format!("doctrine_reconfirm:{req_id}");
            if seen.insert(cid.clone()) {
                let msg = format!("Reconfirm pending request `{req_id}` after doctrine shift");
                cands.push((Prio::PriorOutcomeUnknown, u64::MAX, mk_pin(cid, msg)));
            }
        }
    }
    cands.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.dilemma_id.cmp(&b.2.dilemma_id))
    });
    (
        unk.len() as u32,
        cands
            .into_iter()
            .take(MAX_TACTICAL_DILEMMA_PINS)
            .map(|(_, _, p)| p)
            .collect(),
    )
}

pub fn project_tactical_digest_from_world_state_v1(
    state: &WorldState,
    query: &WorldStateTacticalDigestQueryV1<'_>,
) -> Option<TacticalDigestV1> {
    let dc: Option<VeteranDoctrineAndCorridorLedgerV1> =
        state.module_states.get(KEY_DC).and_then(|b| dec(b));
    let mr: Option<MeritReputationLedgerV1> = state.module_states.get(KEY_MR).and_then(|b| dec(b));
    let (dc_act, mr_act) = (
        dc.as_ref().filter(|l| l.mode.is_active()),
        mr.as_ref().filter(|l| l.mode.is_active()),
    );
    if dc_act.is_none() && mr_act.is_none() {
        return None;
    }
    let (now, since_tick) = (state.time, query.since_tick.min(state.time));
    let sreg = state
        .has_spatial_beacon_registry()
        .then(|| state.spatial_beacon_registry().ok())
        .flatten();
    let mut countdowns = storm_countdowns(sreg.as_ref(), now);
    if !query.is_authorized_owner_or_executor {
        countdowns.retain(|c| c.remaining_ticks > 0 && c.kind == "storm_warning");
    }
    let owner_revoked = matches!(query.authoritative_owner_id, Some(None));
    let resolved_owner: Option<String> = match query.authoritative_owner_id {
        Some(Some(o)) => Some(o.trim().to_string()).filter(|s| !s.is_empty()),
        Some(None) => None,
        None => query
            .subject_agent_id
            .and_then(|ag| state.resolved_agent_owner(ag))
            .map(|o| o.player_id),
    };
    let owner_id = resolved_owner.as_deref();
    let (mut fleet, mut triplets, mut dilemmas, mut milestones) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut unknown_count: u32 = 0;
    if query.is_authorized_owner_or_executor
        && let Some(subj) = query.subject_agent_id
    {
        if let Some(ag) = state.agents.get(subj) {
            let pwr = storage_power_level(state, subj)
                .unwrap_or_else(|| ag.state.resources.get(ResourceKind::Electricity));
            let band = runway_band(pwr, query.idle_cost_per_tick);
            fleet.push(TacticalFleetStatusSummaryV1 {
                agent_id: subj.into(),
                role_tag: role_tag(dc.as_ref(), subj),
                durability_band: "healthy".into(),
                power_runway_band: band,
            });
        }
        let mut extra = Vec::new();
        if query.dilemma_inbox.is_none() && !owner_revoked {
            for f in state
                .factories
                .values()
                .filter(|f| f.builder_agent_id == subj)
            {
                let crit = f.durability_ppm <= CRIT_DURABILITY_PPM;
                if f.production.status != FactoryProductionStatus::Blocked && !crit {
                    continue;
                }
                let def_k = if crit {
                    "durability_exhausted"
                } else {
                    "factory_production_blocked"
                };
                let tk = f
                    .production
                    .current_blocker_kind
                    .as_deref()
                    .unwrap_or(def_k);
                let hl = f
                    .production
                    .current_blocker_detail
                    .clone()
                    .unwrap_or_else(|| {
                        format!(
                            "Factory {} requires output clearance or maintenance ({tk}).",
                            f.factory_id
                        )
                    });
                let cut = f.production.current_blocker_action_id.unwrap_or(u64::MAX);
                extra.push((
                    Prio::OutputContainerOrDurabilityBlocked,
                    cut,
                    mk_pin(format!("dilemma:factory:{}:{tk}", f.factory_id), hl),
                ));
            }
        }
        let frozen = dc_act
            .and_then(|l| l.agent_doctrines.get(subj))
            .map(|p| &p.frozen_pending_requests_requiring_reconfirm);
        (unknown_count, dilemmas) = extract_dilemma_pins_and_unknown_count_v1(
            subj,
            owner_id,
            owner_revoked,
            query.dilemma_inbox,
            query.standing_policies,
            frozen,
            extra,
        );
        if let Some(dc_led) = dc_act {
            if let Some(prof) = dc_led.agent_doctrines.get(subj) {
                for kind in [
                    DocKind::StormHardenedHauler,
                    DocKind::FrugalSmelterVeteran,
                    DocKind::FrontierScoutInstinct,
                    DocKind::CorridorRelayAnchor,
                ] {
                    let unlocked = prof.cards.values().any(|c| {
                        c.owner_generation == prof.current_owner_generation
                            && c.doctrine_kind == kind
                            && c.state != DoctrineCardStateV1::Retired
                    });
                    let have = prof
                        .milestone_receipt_pool
                        .get(&kind)
                        .map_or(0, |s| s.len() as u32);
                    let req = kind.required_milestone_receipts() as u32;
                    if !unlocked && req > 0 && have > 0 && have < req {
                        let bps = (have * 10_000) / req;
                        if PREVIEW_RANGE_BPS.contains(&bps) {
                            milestones.push((bps, format!("{kind:?} ({have}/{req})")));
                        }
                    }
                }
            }
            let cred: BTreeMap<String, u64> = state
                .module_states
                .get(M4_PHASE4_CORRIDOR_CREDITED_TICKS_KEY)
                .and_then(|b| dec(b))
                .unwrap_or_default();
            let in_cor = |cid: &str| {
                dc_led.corridors.get(cid).is_some_and(|c| {
                    c.template.provider_principal_id == subj
                        || c.template.receiver_principal_id == subj
                })
            };
            for (_, del) in dc_led.corridor_delivery_receipts.values() {
                let ct = cred
                    .get(&del.request_id)
                    .copied()
                    .unwrap_or(del.delivered_at_tick);
                if (since_tick..=now).contains(&ct) && in_cor(&del.corridor_id) {
                    triplets.push(TacticalReportTripletV1 {
                        receipt_id: del.request_id.clone(),
                        settled_at_tick: ct,
                        action_label: format!(
                            "corridor:{}:cp{}",
                            del.corridor_id, del.checkpoint_index
                        ),
                        outcome_label: format!("delivered[{}, {})", del.unit_start, del.unit_end),
                        impact_label: format!("+{} Data", del.paid_to_provider_data),
                    });
                }
            }
            for (req_id, (_, tail)) in &dc_led.corridor_tail_receipts {
                if (since_tick..=now).contains(&tail.settled_at_tick) && in_cor(&tail.corridor_id) {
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
                        if !cp.tail_closed && close > now {
                            let sid = format!(
                                "{}:cp{}",
                                cor.template.corridor_id, cp.spec.checkpoint_index
                            );
                            countdowns.push(mk_cd("corridor_checkpoint", sid, close - now));
                        }
                    }
                }
            }
        }
        let fr: Option<FrontierSurveyLedgerV1> =
            state.module_states.get(KEY_FR).and_then(|b| dec(b));
        if let Some(fr_led) = fr.as_ref().filter(|l| l.mode.is_active()) {
            for rec in fr_led.pioneer_windows.values() {
                let holder_ok = rec.window.holder_owner_id == subj
                    || owner_id.is_some_and(|oid| rec.window.holder_owner_id == oid);
                if rec.lifecycle == PioneerWindowLifecycleV1::Active
                    && holder_ok
                    && rec.window.expires_at_tick > now
                {
                    countdowns.push(mk_cd(
                        "pioneer_window",
                        rec.window.site_id.clone(),
                        rec.window.expires_at_tick - now,
                    ));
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
        .map(|(bps, l)| format!("{}%: {l}", bps / 100));
    let mut digest = TacticalDigestV1 {
        world_id: query.world_id.to_string(),
        source_cut_tick: now,
        since_tick,
        prior_outcome_unknown_count: unknown_count,
        recent_triplets: triplets,
        pinned_dilemmas: dilemmas,
        fleet_status: fleet,
        active_countdowns: countdowns,
        next_milestone_preview: preview,
        truncated: false,
    };
    enforce_tactical_digest_budget_v1(&mut digest).ok()?;
    Some(digest)
}
