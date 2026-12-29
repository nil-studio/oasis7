use oasis7_agent_api::phase4_playability_escort::{
    IdlePostureV1, Phase4PlayabilityRuleModeV1, PowerRunwayBandV1, RecipeMarginBandV1,
};

use super::*;

#[test]
fn phase4_escort_isolates_legacy_refine_and_respects_depleted_site_guardrails() {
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
    let (active_out, note) =
        active_behavior.apply_action_guardrails(refine_action.clone(), Some(&obs));
    assert!(!matches!(active_out, Action::RefineCompound { .. }));
    assert!(
        note.unwrap_or_default()
            .contains("isolated legacy negative-power refine_compound")
    );

    // Mark visible site (loc-2 in make_observation) as depleted with active cooldown -> replacement must NOT mine loc-2!
    let mut single_site_obs = make_observation();
    single_site_obs
        .visible_locations
        .retain(|loc| loc.location_id == "loc-2");
    active_behavior
        .depleted_mine_location_cooldowns
        .insert("loc-2".to_string(), single_site_obs.time + 20);
    active_behavior
        .known_compound_availability_by_location
        .insert("loc-2".to_string(), 0);
    let (depleted_out, depleted_note) =
        active_behavior.apply_action_guardrails(refine_action, Some(&single_site_obs));
    assert!(
        matches!(depleted_out, Action::HarvestRadiation { .. }),
        "depleted site refine replacement must fall back to harvest_radiation, got {depleted_out:?}"
    );
    assert!(depleted_note.unwrap_or_default().contains("cooldown"));

    let margin =
        active_behavior.derive_agent_margin_observation(&obs, "refine_compound", 4, false, false);
    assert_eq!(
        margin.recipe_margin_band,
        RecipeMarginBandV1::PoorPowerTradeoff
    );
    assert!(margin.legacy_refine_isolated);
}

#[test]
fn phase4_escort_true_standby_steps_execute_until_within_bounds_and_interrupts_on_until() {
    let obs = make_observation();
    let mut legacy_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"execute_until","action":{"decision":"wait_ticks","ticks":100},"until":{"event":"new_visible_agent"},"max_ticks":3}"#.to_string(),
        ]),
    );
    assert!(matches!(
        legacy_behavior.decide(&obs),
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 1, .. })
    ));

    // Bounded max_ticks=3 with nested wait_ticks(100): must step 1 tick at a time (Wait) and wake on tick 4!
    let mut standby_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"execute_until","action":{"decision":"wait_ticks","ticks":100},"until":{"event":"new_visible_agent"},"max_ticks":3}"#.to_string(),
            r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        ]),
    )
    .with_phase4_playability_escort(
        Phase4PlayabilityRuleModeV1::ActiveV1,
        IdlePostureV1::TrueStandby,
    );
    assert_eq!(standby_behavior.decide(&obs), AgentDecision::Wait);
    assert_eq!(standby_behavior.decide(&obs), AgentDecision::Wait);
    assert_eq!(standby_behavior.decide(&obs), AgentDecision::Wait);
    // Tick 4: max_ticks=3 reached -> wakes LLM for next turn!
    assert!(matches!(
        standby_behavior.decide(&obs),
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 5, .. })
    ));

    // Early interrupt on `new_visible_agent` during standby tick 2:
    let mut interrupt_behavior = LlmAgentBehavior::new(
        "agent-1",
        base_config(),
        SequenceMockClient::new(vec![
            r#"{"decision":"execute_until","action":{"decision":"wait_ticks","ticks":100},"until":{"event":"new_visible_agent"},"max_ticks":5}"#.to_string(),
            r#"{"decision":"harvest_radiation","max_amount":4}"#.to_string(),
        ]),
    )
    .with_phase4_playability_escort(
        Phase4PlayabilityRuleModeV1::ActiveV1,
        IdlePostureV1::TrueStandby,
    );
    assert_eq!(interrupt_behavior.decide(&obs), AgentDecision::Wait);
    let mut agent_arrived_obs = make_observation();
    agent_arrived_obs.visible_agents.push(ObservedAgent {
        agent_id: "agent-2".to_string(),
        location_id: "loc-1".to_string(),
        pos: GeoPos::new(100, 0, 0),
        distance_cm: 100,
    });
    assert!(matches!(
        interrupt_behavior.decide(&agent_arrived_obs),
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 4, .. })
    ));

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
}
