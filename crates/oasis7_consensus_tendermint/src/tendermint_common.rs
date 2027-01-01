//! Shared Alg. 1 round-window, vote-capacity, lock/valid-round safety, and
//! quorum-evidence mechanics across Tendermint v1 and v2 state machines.
use std::collections::{BTreeMap, BTreeSet};

use crate::vote_tally::{TallyVote, ValidatorPowerLookup, VoteTally};

pub fn step_deadline_ms(
    now_ms: i64,
    timeout_ms: u64,
    range_err: &'static str,
    overflow_err: &'static str,
) -> Result<i64, String> {
    let timeout = i64::try_from(timeout_ms).map_err(|_| range_err.to_string())?;
    now_ms
        .checked_add(timeout)
        .ok_or_else(|| overflow_err.to_string())
}

pub fn is_safe_to_prevote(
    locked_value: Option<&str>,
    locked_round: Option<u64>,
    block_id: &str,
    proposal_valid_round: Option<u64>,
) -> bool {
    locked_value.is_none()
        || locked_value == Some(block_id)
        || proposal_valid_round
            .zip(locked_round)
            .is_some_and(|(valid_round, locked_round)| valid_round >= locked_round)
}

pub fn validate_local_prevote_safety(
    proposal_valid_round: Option<Option<u64>>,
    locked_value: Option<&str>,
    locked_round: Option<u64>,
    block_id: &str,
) -> Result<(), String> {
    let valid_round = proposal_valid_round
        .ok_or_else(|| "local BFT prevote has no validated proposal".to_string())?;
    if !is_safe_to_prevote(locked_value, locked_round, block_id, valid_round) {
        return Err("local BFT prevote violates the lock/valid-round rule".into());
    }
    Ok(())
}

pub fn validate_local_precommit_lock(
    has_proposal: bool,
    locked_value: Option<&str>,
    locked_round: Option<u64>,
    block_id: &str,
    vote_round: u64,
) -> Result<(), String> {
    if locked_value != Some(block_id) || locked_round != Some(vote_round) || !has_proposal {
        return Err("local BFT precommit lacks the current-round lock".into());
    }
    Ok(())
}

pub fn ensure_cached_vote_capacity<K, V, Val, const MAX_EQUIVOCATIONS: usize>(
    votes: &BTreeMap<K, VoteTally<V, Val, MAX_EQUIVOCATIONS>>,
    slot: &K,
    vote: &V,
    max_cached_votes: usize,
) -> Result<(), String>
where
    K: Ord,
    V: TallyVote<Val> + Clone + PartialEq,
    Val: Ord + Clone,
{
    let cached = votes.values().try_fold(0usize, |total, tally| {
        total
            .checked_add(tally.message_count())
            .ok_or_else(|| "BFT cached vote count overflow".to_string())
    })?;
    let growth = votes.get(slot).map_or(1, |tally| tally.growth_for(vote));
    if cached
        .checked_add(growth)
        .is_none_or(|count| count > max_cached_votes)
    {
        return Err("BFT cached vote capacity exceeded".into());
    }
    Ok(())
}

pub fn try_ensure_cached_proposal_capacity<P>(
    proposals: &BTreeMap<u64, P>,
    new_bytes: usize,
    max_bytes: usize,
    mut bytes_of: impl FnMut(&P) -> Result<usize, String>,
) -> Result<(), String> {
    let cached = proposals.values().try_fold(0usize, |total, proposal| {
        total
            .checked_add(bytes_of(proposal)?)
            .ok_or_else(|| "BFT cached proposal byte count overflow".to_string())
    })?;
    if cached
        .checked_add(new_bytes)
        .is_none_or(|bytes| bytes > max_bytes)
    {
        return Err("BFT cached proposal byte capacity exceeded".into());
    }
    Ok(())
}

pub fn ensure_cached_proposal_capacity<P>(
    proposals: &BTreeMap<u64, P>,
    new_bytes: usize,
    max_bytes: usize,
    bytes_of: fn(&P) -> usize,
) -> Result<(), String> {
    try_ensure_cached_proposal_capacity(proposals, new_bytes, max_bytes, |p| Ok(bytes_of(p)))
}

pub struct FutureRoundWindow {
    pub max_rounds_per_height: u64,
    pub max_tracked_rounds: u64,
    pub future_round_quorum: u64,
}

pub fn record_future_round_voter<S: ValidatorPowerLookup>(
    future_round_voters: &mut BTreeMap<u64, BTreeSet<String>>,
    set: &S,
    current_round: u64,
    round: u64,
    validator_id: &str,
    window: FutureRoundWindow,
) -> Result<bool, String> {
    if round <= current_round {
        return Ok(false);
    }
    if round > window.max_rounds_per_height {
        return Err(
            "BFT per-height round capacity exceeded; stop and preserve signer state".into(),
        );
    }
    if round.saturating_sub(current_round) > window.max_tracked_rounds {
        return Err("BFT future message round exceeds bounded window".into());
    }
    let voters = future_round_voters.entry(round).or_default();
    voters.insert(validator_id.to_string());
    let power = voters.iter().try_fold(0u64, |sum, id| {
        sum.checked_add(
            set.voting_power(id)
                .ok_or_else(|| "BFT future-round set contains an unknown validator".to_string())?,
        )
        .ok_or_else(|| "BFT future-round voting power overflow".to_string())
    })?;
    Ok(power >= window.future_round_quorum)
}

pub fn validate_round_advance_target(
    current_round: u64,
    target_round: u64,
    max_tracked_rounds: u64,
    max_rounds_per_height: u64,
) -> Result<bool, String> {
    if target_round <= current_round {
        return Ok(false);
    }
    if target_round - current_round > max_tracked_rounds {
        return Err("BFT target round exceeds bounded window".into());
    }
    if target_round > max_rounds_per_height {
        return Err(
            "BFT per-height round capacity exceeded; stop and preserve signer state".into(),
        );
    }
    Ok(true)
}

pub struct RoundWindowCaches<'a, P, Phase, Vote, Tally> {
    pub proposals: &'a mut BTreeMap<u64, P>,
    pub votes: &'a mut BTreeMap<(u64, Phase), Tally>,
    pub local_votes: &'a mut BTreeMap<(u64, Phase), Vote>,
    pub commit_emitted: &'a mut BTreeSet<(u64, String)>,
    pub future_round_voters: &'a mut BTreeMap<u64, BTreeSet<String>>,
}

pub fn prune_round_window_state<P, Phase: Ord, Vote, Tally>(
    target_round: u64,
    max_tracked_rounds: u64,
    caches: RoundWindowCaches<'_, P, Phase, Vote, Tally>,
) {
    let minimum_round = target_round.saturating_sub(max_tracked_rounds);
    caches.proposals.retain(|round, _| *round >= minimum_round);
    caches.votes.retain(|(round, _), _| *round >= minimum_round);
    caches
        .local_votes
        .retain(|(round, _), _| *round >= minimum_round);
    caches
        .commit_emitted
        .retain(|(round, _)| *round >= minimum_round);
    caches
        .future_round_voters
        .retain(|round, _| *round >= target_round);
}

pub struct QuorumVoteErrorLabels {
    pub mismatch: &'static str,
    pub duplicate_signer: &'static str,
    pub insufficient_quorum: &'static str,
}

pub fn verify_distinct_quorum_votes<V, Val, S, const MAX_EQUIVOCATIONS: usize>(
    votes: &[V],
    set: &S,
    target_value: &Val,
    quorum_power: u64,
    labels: QuorumVoteErrorLabels,
    mut check_and_authenticate: impl FnMut(&V) -> Result<bool, String>,
) -> Result<(), String>
where
    V: TallyVote<Val> + Clone + PartialEq,
    Val: Ord + Clone,
    S: ValidatorPowerLookup,
{
    let mut tally = VoteTally::<V, Val, MAX_EQUIVOCATIONS>::new();
    let mut seen_signers = BTreeSet::new();
    for vote in votes {
        if !check_and_authenticate(vote)? {
            return Err(labels.mismatch.into());
        }
        if !seen_signers.insert(vote.validator_id()) {
            return Err(labels.duplicate_signer.into());
        }
        tally.insert(vote.clone())?;
    }
    if tally.power_for(set, target_value)? < quorum_power {
        return Err(labels.insufficient_quorum.into());
    }
    Ok(())
}

pub fn expected_proposer_in_window(
    round_proposers: &BTreeMap<u64, String>,
    current_round: u64,
    target_round: u64,
    max_tracked_rounds: u64,
    max_rounds_per_height: u64,
    mut advance_next: impl FnMut() -> Result<String, String>,
) -> Result<String, String> {
    if target_round > max_rounds_per_height {
        return Err("BFT per-height round capacity exceeded".into());
    }
    if let Some(proposer) = round_proposers.get(&target_round) {
        return Ok(proposer.clone());
    }
    if target_round < current_round
        || target_round.saturating_sub(current_round) > max_tracked_rounds
    {
        return Err("BFT proposer round is outside the retained window".into());
    }
    let mut selected = None;
    let mut next = current_round;
    while next < target_round {
        next = next
            .checked_add(1)
            .ok_or_else(|| "BFT proposer round overflow".to_string())?;
        selected = Some(advance_next()?);
    }
    selected.ok_or_else(|| "BFT proposer round has no selected proposer".into())
}

pub fn has_unique_quorum_power<V, Val, S, const MAX_EQUIVOCATIONS: usize>(
    tally: Option<&VoteTally<V, Val, MAX_EQUIVOCATIONS>>,
    set: &S,
    quorum_power: u64,
) -> Result<bool, String>
where
    V: TallyVote<Val> + Clone + PartialEq,
    Val: Ord + Clone,
    S: ValidatorPowerLookup,
{
    let Some(tally) = tally else {
        return Ok(false);
    };
    Ok(tally.unique_power(set)? >= quorum_power)
}

pub fn distinct_quorum_values<V, Val, S, const MAX_EQUIVOCATIONS: usize>(
    tally: &VoteTally<V, Val, MAX_EQUIVOCATIONS>,
    set: &S,
    quorum_power: u64,
) -> Result<Vec<Val>, String>
where
    V: TallyVote<Val> + Clone + PartialEq,
    Val: Ord + Clone,
    S: ValidatorPowerLookup,
{
    let values: BTreeSet<Val> = tally.votes().map(|vote| vote.value().clone()).collect();
    let mut reached = Vec::new();
    for value in values {
        if tally.power_for(set, &value)? >= quorum_power {
            reached.push(value);
        }
    }
    Ok(reached)
}

pub fn check_local_vote_intent_slot<Phase: Ord + Copy, V, Val: PartialEq>(
    validator_id: &str,
    local_validator_id: &str,
    slot: (u64, Phase),
    current_round: u64,
    local_votes: &BTreeMap<(u64, Phase), V>,
    value: &Val,
    vote_value: impl Fn(&V) -> &Val,
) -> Result<bool, String> {
    if validator_id != local_validator_id {
        return Err("BFT vote intent validator is not the local signer".into());
    }
    if slot.0 != current_round {
        return Err("BFT local signing intent must target the current round".into());
    }
    if let Some(existing) = local_votes.get(&slot) {
        if vote_value(existing) != value {
            return Err("BFT local signing slot already contains a different value".into());
        }
        return Ok(false);
    }
    Ok(true)
}

pub fn record_local_vote_slot<Phase: Ord + Copy, V: Clone + PartialEq>(
    local_validator_id: &str,
    current_round: u64,
    vote_validator_id: &str,
    vote_round: u64,
    slot: (u64, Phase),
    local_votes: &mut BTreeMap<(u64, Phase), V>,
    vote: &V,
) -> Result<(), String> {
    if vote_validator_id != local_validator_id || vote_round != current_round {
        return Err("local BFT vote identity or round is not current".into());
    }
    if let Some(previous) = local_votes.get(&slot) {
        if previous != vote {
            return Err("BFT local signing slot conflicts with persisted vote".into());
        }
    } else {
        local_votes.insert(slot, vote.clone());
    }
    Ok(())
}

pub fn validate_proposal_window_and_proposer(
    proposal_height: u64,
    current_height: u64,
    proposal_round: u64,
    current_round: u64,
    max_tracked_rounds: u64,
    proposer_id: &str,
    expected_proposer: &str,
) -> Result<(), String> {
    if proposal_height != current_height {
        return Err("BFT proposal height is not current".into());
    }
    if proposal_round > current_round
        && proposal_round.saturating_sub(current_round) > max_tracked_rounds
    {
        return Err("BFT proposal round exceeds bounded window".into());
    }
    if expected_proposer != proposer_id {
        return Err("BFT proposal does not come from deterministic proposer".into());
    }
    Ok(())
}
