use crate::simulator_archive::persist::{PlayerGameplayGoalKind, PlayerGameplaySnapshot};

/// Labels describe the presentation lane; absent domain evidence stays unknown.
/// Display text and goal labels never establish sponsorship or executable recovery.
pub(super) fn apply_small_player_lane_truth(gameplay: &mut PlayerGameplaySnapshot) {
    gameplay.small_player_lane_id.get_or_insert_with(|| {
        match gameplay.goal_kind {
            PlayerGameplayGoalKind::CreateFirstWorldFeedback => "unclassified",
            PlayerGameplayGoalKind::ChooseMidLoopPath => "regional_specialist",
            _ => "local_operator",
        }
        .into()
    });
    gameplay.leverage_class.get_or_insert_with(|| {
        match gameplay.goal_kind {
            PlayerGameplayGoalKind::RecoverCapability => "repair_elasticity",
            PlayerGameplayGoalKind::ChooseFirstExpansionTradeoff => {
                "regional_specialization_option"
            }
            PlayerGameplayGoalKind::ChooseMidLoopPath => "local_bargaining_position",
            PlayerGameplayGoalKind::CreateFirstWorldFeedback => "unclassified",
            _ => "throughput_only",
        }
        .into()
    });
    gameplay
        .major_power_dependency_status
        .get_or_insert_with(|| "unverified".into());
    gameplay
        .requires_major_power_sponsorship
        .get_or_insert_with(|| "unverified".into());
    gameplay
        .recovery_path_kind
        .get_or_insert_with(|| "unverified".into());
    gameplay.recovery_path_detail.get_or_insert_with(||
        "Recovery requires current canonical action and authority evidence; unsupported options remain unknown.".into());
    gameplay.grind_only_flag = gameplay.same_loop_repeat_count >= 3
        && matches!(
            gameplay.leverage_class.as_deref(),
            Some("throughput_only" | "unclassified")
        );
    let charter_verified = gameplay.recent_feedback.as_ref().is_some_and(|fb| {
        fb.action.starts_with("fulfill_regional_charter:") && fb.delta_event_seq > 0
    });
    apply_charter_lane_progression(gameplay, charter_verified);
}

fn resolve_charter_lane_upgrade(
    current_leverage: Option<&str>,
    charter_verified: bool,
) -> Option<&'static str> {
    if charter_verified
        && matches!(
            current_leverage,
            None | Some("throughput_only" | "unclassified")
        )
    {
        Some(oasis7_world_state::regional_charter_sink::CHARTER_LANE_STATUS_VERIFIED)
    } else {
        None
    }
}

/// Upgrades lane classification when settled regional charter evidence is verified.
pub(super) fn apply_charter_lane_progression(
    gameplay: &mut PlayerGameplaySnapshot,
    charter_verified: bool,
) {
    if !charter_verified {
        return;
    }
    if let Some(status) = resolve_charter_lane_upgrade(gameplay.leverage_class.as_deref(), true) {
        gameplay.leverage_class = Some(status.into());
    }
    gameplay.grind_only_flag = false;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charter_verified_upgrades_out_of_grind_only_flag() {
        assert_eq!(
            resolve_charter_lane_upgrade(Some("throughput_only"), false),
            None
        );
        assert_eq!(
            resolve_charter_lane_upgrade(Some("throughput_only"), true),
            Some("verified_charter_contribution")
        );
        assert_eq!(
            resolve_charter_lane_upgrade(Some("unclassified"), true),
            Some("verified_charter_contribution")
        );
        assert_eq!(
            resolve_charter_lane_upgrade(Some("repair_elasticity"), true),
            None
        );
    }
}
