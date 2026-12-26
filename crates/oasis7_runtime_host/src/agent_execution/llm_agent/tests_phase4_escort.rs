use oasis7_agent_api::phase4_playability_escort::{
    IdlePostureV1, Phase4PlayabilityRuleModeV1, PowerRunwayBandV1, RecipeMarginBandV1,
};

use super::*;

#[test]
fn phase4_escort_isolates_legacy_refine_only_when_active_v1() {
    let obs = make_observation();
    let legacy_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"refine_compound","compound_mass_g":1000}"#.to_string(),
        ]),
    );
    let refine_action = Action::RefineCompound {
        owner: ResourceOwner::Agent {
            agent_id: "agent-1".to_string(),
        },
        compound_mass_g: 1_000,
    };
    let (legacy_out, _) =
        legacy_behavior.apply_action_guardrails(refine_action.clone(), Some(&obs));
    assert!(matches!(legacy_out, Action::RefineCompound { .. }));

    let mut active_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"refine_compound","compound_mass_g":1000}"#.to_string(),
        ]),
    )
    .with_phase4_playability_escort(
        Phase4PlayabilityRuleModeV1::ActiveV1,
        IdlePostureV1::TrueStandby,
    );
    let (active_out, note) = active_behavior.apply_action_guardrails(refine_action, Some(&obs));
    assert!(!matches!(active_out, Action::RefineCompound { .. }));
    assert!(
        note.unwrap_or_default()
            .contains("isolated legacy negative-power refine_compound")
    );

    let margin =
        active_behavior.derive_agent_margin_observation(&obs, "refine_compound", 4, false, false);
    assert_eq!(
        margin.recipe_margin_band,
        RecipeMarginBandV1::PoorPowerTradeoff
    );
    assert!(margin.legacy_refine_isolated);

    let decided = active_behavior.decide(&obs);
    assert!(!matches!(
        decided,
        AgentDecision::Act(Action::RefineCompound { .. })
    ));
}

#[test]
fn phase4_escort_true_standby_holds_execute_until_wait_without_harvest_rewrite() {
    let mut legacy_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"execute_until","action":{"decision":"wait_ticks","ticks":3},"until":{"event":"new_visible_agent"},"max_ticks":3}"#.to_string(),
        ]),
    );
    let obs = make_observation();
    assert!(matches!(
        legacy_behavior.decide(&obs),
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 1, .. })
    ));

    let mut standby_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"execute_until","action":{"decision":"wait_ticks","ticks":3},"until":{"event":"new_visible_agent"},"max_ticks":3}"#.to_string(),
        ]),
    )
    .with_phase4_playability_escort(
        Phase4PlayabilityRuleModeV1::ActiveV1,
        IdlePostureV1::TrueStandby,
    );
    let held = standby_behavior.decide(&obs);
    assert_eq!(held, AgentDecision::WaitTicks(3));

    let mut low_power_obs = make_observation();
    low_power_obs.self_resources = ResourceStock::default();
    let _ = low_power_obs
        .self_resources
        .add(ResourceKind::Electricity, 2);
    let low_margin = standby_behavior.derive_agent_margin_observation(
        &low_power_obs,
        "recipe.smelter.iron_ingot",
        0,
        false,
        false,
    );
    assert_eq!(
        low_margin.power_runway_band,
        PowerRunwayBandV1::StallImminent
    );
    let (low_wait, stall_note) =
        standby_behavior.apply_decision_guardrails(AgentDecision::Wait, &low_power_obs);
    assert_eq!(low_wait, AgentDecision::Wait);
    assert!(stall_note.unwrap_or_default().contains("stall_imminent"));
}
