//! Pin the existing model input contract independently of its shared limits.
use super::super::parse_llm_decision_value_with_error;
use crate::agent::AgentDecision;
use oasis7_simulator::Action;
use serde_json::{Value, json};

fn accepts(value: Value, action: Action) {
    assert_eq!(
        parse_llm_decision_value_with_error(value, "agent-1", false),
        (AgentDecision::Act(action), None)
    );
}

fn rejects(value: Value, message: &str) {
    assert_eq!(
        parse_llm_decision_value_with_error(value, "agent-1", false),
        (AgentDecision::Wait, Some(message.to_owned()))
    );
}

fn proposal() -> Value {
    json!({
        "decision": "open_governance_proposal",
        "proposal_key": " power ", "title": "Power", "description": "Tax",
        "options": ["yes", " no ", "yes"]
    })
}

#[test]
fn proposal_preserves_defaults_normalization_and_inclusive_limits() {
    for (window, threshold) in [(32, 6_000), (1, 5_000), (1_440, 10_000)] {
        let mut input = proposal();
        if window != 32 {
            input["voting_window_ticks"] = json!(window);
            input["pass_threshold_bps"] = json!(threshold);
        }
        accepts(
            input,
            Action::OpenGovernanceProposal {
                proposer_agent_id: "agent-1".into(),
                proposal_key: "power".into(),
                title: "Power".into(),
                description: "Tax".into(),
                options: vec!["no".into(), "yes".into()],
                voting_window_ticks: window,
                quorum_weight: 1,
                pass_threshold_bps: threshold,
            },
        );
    }
}

#[test]
fn proposal_reports_the_first_invalid_field() {
    let mut value = proposal();
    value["options"] = json!(["yes", "yes"]);
    value["quorum_weight"] = json!(0);
    value["pass_threshold_bps"] = json!(4_999);
    for window in [0, 1_441] {
        value["voting_window_ticks"] = json!(window);
        rejects(
            value.clone(),
            "open_governance_proposal voting_window_ticks must be within 1..=1440",
        );
    }
    value["voting_window_ticks"] = json!(1);
    rejects(
        value.clone(),
        "open_governance_proposal quorum_weight must be > 0",
    );
    value["quorum_weight"] = json!(1);
    for threshold in [4_999, 10_001] {
        value["pass_threshold_bps"] = json!(threshold);
        rejects(
            value.clone(),
            "open_governance_proposal pass_threshold_bps must be within 5000..=10000",
        );
    }
    value["pass_threshold_bps"] = json!(5_000);
    rejects(
        value,
        "open_governance_proposal requires at least 2 unique options",
    );
}

#[test]
fn vote_preserves_explicit_actor_without_certifying_eligibility() {
    let mut input = json!({
        "decision": " Cast_Governance_Vote ", "proposal_key": "power", "option": "yes"
    });
    for (actor, weight) in [("agent-1", 1), ("agent-2", 100)] {
        if actor == "agent-2" {
            input["voter_agent_id"] = json!("agent:agent-2");
            input["weight"] = json!(weight);
        }
        accepts(
            input.clone(),
            Action::CastGovernanceVote {
                voter_agent_id: actor.into(),
                proposal_key: "power".into(),
                option: "yes".into(),
                weight,
            },
        );
    }
    input["weight"] = json!(0);
    rejects(input.clone(), "cast_governance_vote weight must be > 0");
    input["weight"] = json!(101);
    rejects(
        input.clone(),
        "cast_governance_vote weight must be within 1..=100",
    );
    input["voter_agent_id"] = json!("location:site");
    rejects(
        input,
        "cast_governance_vote `voter_agent_id` must be self or agent:<id>",
    );
}

#[test]
fn war_keeps_the_same_intensity_errors_and_default() {
    let mut input = json!({
        "decision": "declare_war", "war_id": "w", "initiator_agent_id": "self",
        "aggressor_alliance_id": "a", "defender_alliance_id": "b", "objective": "expand"
    });
    for intensity in [1, 10] {
        if intensity == 10 {
            input["intensity"] = json!(intensity);
        }
        accepts(
            input.clone(),
            Action::DeclareWar {
                initiator_agent_id: "agent-1".into(),
                war_id: "w".into(),
                aggressor_alliance_id: "a".into(),
                defender_alliance_id: "b".into(),
                objective: "expand".into(),
                intensity,
            },
        );
    }
    input["intensity"] = json!(0);
    rejects(input.clone(), "declare_war intensity must be > 0");
    input["intensity"] = json!(11);
    rejects(input, "declare_war intensity exceeds max 10");
}

#[test]
fn invalid_known_actions_are_distinct_from_unknown_actions() {
    rejects(
        json!({"decision": "cast_governance_vote"}),
        "cast_governance_vote missing `proposal_key`",
    );
    rejects(
        json!({"decision": "buy_power", "buyer": "self", "seller": "agent:s", "amount": 0}),
        "buy_power requires positive amount",
    );
    rejects(
        json!({"decision": "unknown_vote"}),
        "unsupported decision: unknown_vote",
    );
}
