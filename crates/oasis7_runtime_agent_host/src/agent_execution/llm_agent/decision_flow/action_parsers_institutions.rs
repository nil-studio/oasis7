//! Model input normalization for declarations, proposals and votes.
//! Defaults and error precedence are specific to this adapter.
use super::*;
use oasis7_runtime::domains::institutions::action_input_limits::{
    GOVERNANCE_MAX_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_VOTE_WEIGHT,
    GOVERNANCE_MAX_VOTING_WINDOW_TICKS, GOVERNANCE_MIN_PASS_THRESHOLD_BPS,
    GOVERNANCE_MIN_VOTING_WINDOW_TICKS, WAR_MAX_INTENSITY,
};

pub(super) fn parse_action(
    decision: &str,
    parsed: &LlmDecisionPayload,
    agent_id: &str,
) -> Option<Result<Action, String>> {
    match decision {
        "declare_war" => Some(parse_declare_war(parsed, agent_id)),
        "open_governance_proposal" => Some(parse_open_governance_proposal(parsed, agent_id)),
        "cast_governance_vote" => Some(parse_cast_governance_vote(parsed, agent_id)),
        _ => None,
    }
}

fn parse_declare_war(parsed: &LlmDecisionPayload, agent_id: &str) -> Result<Action, String> {
    let initiator_agent_id = parse_agent_identity_or_self(
        parsed.initiator_agent_id.as_deref(),
        "declare_war",
        "initiator_agent_id",
        agent_id,
    )?;
    let war_id = parse_required_text(parsed.war_id.as_deref(), "declare_war", "war_id")?;
    let aggressor_alliance_id = parse_required_text(
        parsed.aggressor_alliance_id.as_deref(),
        "declare_war",
        "aggressor_alliance_id",
    )?;
    let defender_alliance_id = parse_required_text(
        parsed.defender_alliance_id.as_deref(),
        "declare_war",
        "defender_alliance_id",
    )?;
    let objective = parse_required_text(parsed.objective.as_deref(), "declare_war", "objective")?;
    let intensity = parsed.intensity.unwrap_or(1);
    if intensity == 0 {
        return Err("declare_war intensity must be > 0".to_string());
    }
    if intensity > WAR_MAX_INTENSITY {
        return Err(format!(
            "declare_war intensity exceeds max {}",
            WAR_MAX_INTENSITY
        ));
    }

    Ok(Action::DeclareWar {
        initiator_agent_id,
        war_id,
        aggressor_alliance_id,
        defender_alliance_id,
        objective,
        intensity,
    })
}

fn parse_open_governance_proposal(
    parsed: &LlmDecisionPayload,
    agent_id: &str,
) -> Result<Action, String> {
    let proposer_agent_id = parse_agent_identity_or_self(
        parsed.proposer_agent_id.as_deref(),
        "open_governance_proposal",
        "proposer_agent_id",
        agent_id,
    )?;
    let proposal_key = parse_required_text(
        parsed.proposal_key.as_deref(),
        "open_governance_proposal",
        "proposal_key",
    )?;
    let title = parse_required_text(parsed.title.as_deref(), "open_governance_proposal", "title")?;
    let description = parse_required_text(
        parsed.description.as_deref(),
        "open_governance_proposal",
        "description",
    )?;
    let options = parse_required_text_list(
        parsed.options.as_deref(),
        "open_governance_proposal",
        "options",
    )?;
    let voting_window_ticks = parsed.voting_window_ticks.unwrap_or(32);
    if !(GOVERNANCE_MIN_VOTING_WINDOW_TICKS..=GOVERNANCE_MAX_VOTING_WINDOW_TICKS)
        .contains(&voting_window_ticks)
    {
        return Err(format!(
            "open_governance_proposal voting_window_ticks must be within {}..={}",
            GOVERNANCE_MIN_VOTING_WINDOW_TICKS, GOVERNANCE_MAX_VOTING_WINDOW_TICKS
        ));
    }
    let quorum_weight = parsed.quorum_weight.unwrap_or(1);
    if quorum_weight == 0 {
        return Err("open_governance_proposal quorum_weight must be > 0".to_string());
    }
    let pass_threshold_bps = parsed.pass_threshold_bps.unwrap_or(6_000);
    if !(GOVERNANCE_MIN_PASS_THRESHOLD_BPS..=GOVERNANCE_MAX_PASS_THRESHOLD_BPS)
        .contains(&pass_threshold_bps)
    {
        return Err(format!(
            "open_governance_proposal pass_threshold_bps must be within {}..={}",
            GOVERNANCE_MIN_PASS_THRESHOLD_BPS, GOVERNANCE_MAX_PASS_THRESHOLD_BPS
        ));
    }

    let mut unique_options = BTreeSet::new();
    for option in options {
        unique_options.insert(option);
    }
    if unique_options.len() < 2 {
        return Err("open_governance_proposal requires at least 2 unique options".to_string());
    }

    Ok(Action::OpenGovernanceProposal {
        proposer_agent_id,
        proposal_key,
        title,
        description,
        options: unique_options.into_iter().collect(),
        voting_window_ticks,
        quorum_weight,
        pass_threshold_bps,
    })
}

fn parse_cast_governance_vote(
    parsed: &LlmDecisionPayload,
    agent_id: &str,
) -> Result<Action, String> {
    let voter_agent_id = parse_agent_identity_or_self(
        parsed.voter_agent_id.as_deref(),
        "cast_governance_vote",
        "voter_agent_id",
        agent_id,
    )?;
    let proposal_key = parse_required_text(
        parsed.proposal_key.as_deref(),
        "cast_governance_vote",
        "proposal_key",
    )?;
    let option = parse_required_text(parsed.option.as_deref(), "cast_governance_vote", "option")?;
    let weight = parsed.weight.unwrap_or(1);
    if weight == 0 {
        return Err("cast_governance_vote weight must be > 0".to_string());
    }
    if weight > GOVERNANCE_MAX_VOTE_WEIGHT {
        return Err(format!(
            "cast_governance_vote weight must be within 1..={}",
            GOVERNANCE_MAX_VOTE_WEIGHT
        ));
    }

    Ok(Action::CastGovernanceVote {
        voter_agent_id,
        proposal_key,
        option,
        weight,
    })
}
