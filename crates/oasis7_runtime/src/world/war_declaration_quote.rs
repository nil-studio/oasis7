use super::super::{Action, M5_GAMEPLAY_WAR_MODULE_ID};
use super::World;
use crate::util::sha256_hex;

const WAR_DECLARATION_QUOTE_MISSING: &str = "war_declaration_quote_missing";
const WAR_MAX_INTENSITY: u32 = 10;
const WAR_DURATION_BASE_TICKS: u64 = 6;
const WAR_DURATION_TICKS_PER_INTENSITY: u64 = 2;
const WAR_SCORE_PER_MEMBER: i64 = 10;
const WAR_SCORE_REPUTATION_DIVISOR: i64 = 10;

/// A non-mutating projection of the core war settlement currently available to
/// the caller. It deliberately contains no module reward guarantee.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WarDeclarationQuote {
    pub actor_alliance_id: String,
    pub target_alliance_id: String,
    pub action_kind: String,
    pub intensity: u32,
    pub settlement_path: String,
    pub conflict_status: String,
    pub minimum_winning_intensity: Option<u32>,
    pub war_duration_ticks: u64,
    pub aggressor_score_estimate: i64,
    pub defender_score_estimate: i64,
    pub likely_winner_before_action: String,
    pub projected_outcome: String,
    pub victory_margin_estimate: i64,
    pub conflict_window_blocked_until: u64,
    pub reentry_cooldown_or_active_conflict_blocker: String,
    pub expected_narrative_or_module_reward: String,
    pub settlement_risk: String,
    pub settlement_risk_code: String,
    pub alternative_action: String,
    pub recommended_war_action: String,
    pub why_this_war_is_worth_or_risky: String,
    pub mobilization_electricity_required: i64,
    pub mobilization_electricity_current: i64,
    pub mobilization_electricity_after: i64,
    pub mobilization_data_required: i64,
    pub mobilization_data_current: i64,
    pub mobilization_data_after: i64,
    pub mobilization_affordable: bool,
    /// Advisory snapshot metadata; it never reserves resources or a conflict slot.
    pub quoted_at_tick: u64,
    /// Stable fingerprint of the quote inputs read from the authoritative core state.
    pub state_fingerprint: String,
    pub estimated_supply_runway_windows: Option<u32>,
    pub defender_estimated_supply_runway_windows: Option<u32>,
    pub route_loss_sensitivity_bps: Option<u32>,
    pub defender_hold_threshold: Option<u64>,
    pub conflict_logistics_preview:
        Option<oasis7_agent_api::conflict_logistics::ConflictLogisticsQuoteExtensionV1>,
}

impl World {
    /// Derives the core settlement projection without submitting an action,
    /// consuming mobilization resources, or writing an event.
    pub fn war_declaration_quote(
        &self,
        actor_id: &str,
        aggressor_alliance_id: &str,
        defender_alliance_id: &str,
        intensity: u32,
    ) -> Result<WarDeclarationQuote, &'static str> {
        let actor_id = actor_id.trim();
        let aggressor_alliance_id = aggressor_alliance_id.trim();
        let defender_alliance_id = defender_alliance_id.trim();
        if actor_id.is_empty()
            || aggressor_alliance_id.is_empty()
            || defender_alliance_id.is_empty()
            || aggressor_alliance_id == defender_alliance_id
            || intensity == 0
            || intensity > WAR_MAX_INTENSITY
            || !self.state.agents.contains_key(actor_id)
        {
            return Err(WAR_DECLARATION_QUOTE_MISSING);
        }

        // The m5 reducer owns fatigue and exposes no authoritative readback
        // contract. Returning a core score here would misrepresent the active
        // settlement path, so fail closed until that contract exists.
        if self
            .module_registry
            .active
            .contains_key(M5_GAMEPLAY_WAR_MODULE_ID)
        {
            return Err(WAR_DECLARATION_QUOTE_MISSING);
        }

        let Some(aggressor) = self.state.alliances.get(aggressor_alliance_id) else {
            return Err(WAR_DECLARATION_QUOTE_MISSING);
        };
        let Some(defender) = self.state.alliances.get(defender_alliance_id) else {
            return Err(WAR_DECLARATION_QUOTE_MISSING);
        };
        if aggressor.members.len() < 2
            || defender.members.len() < 2
            || !aggressor.members.iter().any(|member| member == actor_id)
            || aggressor
                .members
                .iter()
                .any(|member| defender.members.iter().any(|other| other == member))
        {
            return Err(WAR_DECLARATION_QUOTE_MISSING);
        }

        let aggressor_reputation = self.alliance_reputation_total(aggressor_alliance_id);
        let defender_reputation = self.alliance_reputation_total(defender_alliance_id);
        let aggressor_base_score = core_score(aggressor.members.len(), aggressor_reputation);
        let mut defender_score = core_score(defender.members.len(), defender_reputation);
        let mut aggressor_score = aggressor_base_score.saturating_add(i64::from(intensity));
        let (mobilization_electricity_required, mobilization_data_required) =
            Self::war_mobilization_costs(intensity);
        let initiator = self
            .state
            .agents
            .get(actor_id)
            .expect("actor existence was checked before quote projection");
        let mobilization_electricity_current = initiator
            .state
            .resources
            .get(oasis7_agent_api::world_action::ResourceKind::Electricity);
        let mobilization_data_current = initiator
            .state
            .resources
            .get(oasis7_agent_api::world_action::ResourceKind::Data);
        let mobilization_electricity_after =
            mobilization_electricity_current.saturating_sub(mobilization_electricity_required);
        let mobilization_data_after =
            mobilization_data_current.saturating_sub(mobilization_data_required);
        let mobilization_affordable = mobilization_electricity_current
            >= mobilization_electricity_required
            && mobilization_data_current >= mobilization_data_required;
        let mut minimum_winning_intensity = (1..=WAR_MAX_INTENSITY).find(|candidate| {
            aggressor_base_score.saturating_add(i64::from(*candidate)) >= defender_score
        });
        let mut victory_margin_estimate = aggressor_score.saturating_sub(defender_score);
        let aggressor_wins = victory_margin_estimate >= 0;
        let active_wars = self
            .state
            .wars
            .values()
            .filter(|war| {
                war.active
                    && (war.aggressor_alliance_id == aggressor_alliance_id
                        || war.defender_alliance_id == aggressor_alliance_id
                        || war.aggressor_alliance_id == defender_alliance_id
                        || war.defender_alliance_id == defender_alliance_id)
            })
            .collect::<Vec<_>>();
        // The ordered pending-action queue is included in snapshots and is replayed in
        // order. A related queued declaration can change admission before this quote is
        // submitted, so expose it as a conservative blocker without reserving anything.
        let pending_conflicts = self
            .pending_actions
            .iter()
            .filter_map(|envelope| match &envelope.action {
                Action::DeclareWar {
                    war_id,
                    aggressor_alliance_id: queued_aggressor_alliance_id,
                    defender_alliance_id: queued_defender_alliance_id,
                    objective,
                    intensity: queued_intensity,
                    ..
                } if queued_aggressor_alliance_id == aggressor_alliance_id
                    || queued_defender_alliance_id == aggressor_alliance_id
                    || queued_aggressor_alliance_id == defender_alliance_id
                    || queued_defender_alliance_id == defender_alliance_id =>
                {
                    Some(format!(
                        "{}:{}:{}:{}:{}:{}",
                        envelope.id,
                        war_id,
                        queued_aggressor_alliance_id,
                        queued_defender_alliance_id,
                        objective,
                        queued_intensity,
                    ))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let war_duration_ticks = war_duration_ticks(intensity);
        // Submit-time admission rejects while *any* related war is active. The
        // advertised wait boundary is therefore the latest actual core
        // lifecycle due tick among those wars, not merely the first map entry.
        // A queued declaration has not passed admission and may be rejected, so
        // its only protocol-compatible boundary is the current tick: callers
        // must refresh after the queue is processed rather than receive a
        // fictional deadline derived from either declaration's intensity.
        let conflict_window_blocked_until = if active_wars.is_empty() {
            if pending_conflicts.is_empty() {
                self.state.time.saturating_add(war_duration_ticks)
            } else {
                self.state.time
            }
        } else {
            active_wars
                .iter()
                .map(|war| {
                    war.declared_at
                        .saturating_add(war.max_duration_ticks.max(1))
                })
                .max()
                .expect("non-empty active war collection has a latest due tick")
        };
        let active_blocker = (!active_wars.is_empty()).then(|| {
            let active_ids = active_wars
                .iter()
                .map(|war| war.war_id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            format!("active war {active_ids} blocks either alliance until tick {conflict_window_blocked_until}")
        });
        let (
            conflict_status,
            alternative_action,
            recommended_war_action,
            why_this_war_is_worth_or_risky,
        ) = if let Some(blocker) = &active_blocker {
            (
                "active_conflict".to_string(),
                "wait".to_string(),
                "wait".to_string(),
                format!("{blocker}; wait for the active conflict to conclude."),
            )
        } else if !pending_conflicts.is_empty() {
            (
                "pending_conflict".to_string(),
                "wait".to_string(),
                "wait".to_string(),
                format!(
                    "queued DeclareWar action(s) {} must be processed first; submit-time revalidation remains authoritative.",
                    pending_conflicts.join(",")
                ),
            )
        } else if !mobilization_affordable {
            (
                "none".to_string(),
                "gather_resources".to_string(),
                "gather_resources".to_string(),
                format!(
                    "mobilization requires electricity={} and data={}; current electricity={} and data={}. Gather resources before declaring war.",
                    mobilization_electricity_required,
                    mobilization_data_required,
                    mobilization_electricity_current,
                    mobilization_data_current,
                ),
            )
        } else if let Some(minimum) = minimum_winning_intensity {
            if intensity < minimum {
                (
                    "none".to_string(),
                    "recruit".to_string(),
                    "recruit".to_string(),
                    format!(
                        "current intensity {intensity} is below the minimum winning intensity {minimum}; recruit or increase intensity."
                    ),
                )
            } else {
                (
                    "none".to_string(),
                    "negotiate".to_string(),
                    "declare_war".to_string(),
                    format!(
                        "intensity {intensity} meets the minimum winning intensity {minimum} on the core settlement path."
                    ),
                )
            }
        } else {
            (
                "none".to_string(),
                "recruit".to_string(),
                "recruit".to_string(),
                "no winning intensity is reachable within the authoritative maximum; recruit before declaring war.".to_string(),
            )
        };
        let (settlement_risk, settlement_risk_code) = if aggressor_wins {
            (
                "core settlement still applies participant resource and reputation changes; optional module rewards are not guaranteed.".to_string(),
                "resource_and_reputation_change".to_string(),
            )
        } else {
            (
                "loss is projected on the core settlement path; losing members can lose resources and reputation.".to_string(),
                "loss_resource_and_reputation".to_string(),
            )
        };
        let mut state_fingerprint = quote_fingerprint(
            self.state.time,
            actor_id,
            aggressor_alliance_id,
            defender_alliance_id,
            intensity,
            &aggressor.members,
            &defender.members,
            aggressor_reputation,
            defender_reputation,
            mobilization_electricity_current,
            mobilization_data_current,
            &active_wars,
            &pending_conflicts,
        );
        let ext = self
            .state
            .project_conflict_logistics_quote_extension_with_mobilization_debit(
                aggressor_alliance_id,
                defender_alliance_id,
                intensity,
                Some((actor_id, mobilization_electricity_required)),
                self.state.time,
            );
        let mut settlement_path = "core_fallback".to_string();
        let mut likely_winner_before_action = if aggressor_wins {
            aggressor_alliance_id
        } else {
            defender_alliance_id
        }
        .to_string();
        let mut projected_outcome = if aggressor_wins {
            "aggressor_wins"
        } else {
            "defender_wins"
        }
        .to_string();
        let mut expected_narrative_or_module_reward =
            "Core guarantees a recorded winner, loser, and war-history outcome; no module reward is guaranteed by this quote.".to_string();
        let mut settlement_risk = settlement_risk;
        let mut settlement_risk_code = settlement_risk_code;
        let mut alternative_action = alternative_action;
        let mut recommended_war_action = recommended_war_action;
        let mut why_this_war_is_worth_or_risky = why_this_war_is_worth_or_risky;
        if let Some(e) = &ext {
            let (rw, drw, sens, th, upk) = (
                e.estimated_supply_runway_windows,
                e.defender_estimated_supply_runway_windows,
                e.route_loss_sensitivity_bps,
                e.defender_hold_threshold,
                e.required_offensive_upkeep_per_window,
            );
            let wins = rw > drw;
            settlement_path = "checkpoint_logistics_v1".into();
            minimum_winning_intensity = None;
            aggressor_score = i64::from(rw);
            defender_score = i64::from(drw);
            victory_margin_estimate = aggressor_score.saturating_sub(defender_score);
            expected_narrative_or_module_reward =
                "checkpoint_logistics_v1 settles control from physical checkpoint supply windows (ties and starvation hold defender status quo); no module reward is guaranteed by this quote.".into();
            likely_winner_before_action = if wins {
                aggressor_alliance_id
            } else {
                defender_alliance_id
            }
            .into();
            projected_outcome = if wins {
                "attacker_wins_control"
            } else {
                "defender_holds_status_quo"
            }
            .into();
            (settlement_risk, settlement_risk_code) = if wins {
                (
                    "checkpoint_logistics_v1 still applies enrolled participant resource and reputation changes; optional module rewards are not guaranteed.".into(),
                    "resource_and_reputation_change".into(),
                )
            } else {
                (
                    "defender_holds_status_quo is projected on checkpoint_logistics_v1; losing enrolled attackers can lose resources and reputation.".into(),
                    "loss_resource_and_reputation".into(),
                )
            };
            if active_blocker.is_none() && pending_conflicts.is_empty() && mobilization_affordable {
                alternative_action = "negotiate".into();
                if wins {
                    recommended_war_action = "declare_war".into();
                    why_this_war_is_worth_or_risky = format!(
                        "projected attacker supply runway ({rw} windows) exceeds defender hold runway ({drw} windows) at intensity {intensity} (upkeep={upk}/window, defender_hold_threshold={th}, route_loss_sensitivity_bps={sens}) on checkpoint_logistics_v1; higher intensity increases checkpoint upkeep."
                    );
                } else {
                    recommended_war_action = "stage_checkpoint_supply".into();
                    why_this_war_is_worth_or_risky = format!(
                        "projected attacker supply runway ({rw} windows) does not exceed defender hold runway ({drw} windows; ties and starvation hold defender status quo) at intensity {intensity} (upkeep={upk}/window, defender_hold_threshold={th}, route_loss_sensitivity_bps={sens}) on checkpoint_logistics_v1; stage physical supply before declaring war (higher intensity increases checkpoint upkeep)."
                    );
                }
            } else {
                why_this_war_is_worth_or_risky = format!(
                    "{why_this_war_is_worth_or_risky} [checkpoint_logistics_v1: runway_windows={rw} defender_runway_windows={drw} route_loss_sensitivity_bps={sens} defender_hold_threshold={th} required_offensive_upkeep={upk}]"
                );
            }
            state_fingerprint = sha256_hex(
                format!("{state_fingerprint}|checkpoint_logistics_v1:{rw}:{drw}:{sens}:{th}:{upk}")
                    .as_bytes(),
            );
        }

        Ok(WarDeclarationQuote {
            actor_alliance_id: aggressor_alliance_id.to_string(),
            target_alliance_id: defender_alliance_id.to_string(),
            action_kind: "declare_war".to_string(),
            intensity,
            settlement_path,
            conflict_status,
            minimum_winning_intensity,
            war_duration_ticks,
            aggressor_score_estimate: aggressor_score,
            defender_score_estimate: defender_score,
            likely_winner_before_action,
            projected_outcome,
            victory_margin_estimate,
            conflict_window_blocked_until,
            reentry_cooldown_or_active_conflict_blocker: active_blocker.unwrap_or_else(|| {
                "no active war blocks either alliance at this quoted tick".to_string()
            }),
            expected_narrative_or_module_reward,
            settlement_risk,
            settlement_risk_code,
            alternative_action,
            recommended_war_action,
            why_this_war_is_worth_or_risky,
            mobilization_electricity_required,
            mobilization_electricity_current,
            mobilization_electricity_after,
            mobilization_data_required,
            mobilization_data_current,
            mobilization_data_after,
            mobilization_affordable,
            quoted_at_tick: self.state.time,
            state_fingerprint,
            estimated_supply_runway_windows: ext
                .as_ref()
                .map(|e| e.estimated_supply_runway_windows),
            defender_estimated_supply_runway_windows: ext
                .as_ref()
                .map(|e| e.defender_estimated_supply_runway_windows),
            route_loss_sensitivity_bps: ext.as_ref().map(|e| e.route_loss_sensitivity_bps),
            defender_hold_threshold: ext.as_ref().map(|e| e.defender_hold_threshold),
            conflict_logistics_preview: ext,
        })
    }
}

fn core_score(member_count: usize, reputation_total: i64) -> i64 {
    i64::try_from(member_count)
        .unwrap_or(i64::MAX)
        .saturating_mul(WAR_SCORE_PER_MEMBER)
        .saturating_add(reputation_total.saturating_div(WAR_SCORE_REPUTATION_DIVISOR))
}

fn war_duration_ticks(intensity: u32) -> u64 {
    WAR_DURATION_BASE_TICKS
        .saturating_add(u64::from(intensity).saturating_mul(WAR_DURATION_TICKS_PER_INTENSITY))
}

#[expect(
    clippy::too_many_arguments,
    reason = "War quote fingerprint fields define the stable deterministic preimage and remain explicit."
)]
fn quote_fingerprint(
    time: u64,
    actor_id: &str,
    aggressor_alliance_id: &str,
    defender_alliance_id: &str,
    intensity: u32,
    aggressor_members: &[String],
    defender_members: &[String],
    aggressor_reputation: i64,
    defender_reputation: i64,
    initiator_electricity: i64,
    initiator_data: i64,
    active_wars: &[&crate::WarState],
    pending_conflicts: &[String],
) -> String {
    let mut aggressor_members = aggressor_members.to_vec();
    aggressor_members.sort();
    let mut defender_members = defender_members.to_vec();
    defender_members.sort();
    let active_wars = active_wars
        .iter()
        .map(|war| {
            format!(
                "{}:{}:{}:{}:{}:{}",
                war.war_id,
                war.aggressor_alliance_id,
                war.defender_alliance_id,
                war.declared_at,
                war.max_duration_ticks,
                war.active
            )
        })
        .collect::<Vec<_>>()
        .join(",");
    sha256_hex(
        format!(
            "war-declaration-quote-v2|core_fallback:no_active_m5_gameplay_war_core|constants:{WAR_MAX_INTENSITY},{WAR_DURATION_BASE_TICKS},{WAR_DURATION_TICKS_PER_INTENSITY},{WAR_SCORE_PER_MEMBER},{WAR_SCORE_REPUTATION_DIVISOR}|{time}|{actor_id}|{aggressor_alliance_id}|{defender_alliance_id}|{intensity}|{}|{}|{aggressor_reputation}|{defender_reputation}|{initiator_electricity}|{initiator_data}|{active_wars}|{}",
            aggressor_members.join(","),
            defender_members.join(","),
            pending_conflicts.join(","),
        )
        .as_bytes(),
    )
}
