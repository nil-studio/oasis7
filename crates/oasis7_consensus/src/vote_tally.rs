use std::collections::{BTreeMap, BTreeSet};

use oasis7_bft_protocol::{
    BftVoteV1, BftVoteValueV1,
    v2::{BftVoteV2, BftVoteValueV2},
    v3::{BftVoteV3, BftVoteValueV3},
};
use oasis7_formal_protocol::bft::BftValidatorSetV2;

use crate::tendermint_v1::BftValidatorSetV1;

pub(crate) trait TallyVote<Val> {
    fn validator_id(&self) -> &str;
    fn value(&self) -> &Val;
}

impl TallyVote<BftVoteValueV1> for BftVoteV1 {
    fn validator_id(&self) -> &str {
        &self.validator_id
    }

    fn value(&self) -> &BftVoteValueV1 {
        &self.value
    }
}

impl TallyVote<BftVoteValueV2> for BftVoteV2 {
    fn validator_id(&self) -> &str {
        &self.validator_id
    }

    fn value(&self) -> &BftVoteValueV2 {
        &self.value
    }
}

impl TallyVote<BftVoteValueV3> for BftVoteV3 {
    fn validator_id(&self) -> &str {
        &self.validator_id
    }

    fn value(&self) -> &BftVoteValueV3 {
        &self.value
    }
}

pub(crate) trait ValidatorPowerLookup {
    fn voting_power(&self, validator_id: &str) -> Option<u64>;
}

impl ValidatorPowerLookup for BftValidatorSetV1 {
    fn voting_power(&self, validator_id: &str) -> Option<u64> {
        BftValidatorSetV1::voting_power(self, validator_id)
    }
}

impl ValidatorPowerLookup for BftValidatorSetV2 {
    fn voting_power(&self, validator_id: &str) -> Option<u64> {
        BftValidatorSetV2::voting_power(self, validator_id)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct VoteTally<V, Val, const MAX_EQUIVOCATIONS: usize> {
    votes: BTreeMap<(String, Val), V>,
    evidence: BTreeMap<String, (V, V)>,
}

impl<V, Val, const MAX_EQUIVOCATIONS: usize> VoteTally<V, Val, MAX_EQUIVOCATIONS> {
    pub(crate) fn new() -> Self {
        Self {
            votes: BTreeMap::new(),
            evidence: BTreeMap::new(),
        }
    }

    pub(crate) fn message_count(&self) -> usize {
        self.votes.len().saturating_add(self.evidence.len())
    }

    pub(crate) fn votes(&self) -> impl Iterator<Item = &V> {
        self.votes.values()
    }

    pub(crate) fn evidence(&self) -> impl Iterator<Item = &(V, V)> {
        self.evidence.values()
    }
}

impl<V, Val, const MAX_EQUIVOCATIONS: usize> VoteTally<V, Val, MAX_EQUIVOCATIONS>
where
    V: TallyVote<Val> + Clone + PartialEq,
    Val: Ord + Clone,
{
    pub(crate) fn insert(&mut self, vote: V) -> Result<bool, String> {
        let validator_id = vote.validator_id();
        let key = (validator_id.to_string(), vote.value().clone());
        if let Some(previous) = self.votes.get(&key) {
            if previous == &vote {
                return Ok(false);
            }
            return Err("BFT validator supplied conflicting bytes for one vote value".into());
        }
        let prior_values = self
            .votes
            .keys()
            .filter(|(id, _)| id == validator_id)
            .count();
        if prior_values >= 2 {
            return Ok(false);
        }
        if prior_values > 0 && !self.evidence.contains_key(validator_id) {
            if self.evidence.len() >= MAX_EQUIVOCATIONS {
                return Err("BFT equivocation evidence capacity exceeded".into());
            }
            let first = self
                .votes
                .values()
                .find(|previous| previous.validator_id() == validator_id)
                .cloned()
                .ok_or_else(|| "BFT equivocation first vote disappeared".to_string())?;
            self.evidence
                .insert(validator_id.to_string(), (first, vote.clone()));
        }
        self.votes.insert(key, vote);
        Ok(true)
    }

    pub(crate) fn power_for<S: ValidatorPowerLookup>(
        &self,
        set: &S,
        value: &Val,
    ) -> Result<u64, String> {
        let mut power = 0u64;
        let mut counted = BTreeSet::new();
        for vote in self.votes.values() {
            if vote.value() == value && counted.insert(vote.validator_id()) {
                power = power
                    .checked_add(
                        set.voting_power(vote.validator_id())
                            .ok_or_else(|| "BFT tally contains unknown validator".to_string())?,
                    )
                    .ok_or_else(|| "BFT vote tally power overflow".to_string())?;
            }
        }
        Ok(power)
    }

    pub(crate) fn unique_power<S: ValidatorPowerLookup>(&self, set: &S) -> Result<u64, String> {
        let mut power = 0u64;
        let mut counted = BTreeSet::new();
        for vote in self.votes.values() {
            if counted.insert(vote.validator_id()) {
                power = power
                    .checked_add(
                        set.voting_power(vote.validator_id())
                            .ok_or_else(|| "BFT tally contains unknown validator".to_string())?,
                    )
                    .ok_or_else(|| "BFT vote tally power overflow".to_string())?;
            }
        }
        Ok(power)
    }

    pub(crate) fn growth_for(&self, vote: &V) -> usize {
        let validator_id = vote.validator_id();
        let key = (validator_id.to_string(), vote.value().clone());
        if self.votes.contains_key(&key) {
            return 0;
        }
        let prior_values = self
            .votes
            .keys()
            .filter(|(id, _)| id == validator_id)
            .count();
        if prior_values >= 2 {
            0
        } else {
            1 + usize::from(prior_values > 0 && !self.evidence.contains_key(validator_id))
        }
    }
}
