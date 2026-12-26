//! Rule-gated Phase-4 playability escort contracts (`#11107`):
//! - Grace-window planned factory pit-stop stability-window (`W`) retention bands
//!   (`>= 300_000 ppm` -> `100%`, `150_000..300_000 ppm` -> `50%`, `< 150_000 ppm` -> `0%`)
//!   with zero-drift `LegacyDisabled` default and `MaintenanceTurnaroundReceiptV1`.
//! - Legacy negative-power `RefineCompound` player/agent surface isolation helper.
//! - Read-only discrete `PowerRunwayBandV1` / `RecipeMarginBandV1` margin classifiers
//!   and player-selectable `IdlePostureV1` (`TrickleHarvest` vs `TrueStandby`).

use serde::{Deserialize, Serialize};

/// Maximum factory durability in parts-per-million (`100%`).
pub const FACTORY_MAX_DURABILITY_PPM: i64 = 1_000_000;

/// Durability restored per consumed `hardware_part` during `MaintainFactory`.
pub const HARDWARE_PART_REPAIR_STEP_PPM: i64 = 25_000;

/// Healthy green durability floor (`>= 300_000 ppm`) retaining `100%` of stability window `W`.
pub const PITSTOP_HEALTHY_GREEN_FLOOR_PPM: i64 = 300_000;

/// Warning yellow durability floor (`150_000..300_000 ppm`) retaining `50%` of stability window `W`.
pub const PITSTOP_WARNING_YELLOW_FLOOR_PPM: i64 = 150_000;

/// Full stability-window retention in basis points (`100%`).
pub const PITSTOP_RETENTION_FULL_BPS: u32 = 10_000;

/// Half stability-window retention in basis points (`50%`).
pub const PITSTOP_RETENTION_HALF_BPS: u32 = 5_000;

/// Zero stability-window retention in basis points (`0%`).
pub const PITSTOP_RETENTION_ZERO_BPS: u32 = 0;

/// Remaining survival runway ticks at or below which power stall is imminent.
pub const POWER_RUNWAY_STALL_IMMINENT_TICKS: u64 = 3;

/// Remaining survival runway ticks at or below which power margin is classified as tight/deficit.
pub const POWER_RUNWAY_TIGHT_TICKS: u64 = 12;

/// Rule-version gate controlling Phase-4 playability escort mechanics.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum Phase4PlayabilityRuleModeV1 {
    /// Default disabled mode preserving legacy replay hashes and `W = 0` pause behavior verbatim.
    #[default]
    LegacyDisabled,
    /// Active Phase-4 ruleset enabling healthy pit-stop `W` retention, `TrueStandby`, and supply recognition.
    ActiveV1,
}

impl Phase4PlayabilityRuleModeV1 {
    /// Returns `true` when Phase-4 playability escort rules are active.
    pub const fn is_active(self) -> bool {
        matches!(self, Self::ActiveV1)
    }
}

/// Durability band evaluated at the start of a planned maintenance pit-stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PitstopDurabilityBandV1 {
    /// `durability_ppm >= 300_000`: planned pit-stop retains `100%` of `W`.
    HealthyGreen,
    /// `150_000 <= durability_ppm < 300_000`: emergency repair retains `50%` of `W` (`floor`).
    WarningYellow,
    /// `durability_ppm < 150_000`: breakdown recovery resets `W = 0`.
    BreakdownRed,
}

/// Classifies `durability_before_ppm` into a pit-stop durability band.
pub const fn classify_pitstop_durability_band(
    durability_before_ppm: i64,
) -> PitstopDurabilityBandV1 {
    if durability_before_ppm >= PITSTOP_HEALTHY_GREEN_FLOOR_PPM {
        PitstopDurabilityBandV1::HealthyGreen
    } else if durability_before_ppm >= PITSTOP_WARNING_YELLOW_FLOOR_PPM {
        PitstopDurabilityBandV1::WarningYellow
    } else {
        PitstopDurabilityBandV1::BreakdownRed
    }
}

/// Returns the stability-window retention factor in basis points (`0`, `5_000`, or `10_000`).
pub const fn pitstop_stability_retention_bps(
    mode: Phase4PlayabilityRuleModeV1,
    durability_before_ppm: i64,
) -> u32 {
    match mode {
        Phase4PlayabilityRuleModeV1::LegacyDisabled => PITSTOP_RETENTION_ZERO_BPS,
        Phase4PlayabilityRuleModeV1::ActiveV1 => {
            match classify_pitstop_durability_band(durability_before_ppm) {
                PitstopDurabilityBandV1::HealthyGreen => PITSTOP_RETENTION_FULL_BPS,
                PitstopDurabilityBandV1::WarningYellow => PITSTOP_RETENTION_HALF_BPS,
                PitstopDurabilityBandV1::BreakdownRed => PITSTOP_RETENTION_ZERO_BPS,
            }
        }
    }
}

/// Computes `(retained_window, retained_bps)` for stability window `W` across a pit-stop.
pub const fn retained_stability_window_after_pitstop(
    mode: Phase4PlayabilityRuleModeV1,
    durability_before_ppm: i64,
    stability_window_before: u32,
) -> (u32, u32) {
    let bps = pitstop_stability_retention_bps(mode, durability_before_ppm);
    let scaled =
        (stability_window_before as u64 * bps as u64) / (PITSTOP_RETENTION_FULL_BPS as u64);
    (scaled as u32, bps)
}

/// Computes the exact integer ceiling of `hardware_part` units needed to raise durability
/// from `durability_before_ppm` to `target_durability_ppm` (clamped to `0..=1_000_000 ppm`).
pub fn required_hardware_parts_for_repair_gap(
    durability_before_ppm: i64,
    target_durability_ppm: i64,
) -> Result<i64, &'static str> {
    if !(0..=FACTORY_MAX_DURABILITY_PPM).contains(&durability_before_ppm) {
        return Err("durability_before_out_of_range");
    }
    let clamped_target = target_durability_ppm.clamp(0, FACTORY_MAX_DURABILITY_PPM);
    if clamped_target <= durability_before_ppm {
        return Ok(0);
    }
    let gap = clamped_target - durability_before_ppm;
    let step = u64::try_from(HARDWARE_PART_REPAIR_STEP_PPM).map_err(|_| "invalid_repair_step")?;
    let gap_u64 = u64::try_from(gap).map_err(|_| "negative_repair_gap")?;
    i64::try_from(gap_u64.div_ceil(step)).map_err(|_| "repair_parts_overflow")
}

/// Deterministic outcome receipt emitted when settling a planned or emergency maintenance pit-stop.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MaintenanceTurnaroundReceiptV1 {
    pub factory_id: String,
    pub operator_agent_id: String,
    pub durability_before_ppm: i64,
    pub durability_after_ppm: i64,
    pub parts_consumed: i64,
    pub stability_window_before: u32,
    pub stability_window_after: u32,
    pub stability_window_retained_bps: u32,
    pub settled_at_tick: u64,
}

/// Returns `true` if `action_or_recipe_id` identifies the legacy simulator `RefineCompound` entry
/// that produces zero net `Data` gain at negative power margin (`poor_power_tradeoff`).
pub fn is_legacy_refine_compound_entry(action_or_recipe_id: &str) -> bool {
    let normalized = action_or_recipe_id.trim();
    normalized.eq_ignore_ascii_case("refine_compound")
        || normalized.eq_ignore_ascii_case("refinecompound")
        || normalized.eq_ignore_ascii_case("simulator.refine_compound")
}

/// Returns `true` when `action_or_recipe_id` should be hidden/isolated from live M4 onboarding
/// and default LLM recommendation surfaces under `mode`.
pub fn should_isolate_legacy_refine_surface(
    mode: Phase4PlayabilityRuleModeV1,
    action_or_recipe_id: &str,
) -> bool {
    mode.is_active() && is_legacy_refine_compound_entry(action_or_recipe_id)
}

/// Discrete read-only power runway risk band projected into upgraded agent observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerRunwayBandV1 {
    Surplus,
    Tight,
    Deficit,
    StallImminent,
}

/// Classifies battery/power survival runway and net power delta into a compact discrete band.
pub const fn classify_power_runway_band(
    survival_runway_ticks: Option<u64>,
    net_power_delta_per_tick: i64,
) -> PowerRunwayBandV1 {
    if let Some(ticks) = survival_runway_ticks {
        if ticks <= POWER_RUNWAY_STALL_IMMINENT_TICKS {
            return PowerRunwayBandV1::StallImminent;
        }
        if net_power_delta_per_tick < 0 {
            if ticks <= POWER_RUNWAY_TIGHT_TICKS {
                return PowerRunwayBandV1::Deficit;
            }
            return PowerRunwayBandV1::Tight;
        }
        if ticks <= POWER_RUNWAY_TIGHT_TICKS {
            return PowerRunwayBandV1::Tight;
        }
        return PowerRunwayBandV1::Surplus;
    }
    if net_power_delta_per_tick < 0 {
        PowerRunwayBandV1::Deficit
    } else {
        PowerRunwayBandV1::Surplus
    }
}

/// Discrete read-only primary-recipe margin band projected into upgraded agent observations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecipeMarginBandV1 {
    Ready,
    InputShortfall,
    OutputBackpressured,
    PoorPowerTradeoff,
}

/// Classifies a candidate recipe's execution margin at the current snapshot cut.
pub const fn classify_recipe_margin_band(
    is_legacy_refine_compound: bool,
    output_container_full: bool,
    has_input_shortfall: bool,
    power_affordable: bool,
) -> RecipeMarginBandV1 {
    if is_legacy_refine_compound || !power_affordable {
        RecipeMarginBandV1::PoorPowerTradeoff
    } else if output_container_full {
        RecipeMarginBandV1::OutputBackpressured
    } else if has_input_shortfall {
        RecipeMarginBandV1::InputShortfall
    } else {
        RecipeMarginBandV1::Ready
    }
}

/// Player- or standing-policy-controlled idle posture governing `execute_until(wait)` behavior.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdlePostureV1 {
    /// Legacy LFO11 behavior rewriting `wait` into minimal `harvest_radiation(max_amount=1)`.
    #[default]
    TrickleHarvest,
    /// Quiet battery-preserving standby awaiting external relay arrival without forced harvest rewrites.
    TrueStandby,
}

/// Deterministic resolution of an `execute_until.action = wait/wait_ticks` turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "directive", rename_all = "snake_case")]
pub enum WaitResolutionDirectiveV1 {
    /// Rewrite wait to minimal radiation harvest (`max_amount = 1`) and emit `decision_rewrite`.
    RewriteToMinimalHarvest { max_amount: u32 },
    /// Respect genuine standby without rewriting to harvest; emit discrete dilemma only if stall is imminent.
    HoldTrueStandby { emit_stall_dilemma: bool },
}

/// Resolves how the harness handles a `wait / wait_ticks` decision under `mode` and `posture`.
pub const fn resolve_idle_wait_directive(
    mode: Phase4PlayabilityRuleModeV1,
    posture: IdlePostureV1,
    runway_band: PowerRunwayBandV1,
) -> WaitResolutionDirectiveV1 {
    match (mode, posture) {
        (Phase4PlayabilityRuleModeV1::ActiveV1, IdlePostureV1::TrueStandby) => {
            WaitResolutionDirectiveV1::HoldTrueStandby {
                emit_stall_dilemma: matches!(runway_band, PowerRunwayBandV1::StallImminent),
            }
        }
        _ => WaitResolutionDirectiveV1::RewriteToMinimalHarvest { max_amount: 1 },
    }
}

/// Authoritative quote and battery facts used to derive [`AgentMarginObservationV1`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AgentMarginObservationInputV1<'a> {
    pub mode: Phase4PlayabilityRuleModeV1,
    pub survival_runway_ticks: Option<u64>,
    pub net_power_delta_per_tick: i64,
    pub candidate_action_or_recipe_id: &'a str,
    pub output_container_full: bool,
    pub has_input_shortfall: bool,
    pub power_affordable: bool,
    pub idle_posture: IdlePostureV1,
}

/// Compact read-only margin and standby observation summary for upgraded LLM observation envelopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentMarginObservationV1 {
    pub power_runway_band: PowerRunwayBandV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub survival_runway_ticks: Option<u64>,
    pub recipe_margin_band: RecipeMarginBandV1,
    pub idle_posture: IdlePostureV1,
    pub legacy_refine_isolated: bool,
}

impl AgentMarginObservationV1 {
    /// Derives a complete read-only margin observation from authoritative quote and battery facts.
    pub fn derive(input: &AgentMarginObservationInputV1<'_>) -> Self {
        let is_legacy_refine = is_legacy_refine_compound_entry(input.candidate_action_or_recipe_id);
        Self {
            power_runway_band: classify_power_runway_band(
                input.survival_runway_ticks,
                input.net_power_delta_per_tick,
            ),
            survival_runway_ticks: input.survival_runway_ticks,
            recipe_margin_band: classify_recipe_margin_band(
                is_legacy_refine,
                input.output_container_full,
                input.has_input_shortfall,
                input.power_affordable,
            ),
            idle_posture: input.idle_posture,
            legacy_refine_isolated: input.mode.is_active() && is_legacy_refine,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_disabled_preserves_zero_retention_and_lfo11_wait_rewrite() {
        let mode = Phase4PlayabilityRuleModeV1::default();
        assert_eq!(mode, Phase4PlayabilityRuleModeV1::LegacyDisabled);
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 900_000, 6),
            (0, 0)
        );
        assert!(!should_isolate_legacy_refine_surface(
            mode,
            "refine_compound"
        ));
        assert_eq!(
            resolve_idle_wait_directive(
                mode,
                IdlePostureV1::TrueStandby,
                PowerRunwayBandV1::Surplus
            ),
            WaitResolutionDirectiveV1::RewriteToMinimalHarvest { max_amount: 1 }
        );
    }

    #[test]
    fn active_v1_pitstop_bands_retain_100_50_and_0_percent_at_exact_boundaries() {
        let mode = Phase4PlayabilityRuleModeV1::ActiveV1;
        // Healthy green boundary (>= 300_000 ppm) -> 100% W retained.
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 300_000, 5),
            (5, 10_000)
        );
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 850_000, 4),
            (4, 10_000)
        );
        // Warning yellow boundaries (150_000..=299_999 ppm) -> floor(50% W).
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 299_999, 7),
            (3, 5_000)
        );
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 150_000, 6),
            (3, 5_000)
        );
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 150_000, 1),
            (0, 5_000)
        );
        // Breakdown red (< 150_000 ppm) -> 0% W.
        assert_eq!(
            retained_stability_window_after_pitstop(mode, 149_999, 9),
            (0, 0)
        );
        assert_eq!(retained_stability_window_after_pitstop(mode, 0, 9), (0, 0));
    }

    #[test]
    fn repair_gap_parts_ceiling_and_legacy_refine_isolation_are_exact() {
        assert_eq!(
            required_hardware_parts_for_repair_gap(850_000, 800_000),
            Ok(0)
        );
        assert_eq!(required_hardware_parts_for_repair_gap(850_000, -50), Ok(0));
        assert_eq!(
            required_hardware_parts_for_repair_gap(800_000, 800_000),
            Ok(0)
        );
        assert_eq!(
            required_hardware_parts_for_repair_gap(800_000, 825_000),
            Ok(1)
        );
        assert_eq!(
            required_hardware_parts_for_repair_gap(800_000, 825_001),
            Ok(2)
        );
        assert!(required_hardware_parts_for_repair_gap(-1, 500_000).is_err());

        assert!(should_isolate_legacy_refine_surface(
            Phase4PlayabilityRuleModeV1::ActiveV1,
            "RefineCompound"
        ));
        assert!(!should_isolate_legacy_refine_surface(
            Phase4PlayabilityRuleModeV1::ActiveV1,
            "recipe.smelter.iron_ingot"
        ));
    }

    #[test]
    fn discrete_margin_bands_and_true_standby_posture_follow_lfo12_contract() {
        let mode = Phase4PlayabilityRuleModeV1::ActiveV1;
        let obs_legacy = AgentMarginObservationV1::derive(&AgentMarginObservationInputV1 {
            mode,
            survival_runway_ticks: Some(20),
            net_power_delta_per_tick: 4,
            candidate_action_or_recipe_id: "simulator.refine_compound",
            output_container_full: false,
            has_input_shortfall: false,
            power_affordable: true,
            idle_posture: IdlePostureV1::TrueStandby,
        });
        assert_eq!(obs_legacy.power_runway_band, PowerRunwayBandV1::Surplus);
        assert_eq!(
            obs_legacy.recipe_margin_band,
            RecipeMarginBandV1::PoorPowerTradeoff
        );
        assert!(obs_legacy.legacy_refine_isolated);

        assert_eq!(
            classify_power_runway_band(Some(3), 2),
            PowerRunwayBandV1::StallImminent
        );
        assert_eq!(
            classify_power_runway_band(Some(8), -2),
            PowerRunwayBandV1::Deficit
        );
        assert_eq!(
            classify_power_runway_band(Some(8), 0),
            PowerRunwayBandV1::Tight
        );
        assert_eq!(
            classify_recipe_margin_band(false, true, false, true),
            RecipeMarginBandV1::OutputBackpressured
        );
        assert_eq!(
            classify_recipe_margin_band(false, false, true, true),
            RecipeMarginBandV1::InputShortfall
        );
        assert_eq!(
            classify_recipe_margin_band(false, false, false, true),
            RecipeMarginBandV1::Ready
        );

        assert_eq!(
            resolve_idle_wait_directive(mode, IdlePostureV1::TrueStandby, PowerRunwayBandV1::Tight),
            WaitResolutionDirectiveV1::HoldTrueStandby {
                emit_stall_dilemma: false
            }
        );
        assert_eq!(
            resolve_idle_wait_directive(
                mode,
                IdlePostureV1::TrueStandby,
                PowerRunwayBandV1::StallImminent
            ),
            WaitResolutionDirectiveV1::HoldTrueStandby {
                emit_stall_dilemma: true
            }
        );
        assert_eq!(
            resolve_idle_wait_directive(
                mode,
                IdlePostureV1::TrickleHarvest,
                PowerRunwayBandV1::Surplus
            ),
            WaitResolutionDirectiveV1::RewriteToMinimalHarvest { max_amount: 1 }
        );
    }
}
