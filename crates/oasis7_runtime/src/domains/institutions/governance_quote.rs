use std::collections::BTreeMap;

use super::gameplay_tally::TallyChoice;
use crate::GovernanceProposalStatus;
use crate::world::World;

const GOVERNANCE_VOTE_QUOTE_MISSING: &str = "governance_vote_quote_missing";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GovernanceVoteQuote {
    pub proposal_id: String,
    pub proposal_topic: String,
    pub actor_id: String,
    pub action_kind: String,
    pub closes_at_tick: u64,
    pub ticks_remaining: u64,
    pub current_quorum_weight: u64,
    pub required_quorum_weight: u64,
    pub current_pass_bps: u16,
    pub required_pass_bps: u16,
    pub actor_vote_weight: u32,
    pub vote_swing_potential: u32,
    pub likely_outcome_before_action: String,
    pub likely_outcome_after_action: String,
    pub affected_rule_or_priority: String,
    pub world_change_if_passed: String,
    pub cost_or_cooldown_if_failed: String,
    pub recommended_governance_action: String,
    pub why_this_vote_matters: String,
}

impl World {
    pub fn governance_vote_quote(
        &self,
        proposal_key: &str,
        actor_id: &str,
        option: &str,
        weight: u32,
    ) -> Result<GovernanceVoteQuote, &'static str> {
        let Some(proposal) = self.state.governance_proposals.get(proposal_key) else {
            return Err(GOVERNANCE_VOTE_QUOTE_MISSING);
        };
        if proposal.status != GovernanceProposalStatus::Open
            || proposal.closes_at <= self.state.time
            || actor_id.trim().is_empty()
            || option.trim().is_empty()
            || weight == 0
            || !proposal.options.iter().any(|candidate| candidate == option)
        {
            return Err(GOVERNANCE_VOTE_QUOTE_MISSING);
        }
        if !self.state.agents.contains_key(actor_id)
            || self
                .state
                .governance_effective_vote_weight_for_agent(proposal, actor_id, weight)
                .is_err()
        {
            return Err(GOVERNANCE_VOTE_QUOTE_MISSING);
        }

        let vote_state = self.state.governance_votes.get(proposal_key);
        let empty = BTreeMap::new();
        let current_tallies = vote_state.map_or(&empty, |state| &state.tallies);
        let current_total = vote_state.map(|state| state.total_weight).unwrap_or(0);
        let previous_ballot = vote_state.and_then(|state| state.votes_by_agent.get(actor_id));
        let current_option_weight = current_tallies.get(option).copied().unwrap_or(0);
        let previous_weight = previous_ballot.map_or(0, |b| u64::from(b.weight));
        let projected_total = current_total
            .saturating_sub(previous_weight)
            .saturating_add(u64::from(weight));
        let outcomes = self.council_vote_outcomes(
            crate::DomainEvent::GovernanceVoteCast {
                voter_agent_id: actor_id.into(),
                proposal_key: proposal_key.into(),
                option: option.into(),
                weight,
            },
            proposal.closes_at,
            [current_total, projected_total],
        )?;
        let (likely_outcome_before_action, likely_outcome_after_action, projected_option_weight) =
            if let Some([before, after]) = outcomes {
                // Only display arithmetic stays here. The guest selects the winner
                // and decides quorum and threshold for both snapshots.
                let label = |passed| if passed { "passed" } else { "rejected" };
                let replaced = if previous_ballot.is_some_and(|b| b.option == option) {
                    previous_weight
                } else {
                    0
                };
                (
                    label(before),
                    label(after),
                    current_option_weight
                        .saturating_sub(replaced)
                        .saturating_add(u64::from(weight)),
                )
            } else {
                let (projected, total) = project_vote(
                    current_tallies.clone(),
                    current_total,
                    previous_ballot.map(|ballot| (ballot.option.as_str(), ballot.weight)),
                    option,
                    weight,
                );
                let native = |tallies: &BTreeMap<String, u64>, total| {
                    likely_outcome(
                        tallies,
                        total,
                        option,
                        proposal.quorum_weight,
                        proposal.pass_threshold_bps,
                    )
                };
                (
                    native(current_tallies, current_total),
                    native(&projected, total),
                    projected.get(option).copied().unwrap_or(0),
                )
            };
        let current_pass_bps = pass_bps(current_option_weight, current_total);
        let projected_pass_bps = pass_bps(projected_option_weight, projected_total);
        let vote_swing_potential = previous_ballot
            .map(|ballot| ballot.weight.abs_diff(weight))
            .unwrap_or(weight);
        let action_kind = if previous_ballot.is_some() {
            "recast_governance_vote"
        } else {
            "cast_governance_vote"
        };
        let (recommended_governance_action, why_this_vote_matters) = if likely_outcome_before_action
            != likely_outcome_after_action
        {
            (
                "cast_vote",
                format!(
                    "This vote changes the likely outcome from {likely_outcome_before_action} to {likely_outcome_after_action}."
                ),
            )
        } else if projected_total < proposal.quorum_weight {
            let shortfall = proposal.quorum_weight.saturating_sub(projected_total);
            (
                "seek_quorum",
                format!("quorum remains short by {shortfall} projected vote weight."),
            )
        } else {
            (
                "cast_vote",
                format!(
                    "Projected pass support is {projected_pass_bps} bps against the required {} bps.",
                    proposal.pass_threshold_bps
                ),
            )
        };

        Ok(GovernanceVoteQuote {
            proposal_id: proposal.proposal_key.clone(),
            proposal_topic: proposal.title.clone(),
            actor_id: actor_id.to_string(),
            action_kind: action_kind.to_string(),
            closes_at_tick: proposal.closes_at,
            ticks_remaining: proposal.closes_at.saturating_sub(self.state.time),
            current_quorum_weight: current_total,
            required_quorum_weight: proposal.quorum_weight,
            current_pass_bps,
            required_pass_bps: proposal.pass_threshold_bps,
            actor_vote_weight: weight,
            vote_swing_potential,
            likely_outcome_before_action: likely_outcome_before_action.to_string(),
            likely_outcome_after_action: likely_outcome_after_action.to_string(),
            affected_rule_or_priority: proposal.title.clone(),
            world_change_if_passed: proposal.description.clone(),
            cost_or_cooldown_if_failed:
                "No governance action cost or cooldown is defined for this proposal.".to_string(),
            recommended_governance_action: recommended_governance_action.to_string(),
            why_this_vote_matters,
        })
    }
}

fn project_vote(
    mut tallies: BTreeMap<String, u64>,
    total_weight: u64,
    previous_ballot: Option<(&str, u32)>,
    option: &str,
    weight: u32,
) -> (BTreeMap<String, u64>, u64) {
    let mut projected_total = total_weight;
    if let Some((previous_option, previous_weight)) = previous_ballot {
        if let Some(tally) = tallies.get_mut(previous_option) {
            *tally = tally.saturating_sub(u64::from(previous_weight));
            if *tally == 0 {
                tallies.remove(previous_option);
            }
        }
        projected_total = projected_total.saturating_sub(u64::from(previous_weight));
    }
    *tallies.entry(option.to_string()).or_default() += u64::from(weight);
    projected_total = projected_total.saturating_add(u64::from(weight));
    (tallies, projected_total)
}

fn pass_bps(option_weight: u64, total_weight: u64) -> u16 {
    if total_weight == 0 {
        return 0;
    }
    let bps = u128::from(option_weight)
        .saturating_mul(10_000)
        .saturating_div(u128::from(total_weight));
    u16::try_from(bps).unwrap_or(u16::MAX)
}

fn likely_outcome(
    tallies: &BTreeMap<String, u64>,
    total_weight: u64,
    quoted_option: &str,
    quorum_weight: u64,
    pass_threshold_bps: u16,
) -> &'static str {
    let mut choice = TallyChoice::default();
    for (option, &weight) in tallies {
        choice.observe(option, weight);
    }
    let (winner, _, passed) = choice.finish(quorum_weight, pass_threshold_bps, total_weight);
    // A quote describes the requested option even if a different option passes.
    if passed && winner == Some(quoted_option) {
        "passed"
    } else {
        "rejected"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recast_replaces_ballot_without_double_counting() {
        let tallies = BTreeMap::from([("yes".to_owned(), 5), ("no".to_owned(), 3)]);
        assert_eq!(likely_outcome(&tallies, 8, "no", 8, 6000), "rejected");
        let (next, total) = project_vote(tallies, 8, Some(("yes", 2)), "no", 4);
        assert_eq!(next["yes"], 3);
        assert_eq!(next["no"], 7);
        assert_eq!(total, 10);
        assert_eq!(likely_outcome(&next, total, "no", 8, 6000), "passed");
    }

    #[test]
    fn vote_quote_uses_exact_quorum_and_pass_threshold() {
        assert_eq!(pass_bps(0, 0), 0);
        assert_eq!(pass_bps(2, 3), 6666);
        let tallies = BTreeMap::from([("yes".to_owned(), 6), ("no".to_owned(), 4)]);
        assert_eq!(likely_outcome(&tallies, 10, "yes", 10, 6000), "passed");
        assert_eq!(likely_outcome(&tallies, 10, "yes", 11, 6000), "rejected");
        assert_eq!(likely_outcome(&tallies, 10, "yes", 10, 6001), "rejected");
        assert_eq!(likely_outcome(&tallies, 10, "no", 10, 4000), "rejected");
    }

    #[test]
    fn vote_quote_requires_votes_and_the_quoted_option_to_win_ties() {
        assert_eq!(likely_outcome(&BTreeMap::new(), 0, "a", 0, 0), "rejected");
        let zero = BTreeMap::from([("a".to_owned(), 0)]);
        assert_eq!(likely_outcome(&zero, 0, "a", 0, 0), "rejected");
        let tied = BTreeMap::from([("b".to_owned(), 5), ("a".to_owned(), 5)]);
        assert_eq!(likely_outcome(&tied, 10, "a", 10, 5000), "passed");
        assert_eq!(likely_outcome(&tied, 10, "b", 10, 5000), "rejected");
    }
}
