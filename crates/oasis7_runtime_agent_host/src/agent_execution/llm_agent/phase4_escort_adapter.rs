//! Phase-4 playability escort adapter for `LlmAgentBehavior` (`#11107`):
//! - Isolates legacy negative-power `RefineCompound` decisions and hardware-shortfall reroutes
//!   when `Phase4PlayabilityRuleModeV1::ActiveV1` is active (default `LegacyDisabled` preserves
//!   legacy LFO1..LFO11 behavior verbatim), routing replacements through `apply_action_guardrails`
//!   so depleted-site cooldowns and availability checks remain enforced.
//! - Supports `IdlePostureV1::TrueStandby` so explicit standby `wait / wait_ticks` (direct or
//!   nested inside `execute_until`) holds quiet battery-preserving standby without forced
//!   `harvest_radiation(max_amount=1)` rewrites, while preserving interruptible `until` conditions
//!   and `max_ticks` bounds.
//! - Exposes `derive_agent_margin_observation` for read-only discrete `PowerRunwayBandV1`
//!   and `RecipeMarginBandV1` projection.

use oasis7_agent_api::phase4_playability_escort::{
    AgentMarginObservationInputV1, AgentMarginObservationV1, IdlePostureV1,
    Phase4PlayabilityRuleModeV1, WaitResolutionDirectiveV1, classify_power_runway_band,
    resolve_idle_wait_directive, should_isolate_legacy_refine_surface,
};

use super::*;

impl<C: LlmCompletionClient> LlmAgentBehavior<C> {
    /// Configures the Phase-4 playability escort rule mode and idle standby posture.
    pub fn set_phase4_playability_escort(
        &mut self,
        mode: Phase4PlayabilityRuleModeV1,
        idle_posture: IdlePostureV1,
    ) {
        self.phase4_playability_mode = mode;
        self.idle_posture = idle_posture;
    }

    /// Builder-style helper configuring Phase-4 playability escort mode and posture.
    pub fn with_phase4_playability_escort(
        mut self,
        mode: Phase4PlayabilityRuleModeV1,
        idle_posture: IdlePostureV1,
    ) -> Self {
        self.set_phase4_playability_escort(mode, idle_posture);
        self
    }

    /// Returns `(Phase4PlayabilityRuleModeV1, IdlePostureV1)` currently active on this behavior.
    pub const fn phase4_playability_escort(&self) -> (Phase4PlayabilityRuleModeV1, IdlePostureV1) {
        (self.phase4_playability_mode, self.idle_posture)
    }

    /// Derives a read-only discrete [`AgentMarginObservationV1`] from `observation` and candidate parameters.
    pub fn derive_agent_margin_observation(
        &self,
        observation: &Observation,
        candidate_action_or_recipe_id: &str,
        required_electricity: i64,
        has_input_shortfall: bool,
        output_container_full: bool,
    ) -> AgentMarginObservationV1 {
        let available_electricity = observation
            .self_resources
            .get(ResourceKind::Electricity)
            .max(0);
        let survival_runway_ticks = u64::try_from(available_electricity).ok();
        let net_power_delta_per_tick = -required_electricity.max(0);
        let power_affordable = available_electricity >= required_electricity.max(0);
        AgentMarginObservationV1::derive(&AgentMarginObservationInputV1 {
            mode: self.phase4_playability_mode,
            survival_runway_ticks,
            net_power_delta_per_tick,
            candidate_action_or_recipe_id,
            output_container_full,
            has_input_shortfall,
            power_affordable,
            idle_posture: self.idle_posture,
        })
    }

    /// Returns `Some(optional_stall_note)` when `wait / wait_ticks` must be held in `TrueStandby`
    /// without rewriting to `harvest_radiation` or sustained production.
    pub(super) fn should_hold_true_standby_on_wait(
        &self,
        observation: &Observation,
    ) -> Option<Option<String>> {
        let available_electricity = observation
            .self_resources
            .get(ResourceKind::Electricity)
            .max(0);
        let runway_band = classify_power_runway_band(u64::try_from(available_electricity).ok(), 0);
        match resolve_idle_wait_directive(
            self.phase4_playability_mode,
            self.idle_posture,
            runway_band,
        ) {
            WaitResolutionDirectiveV1::HoldTrueStandby { emit_stall_dilemma } => {
                let note = emit_stall_dilemma.then(|| {
                    format!(
                        "phase4_escort true_standby stall_imminent warning: available_electricity={available_electricity}"
                    )
                });
                Some(note)
            }
            WaitResolutionDirectiveV1::RewriteToMinimalHarvest { .. } => None,
        }
    }

    /// When Phase-4 escort rules are active, isolates legacy negative-power `RefineCompound`
    /// and routes the replacement `MineCompound` through `apply_action_guardrails` so depleted-site
    /// cooldowns and known-availability checks reroute to alternative sites or `HarvestRadiation`.
    pub(super) fn isolate_legacy_refine_compound_action(
        &self,
        owner: ResourceOwner,
        requested_mass_g: i64,
        observation: Option<&Observation>,
        prefix_notes: &[String],
    ) -> Option<(Action, Option<String>)> {
        if !should_isolate_legacy_refine_surface(self.phase4_playability_mode, "refine_compound") {
            return None;
        }
        let mut notes = prefix_notes.to_vec();
        if let Some(obs) = observation {
            let mine_mass_g = requested_mass_g.clamp(1, DEFAULT_MINE_COMPOUND_MAX_PER_ACTION_G);
            let mine_elec =
                ((mine_mass_g + 999) / 1000).saturating_mul(DEFAULT_MINE_ELECTRICITY_COST_PER_KG);
            let avail_elec = obs.self_resources.get(ResourceKind::Electricity);
            let loc_id = Self::current_location_id_from_observation(obs).or_else(|| {
                obs.visible_locations
                    .iter()
                    .min_by_key(|loc| loc.distance_cm)
                    .map(|loc| loc.location_id.as_str())
            });
            if avail_elec >= mine_elec
                && let Some(location_id) = loc_id
            {
                let (guarded_action, mine_guard_note) = self.apply_action_guardrails(
                    Action::MineCompound {
                        owner,
                        location_id: location_id.to_string(),
                        compound_mass_g: mine_mass_g,
                    },
                    Some(obs),
                );
                notes.push(format!(
                    "phase4_escort isolated legacy negative-power refine_compound: rerouted via mine_compound(location_id={location_id}, mass_g={mine_mass_g})"
                ));
                if let Some(extra) = mine_guard_note {
                    notes.push(extra);
                }
                return Some((guarded_action, Some(notes.join("; "))));
            }
        }
        notes.push(
            "phase4_escort isolated legacy negative-power refine_compound: rerouted to harvest_radiation"
                .to_string(),
        );
        Some((
            Action::HarvestRadiation {
                agent_id: self.agent_id.clone(),
                max_amount: self.config.harvest_max_amount_cap,
            },
            Some(notes.join("; ")),
        ))
    }
}
