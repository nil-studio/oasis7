use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::SigningKey;
use oasis7_bft_protocol::v2::{
    BFT_MAX_VALIDATORS_V2, BftCommitCertificateV2, BftProposalHeaderV2, BftProposalV2,
    BftValidRoundEvidenceV2, BftVotePhaseV2, BftVoteV2, BftVoteValueV2,
};
use serde::{Deserialize, Serialize};

use super::super::{
    BFT_MAX_ROUNDS_PER_HEIGHT_V2, BftHeightProposerScheduleV2, BftProposerPriorityV2,
    BftValidatorSetV2, VerifiedBftCommitCertificateV2, verify_commit_certificate_v2,
};
use super::VoteTally;
use crate::tendermint_common::{
    FutureRoundWindow, QuorumVoteErrorLabels, RoundWindowCaches, distinct_quorum_values,
    ensure_cached_proposal_capacity, ensure_cached_vote_capacity, expected_proposer_in_window,
    has_unique_quorum_power, is_safe_to_prevote, prune_round_window_state,
    record_future_round_voter, step_deadline_ms, validate_local_precommit_lock,
    validate_local_prevote_safety, validate_round_advance_target, verify_distinct_quorum_votes,
};
use crate::tendermint_v1::BftTimeoutsV1;

mod proposal;
pub use proposal::BftProposalIntentV2;

const BFT_MAX_TRACKED_ROUNDS_V2: u64 = 64;
pub const BFT_MAX_EQUIVOCATIONS_V2: usize = BFT_MAX_VALIDATORS_V2;
pub const BFT_MAX_CACHED_VOTES_V2: usize =
    4 * BFT_MAX_VALIDATORS_V2 * (BFT_MAX_TRACKED_ROUNDS_V2 as usize + 1);
pub const BFT_MAX_CACHED_PROPOSAL_BYTES_V2: usize = 16 * 1024 * 1024;
pub const BFT_MAX_PROPOSAL_EQUIVOCATIONS_V2: usize = 4096;
const BFT_MAX_ACCEPTED_PROPOSAL_HEADERS_V2: usize = BFT_MAX_ROUNDS_PER_HEIGHT_V2 as usize + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BftStepV2 {
    Propose,
    Prevote,
    Precommit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftVoteIntentV2 {
    pub height: u64,
    pub round: u64,
    pub phase: BftVotePhaseV2,
    pub value: BftVoteValueV2,
    pub validator_id: String,
    pub schedule_policy_hash: String,
}

impl BftVoteIntentV2 {
    pub fn sign(&self, set: &BftValidatorSetV2, key: &SigningKey) -> Result<BftVoteV2, String> {
        let validator = set
            .validator(self.validator_id.as_str())
            .ok_or_else(|| "local BFT signer is not in the active set".to_string())?;
        if validator.public_key_hex != hex::encode(key.verifying_key().to_bytes()) {
            return Err("local BFT signer key does not match validator set".into());
        }
        BftVoteV2::sign(
            set.scope().clone(),
            self.height,
            self.round,
            self.phase,
            set.set_hash().to_string(),
            self.schedule_policy_hash.clone(),
            self.value.clone(),
            self.validator_id.clone(),
            key,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BftConsensusActionV2 {
    SignVote(BftVoteIntentV2),
    Commit(BftCommitCertificateV2),
    RoundAdvanced { height: u64, round: u64 },
}

/// Deterministic Alg. 1 state for one fixed-set height. Signature decisions are
/// deliberately requested from the caller so it can durably reserve the exact
/// slot before exposing the signed vote.
#[derive(Debug, Clone)]
pub struct BftConsensusMachineV2 {
    schedule: BftHeightProposerScheduleV2,
    set: BftValidatorSetV2,
    local_validator_id: String,
    timeouts: BftTimeoutsV1,
    height: u64,
    round: u64,
    step: BftStepV2,
    locked_value: Option<String>,
    locked_round: Option<u64>,
    valid_value: Option<String>,
    valid_round: Option<u64>,
    valid_round_proof: Option<BftValidRoundEvidenceV2>,
    proposer_priority: BftProposerPriorityV2,
    round_proposers: BTreeMap<u64, String>,
    proposals: BTreeMap<u64, BftProposalV2>,
    accepted_proposal_headers: BTreeMap<u64, BftProposalHeaderV2>,
    votes: BTreeMap<(u64, BftVotePhaseV2), VoteTally>,
    future_round_voters: BTreeMap<u64, BTreeSet<String>>,
    local_votes: BTreeMap<(u64, BftVotePhaseV2), BftVoteV2>,
    prevote_quorum_timeout_armed: bool,
    precommit_quorum_timeout_armed: bool,
    commit_emitted: BTreeSet<(u64, String)>,
    proposal_equivocations: BTreeMap<(u64, String), (BftProposalHeaderV2, BftProposalHeaderV2)>,
    step_deadline_ms: Option<i64>,
}

impl BftConsensusMachineV2 {
    pub fn new(
        schedule: BftHeightProposerScheduleV2,
        local_validator_id: impl Into<String>,
        now_ms: i64,
        timeouts: BftTimeoutsV1,
    ) -> Result<Self, String> {
        let local_validator_id = local_validator_id.into();
        let set = schedule.active_set().clone();
        let height = schedule.height();
        let proposer_priority = schedule.starting_priority().clone();
        let timeouts = timeouts.validate()?;
        let mut proposer_priority = proposer_priority;
        let proposer = proposer_priority.next_proposer(&set)?;
        let step_deadline_ms = step_deadline_ms(
            now_ms,
            timeout_for_step(timeouts, BftStepV2::Propose, 0)?,
            "BFT propose timeout exceeds signed clock range",
            "BFT propose deadline overflow",
        )?;
        Ok(Self {
            schedule,
            set,
            local_validator_id,
            timeouts,
            height,
            round: 0,
            step: BftStepV2::Propose,
            locked_value: None,
            locked_round: None,
            valid_value: None,
            valid_round: None,
            valid_round_proof: None,
            proposer_priority,
            round_proposers: BTreeMap::from([(0, proposer.validator_id)]),
            proposals: BTreeMap::new(),
            accepted_proposal_headers: BTreeMap::new(),
            votes: BTreeMap::new(),
            future_round_voters: BTreeMap::new(),
            local_votes: BTreeMap::new(),
            prevote_quorum_timeout_armed: false,
            precommit_quorum_timeout_armed: false,
            proposal_equivocations: BTreeMap::new(),
            step_deadline_ms: Some(step_deadline_ms),
            commit_emitted: BTreeSet::new(),
        })
    }

    pub fn set(&self) -> &BftValidatorSetV2 {
        &self.set
    }

    pub fn schedule(&self) -> &BftHeightProposerScheduleV2 {
        &self.schedule
    }

    pub fn local_validator_id(&self) -> &str {
        &self.local_validator_id
    }

    pub fn height(&self) -> u64 {
        self.height
    }

    pub fn round(&self) -> u64 {
        self.round
    }

    pub fn step(&self) -> BftStepV2 {
        self.step
    }

    pub fn locked(&self) -> Option<(&str, u64)> {
        Some((self.locked_value.as_deref()?, self.locked_round?))
    }

    pub fn valid(&self) -> Option<(&str, u64)> {
        Some((self.valid_value.as_deref()?, self.valid_round?))
    }

    pub fn current_proposer_id(&self) -> Option<&str> {
        self.round_proposers.get(&self.round).map(String::as_str)
    }

    pub fn proposer_for_round(&self, round: u64) -> Option<&str> {
        self.round_proposers.get(&round).map(String::as_str)
    }

    pub fn proposal_for_round(&self, round: u64) -> Option<&BftProposalV2> {
        self.proposals.get(&round)
    }

    pub fn round_proposers(&self) -> &BTreeMap<u64, String> {
        &self.round_proposers
    }

    pub fn equivocation_evidence(&self) -> Vec<(&BftVoteV2, &BftVoteV2)> {
        self.votes
            .values()
            .flat_map(|tally| tally.evidence().map(|(first, second)| (first, second)))
            .collect()
    }

    pub fn proposal_equivocation_evidence(
        &self,
    ) -> impl Iterator<Item = (&BftProposalHeaderV2, &BftProposalHeaderV2)> {
        self.proposal_equivocations
            .values()
            .map(|(first, second)| (first, second))
    }

    /// Retain a verified conflicting header for a proposal already accepted
    /// at this height and round. The signed-header anchor outlives the bounded
    /// proposal-body cache until height commit. This records punishment
    /// evidence only; it does not alter proposal, lock, vote, or commit state.
    pub fn record_proposal_equivocation_evidence(
        &mut self,
        first: &BftProposalHeaderV2,
        second: &BftProposalHeaderV2,
    ) -> Result<bool, String> {
        if first == second
            || first.height != self.height
            || second.height != self.height
            || first.round != second.round
            || first.proposer_id != second.proposer_id
            || first.scope != *self.schedule.scope()
            || second.scope != *self.schedule.scope()
            || first.schedule_policy_hash != self.schedule.policy_hash()
            || second.schedule_policy_hash != self.schedule.policy_hash()
        {
            return Err("BFT proposal equivocation evidence has mismatched headers".into());
        }
        for header in [first, second] {
            self.set.validate_proposal_header(header)?;
            if self.expected_proposer_for_round(header.round)? != header.proposer_id {
                return Err("BFT proposal equivocation has a non-proposer signer".into());
            }
        }
        let accepted = self
            .accepted_proposal_headers
            .get(&first.round)
            .ok_or_else(|| {
                "BFT proposal equivocation lacks its accepted first header".to_string()
            })?;
        if accepted != first {
            return Err("BFT proposal equivocation first header was not accepted".into());
        }
        let key = (first.round, first.proposer_id.clone());
        if self.proposal_equivocations.contains_key(&key) {
            return Ok(false);
        }
        if self.proposal_equivocations.len() >= BFT_MAX_PROPOSAL_EQUIVOCATIONS_V2 {
            return Err("BFT proposal equivocation evidence capacity exceeded".into());
        }
        self.proposal_equivocations
            .insert(key, (first.clone(), second.clone()));
        Ok(true)
    }

    pub fn step_deadline_ms(&self) -> Option<i64> {
        self.step_deadline_ms
    }

    pub fn vote_intent(
        &self,
        validator_id: impl Into<String>,
        phase: BftVotePhaseV2,
        value: BftVoteValueV2,
        round: u64,
    ) -> Result<Option<BftVoteIntentV2>, String> {
        let validator_id = validator_id.into();
        if validator_id != self.local_validator_id {
            return Err("BFT vote intent validator is not the local signer".into());
        }
        if self.set.validator(&validator_id).is_none() {
            return Ok(None);
        }
        if round != self.round {
            return Err("BFT local signing intent must target the current round".into());
        }
        let slot = (round, phase);
        if let Some(existing) = self.local_votes.get(&slot) {
            if existing.value != value {
                return Err("BFT local signing slot already contains a different value".into());
            }
            return Ok(None);
        }
        Ok(Some(BftVoteIntentV2 {
            height: self.height,
            round,
            phase,
            value,
            validator_id,
            schedule_policy_hash: self.schedule.policy_hash().to_string(),
        }))
    }

    /// Record the exact vote only after the caller has persisted its signing
    /// decision and signature. Conflicting local bytes at a slot are fatal.
    pub fn record_local_vote(
        &mut self,
        vote: BftVoteV2,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        if vote.validator_id != self.local_validator_id || vote.round != self.round {
            return Err("local BFT vote identity or round is not current".into());
        }
        self.validate_vote_position(&vote)?;
        self.validate_local_vote_rule(&vote)?;
        let slot = (vote.round, vote.phase);
        if let Some(previous) = self.local_votes.get(&slot) {
            if previous != &vote {
                return Err("BFT local signing slot conflicts with persisted vote".into());
            }
        } else {
            self.local_votes.insert(slot, vote.clone());
        }
        self.receive_vote_inner(vote, false, now_ms)
    }

    fn validate_local_vote_rule(&self, vote: &BftVoteV2) -> Result<(), String> {
        match (&vote.phase, &vote.value) {
            (BftVotePhaseV2::Prevote, BftVoteValueV2::Block { block_id }) => {
                validate_local_prevote_safety(
                    self.proposal_by_id(vote.round, block_id)
                        .map(|proposal| proposal.header.valid_round),
                    self.locked_value.as_deref(),
                    self.locked_round,
                    block_id,
                )?;
            }
            (BftVotePhaseV2::Precommit, BftVoteValueV2::Block { block_id }) => {
                validate_local_precommit_lock(
                    self.proposal_by_id(vote.round, block_id).is_some(),
                    self.locked_value.as_deref(),
                    self.locked_round,
                    block_id,
                    vote.round,
                )?;
            }
            _ => {}
        }
        Ok(())
    }

    pub fn receive_vote(
        &mut self,
        vote: BftVoteV2,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        self.receive_vote_inner(vote, true, now_ms)
    }

    fn receive_vote_inner(
        &mut self,
        vote: BftVoteV2,
        allow_future_advance: bool,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        self.validate_vote_position(&vote)?;
        let slot = (vote.round, vote.phase);
        ensure_cached_vote_capacity(&self.votes, &slot, &vote, BFT_MAX_CACHED_VOTES_V2)?;
        let mut output = Vec::new();
        if vote.round > self.round && allow_future_advance {
            output.extend(self.observe_future_round_message(
                vote.round,
                vote.validator_id.as_str(),
                now_ms,
            )?);
        }
        if !self
            .votes
            .entry(slot)
            .or_insert_with(VoteTally::new)
            .insert(vote.clone())?
        {
            return Ok(output);
        }
        output.extend(self.on_tally_changed(vote.round, vote.phase, now_ms)?);
        Ok(output)
    }

    fn observe_future_round_message(
        &mut self,
        round: u64,
        validator_id: &str,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        if record_future_round_voter(
            &mut self.future_round_voters,
            &self.set,
            self.round,
            round,
            validator_id,
            FutureRoundWindow {
                max_rounds_per_height: BFT_MAX_ROUNDS_PER_HEIGHT_V2,
                max_tracked_rounds: BFT_MAX_TRACKED_ROUNDS_V2,
                future_round_quorum: self.set.future_round_voting_power(),
            },
        )? {
            self.advance_to_round(round, now_ms)
        } else {
            Ok(Vec::new())
        }
    }

    fn expected_proposer_for_round(&self, round: u64) -> Result<String, String> {
        let mut priority = self.proposer_priority.clone();
        expected_proposer_in_window(
            &self.round_proposers,
            self.round,
            round,
            BFT_MAX_TRACKED_ROUNDS_V2,
            BFT_MAX_ROUNDS_PER_HEIGHT_V2,
            || Ok(priority.next_proposer(&self.set)?.validator_id),
        )
    }

    pub fn receive_proposal(
        &mut self,
        proposal: BftProposalV2,
        locally_validated: bool,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        self.set.validate_proposal_header(&proposal.header)?;
        if proposal.header.height != self.height {
            return Err("BFT proposal height is not current".into());
        }
        if proposal.header.schedule_policy_hash != self.schedule.policy_hash() {
            return Err("BFT V2 proposal differs from its current schedule".into());
        }
        if proposal.header.round > self.round
            && proposal.header.round.saturating_sub(self.round) > BFT_MAX_TRACKED_ROUNDS_V2
        {
            return Err("BFT proposal round exceeds bounded window".into());
        }
        let expected_proposer = self.expected_proposer_for_round(proposal.header.round)?;
        if expected_proposer != proposal.header.proposer_id {
            return Err("BFT proposal does not come from deterministic proposer".into());
        }

        // The signed header is independent of the block body and optional
        // valid-round proof. Once it authenticates as the deterministic
        // proposer for an already accepted slot, retain a conflicting header
        // before checking candidate material that may be malformed. It never
        // installs the second proposal or produces consensus effects.
        if let Some(previous) = self.accepted_proposal_headers.get(&proposal.header.round)
            && previous != &proposal.header
        {
            let first = previous.clone();
            self.record_proposal_equivocation_evidence(&first, &proposal.header)?;
            return Err("BFT proposer equivocated within height/round".into());
        }

        proposal.validate_binding()?;
        self.schedule.validate_for_commit(&proposal.block)?;
        if proposal.block.parent_commit_ref != self.schedule.parent_commit_ref()
            || proposal.block.manifest_hash != self.schedule.parent_manifest_hash()
        {
            return Err("BFT V2 proposal differs from its current schedule".into());
        }
        self.validate_valid_round_evidence(&proposal)?;
        if !locally_validated {
            return Err("BFT proposal candidate failed deterministic valid(v)".into());
        }

        let mut output = if proposal.header.round > self.round {
            self.observe_future_round_message(
                proposal.header.round,
                proposal.header.proposer_id.as_str(),
                now_ms,
            )?
        } else {
            Vec::new()
        };

        // A proposal cached while its round was in the future is removed
        // from the body cache immediately before promotion. Let that
        // current-round replay process it, but do not resurrect an old body
        // that was pruned after advancing past its round.
        if proposal.header.round < self.round {
            return Ok(output);
        }
        if let Some(previous) = self.proposals.get(&proposal.header.round) {
            debug_assert_eq!(previous.header, proposal.header);
            return Ok(output);
        }
        ensure_cached_proposal_capacity(
            &self.proposals,
            proposal.block.actions_cbor.len(),
            BFT_MAX_CACHED_PROPOSAL_BYTES_V2,
            |cached| cached.block.actions_cbor.len(),
        )?;
        if self.accepted_proposal_headers.len() >= BFT_MAX_ACCEPTED_PROPOSAL_HEADERS_V2 {
            return Err("BFT accepted proposal header capacity exceeded".into());
        }
        let proposal_round = proposal.header.round;
        let proposal_id = proposal.header.block_id.clone();
        let proposal_header = proposal.header.clone();
        let valid_round = proposal.header.valid_round;
        let valid_round_proof = proposal.valid_round_evidence.clone();
        if valid_round.is_some_and(|round| round >= proposal_round) {
            return Err("BFT proposal valid round is not earlier than proposal round".into());
        }
        self.proposals.insert(proposal_round, proposal);
        if let Some(valid_round) = valid_round
            && self
                .valid_round
                .is_none_or(|known_round| valid_round > known_round)
        {
            self.valid_value = Some(proposal_id.clone());
            self.valid_round = Some(valid_round);
            self.valid_round_proof = valid_round_proof;
        }
        if proposal_round != self.round || self.step != BftStepV2::Propose {
            if proposal_round == self.round {
                output.extend(self.replay_round_tallies(proposal_round, now_ms)?);
            }
            self.accepted_proposal_headers
                .insert(proposal_round, proposal_header);
            return Ok(output);
        }
        let can_vote_for_value = is_safe_to_prevote(
            self.locked_value.as_deref(),
            self.locked_round,
            proposal_id.as_str(),
            valid_round,
        );
        let value = if can_vote_for_value {
            BftVoteValueV2::Block {
                block_id: proposal_id,
            }
        } else {
            BftVoteValueV2::Nil
        };
        self.set_step(BftStepV2::Prevote, now_ms)?;
        output.extend(
            self.vote_intent(
                &self.local_validator_id,
                BftVotePhaseV2::Prevote,
                value,
                self.round,
            )?
            .map(BftConsensusActionV2::SignVote),
        );
        output.extend(self.replay_round_tallies(proposal_round, now_ms)?);
        self.accepted_proposal_headers
            .insert(proposal_round, proposal_header);
        Ok(output)
    }

    fn replay_round_tallies(
        &mut self,
        round: u64,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        let mut output = Vec::new();
        for phase in [BftVotePhaseV2::Prevote, BftVotePhaseV2::Precommit] {
            if self.votes.contains_key(&(round, phase)) {
                output.extend(self.on_tally_changed(round, phase, now_ms)?);
            }
        }
        Ok(output)
    }

    fn validate_valid_round_evidence(&self, proposal: &BftProposalV2) -> Result<(), String> {
        let (Some(valid_round), Some(evidence)) = (
            proposal.header.valid_round,
            proposal.valid_round_evidence.as_ref(),
        ) else {
            if proposal.header.valid_round.is_some() || proposal.valid_round_evidence.is_some() {
                return Err("BFT valid-round evidence is incomplete".into());
            }
            return Ok(());
        };
        if evidence.proposal.height != proposal.header.height
            || evidence.proposal.round != valid_round
            || evidence.proposal.block_id != proposal.header.block_id
            || evidence.proposal.schedule_policy_hash != self.schedule.policy_hash()
        {
            return Err("BFT valid-round evidence does not prove this proposal value".into());
        }
        let expected_proposer = self.expected_proposer_for_round(valid_round)?;
        if expected_proposer != evidence.proposal.proposer_id {
            return Err("BFT valid-round proposal has wrong deterministic proposer".into());
        }
        self.set.validate_proposal_header(&evidence.proposal)?;
        let target_value = BftVoteValueV2::Block {
            block_id: proposal.header.block_id.clone(),
        };
        verify_distinct_quorum_votes::<_, _, _, BFT_MAX_EQUIVOCATIONS_V2>(
            &evidence.prevotes,
            &self.set,
            &target_value,
            self.set.quorum_voting_power(),
            QuorumVoteErrorLabels {
                mismatch: "BFT valid-round evidence contains a mismatched prevote",
                duplicate_signer: "BFT valid-round evidence repeats a validator",
                insufficient_quorum: "BFT valid-round evidence lacks quorum prevotes",
            },
            |vote| {
                if vote.height != proposal.header.height
                    || vote.round != valid_round
                    || vote.phase != BftVotePhaseV2::Prevote
                    || vote.schedule_policy_hash != self.schedule.policy_hash()
                    || vote.value != target_value
                {
                    return Ok(false);
                }
                self.set.validate_vote(vote)?;
                Ok(true)
            },
        )?;
        Ok(())
    }

    fn validate_vote_position(&self, vote: &BftVoteV2) -> Result<u64, String> {
        if vote.height != self.height {
            return Err("BFT vote height is not current".into());
        }
        if vote.schedule_policy_hash != self.schedule.policy_hash() {
            return Err("BFT V2 vote schedule policy mismatch".into());
        }
        self.set.validate_vote(vote)
    }

    fn on_tally_changed(
        &mut self,
        round: u64,
        phase: BftVotePhaseV2,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        let tally = self
            .votes
            .get(&(round, phase))
            .cloned()
            .ok_or_else(|| "BFT vote tally disappeared".to_string())?;
        let mut output = Vec::new();
        self.arm_quorum_timeout_if_ready(round, phase, now_ms)?;
        if phase == BftVotePhaseV2::Prevote {
            for value in distinct_quorum_values(&tally, &self.set, self.set.quorum_voting_power())?
            {
                match &value {
                    BftVoteValueV2::Nil => {
                        if round == self.round && self.step == BftStepV2::Prevote {
                            self.set_step(BftStepV2::Precommit, now_ms)?;
                            output.extend(
                                self.vote_intent(
                                    &self.local_validator_id,
                                    BftVotePhaseV2::Precommit,
                                    BftVoteValueV2::Nil,
                                    round,
                                )?
                                .map(BftConsensusActionV2::SignVote),
                            );
                            if self.votes.contains_key(&(round, BftVotePhaseV2::Precommit)) {
                                output.extend(self.on_tally_changed(
                                    round,
                                    BftVotePhaseV2::Precommit,
                                    now_ms,
                                )?);
                            }
                        }
                    }
                    BftVoteValueV2::Block { block_id } => {
                        if self.proposal_by_id(round, block_id).is_none() {
                            continue;
                        }
                        if self
                            .valid_round
                            .is_none_or(|valid_round| round > valid_round)
                        {
                            self.valid_value = Some(block_id.clone());
                            self.valid_round = Some(round);
                            self.valid_round_proof = Some(BftValidRoundEvidenceV2 {
                                proposal: self
                                    .proposal_by_id(round, block_id)
                                    .ok_or_else(|| {
                                        "BFT valid-round proposal disappeared".to_string()
                                    })?
                                    .header
                                    .clone(),
                                prevotes: tally
                                    .votes()
                                    .filter(|vote| vote.value == value)
                                    .cloned()
                                    .collect(),
                            });
                        }
                        if round == self.round && self.step == BftStepV2::Prevote {
                            self.locked_value = Some(block_id.clone());
                            self.locked_round = Some(round);
                            self.set_step(BftStepV2::Precommit, now_ms)?;
                            output.extend(
                                self.vote_intent(
                                    &self.local_validator_id,
                                    BftVotePhaseV2::Precommit,
                                    value.clone(),
                                    round,
                                )?
                                .map(BftConsensusActionV2::SignVote),
                            );
                            if self.votes.contains_key(&(round, BftVotePhaseV2::Precommit)) {
                                output.extend(self.on_tally_changed(
                                    round,
                                    BftVotePhaseV2::Precommit,
                                    now_ms,
                                )?);
                            }
                        }
                    }
                }
            }
        } else if phase == BftVotePhaseV2::Precommit {
            for value in distinct_quorum_values(&tally, &self.set, self.set.quorum_voting_power())?
            {
                if let BftVoteValueV2::Block { block_id } = &value
                    && let Some(proposal) = self.proposal_by_id(round, block_id)
                {
                    if self.commit_emitted.contains(&(round, block_id.clone())) {
                        continue;
                    }
                    let precommits = tally
                        .votes()
                        .filter(|vote| vote.value == value)
                        .cloned()
                        .collect();
                    let certificate = BftCommitCertificateV2 {
                        proposal: Box::new(proposal.clone()),
                        precommits,
                    };
                    verify_commit_certificate_v2(&self.schedule, &certificate)?;
                    self.commit_emitted.insert((round, block_id.clone()));
                    output.push(BftConsensusActionV2::Commit(certificate));
                }
            }
        }
        Ok(output)
    }

    fn proposal_by_id(&self, round: u64, block_id: &str) -> Option<&BftProposalV2> {
        self.proposals
            .get(&round)
            .filter(|proposal| proposal.header.block_id == block_id)
    }

    fn set_step(&mut self, step: BftStepV2, now_ms: i64) -> Result<(), String> {
        self.step = step;
        self.step_deadline_ms = None;
        match step {
            BftStepV2::Propose => {
                self.step_deadline_ms = Some(self.deadline_for_step(step, now_ms)?);
            }
            BftStepV2::Prevote => {
                self.arm_quorum_timeout_if_ready(self.round, BftVotePhaseV2::Prevote, now_ms)?
            }
            BftStepV2::Precommit => {
                self.arm_quorum_timeout_if_ready(self.round, BftVotePhaseV2::Precommit, now_ms)?
            }
        }
        Ok(())
    }

    fn deadline_for_step(&self, step: BftStepV2, now_ms: i64) -> Result<i64, String> {
        step_deadline_ms(
            now_ms,
            timeout_for_step(self.timeouts, step, self.round)?,
            "BFT phase timeout exceeds signed clock range",
            "BFT phase deadline overflow",
        )
    }

    fn arm_quorum_timeout_if_ready(
        &mut self,
        round: u64,
        phase: BftVotePhaseV2,
        now_ms: i64,
    ) -> Result<(), String> {
        if round != self.round {
            return Ok(());
        }
        let (step, armed) = match phase {
            BftVotePhaseV2::Prevote => (BftStepV2::Prevote, self.prevote_quorum_timeout_armed),
            BftVotePhaseV2::Precommit => {
                (BftStepV2::Precommit, self.precommit_quorum_timeout_armed)
            }
        };
        if self.step != step || armed {
            return Ok(());
        }
        if !has_unique_quorum_power(
            self.votes.get(&(round, phase)),
            &self.set,
            self.set.quorum_voting_power(),
        )? {
            return Ok(());
        }
        match phase {
            BftVotePhaseV2::Prevote => self.prevote_quorum_timeout_armed = true,
            BftVotePhaseV2::Precommit => self.precommit_quorum_timeout_armed = true,
        }
        self.step_deadline_ms = Some(self.deadline_for_step(step, now_ms)?);
        Ok(())
    }

    pub fn on_timeout(
        &mut self,
        now_ms: i64,
        local_validator_id: &str,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        if local_validator_id != self.local_validator_id {
            return Err("BFT timeout local validator identity changed".into());
        }
        if self
            .step_deadline_ms
            .is_none_or(|deadline| now_ms < deadline)
        {
            return Ok(Vec::new());
        }
        match self.step {
            BftStepV2::Propose => {
                self.set_step(BftStepV2::Prevote, now_ms)?;
                let mut output = self
                    .vote_intent(
                        local_validator_id,
                        BftVotePhaseV2::Prevote,
                        BftVoteValueV2::Nil,
                        self.round,
                    )?
                    .map(BftConsensusActionV2::SignVote)
                    .into_iter()
                    .collect::<Vec<_>>();
                output.extend(self.replay_round_tallies(self.round, now_ms)?);
                Ok(output)
            }
            BftStepV2::Prevote => {
                self.set_step(BftStepV2::Precommit, now_ms)?;
                let mut output = self
                    .vote_intent(
                        local_validator_id,
                        BftVotePhaseV2::Precommit,
                        BftVoteValueV2::Nil,
                        self.round,
                    )?
                    .map(BftConsensusActionV2::SignVote)
                    .into_iter()
                    .collect::<Vec<_>>();
                if self
                    .votes
                    .contains_key(&(self.round, BftVotePhaseV2::Precommit))
                {
                    output.extend(self.on_tally_changed(
                        self.round,
                        BftVotePhaseV2::Precommit,
                        now_ms,
                    )?);
                }
                Ok(output)
            }
            BftStepV2::Precommit => {
                if self
                    .commit_emitted
                    .iter()
                    .any(|(round, _)| *round == self.round)
                {
                    return Ok(Vec::new());
                }
                self.advance_to_round(
                    self.round
                        .checked_add(1)
                        .ok_or_else(|| "BFT round overflow".to_string())?,
                    now_ms,
                )
            }
        }
    }

    fn valid_round_evidence(
        &self,
        round: u64,
        block_id: &str,
    ) -> Result<BftValidRoundEvidenceV2, String> {
        let proof = self
            .valid_round_proof
            .as_ref()
            .filter(|proof| proof.proposal.round == round && proof.proposal.block_id == block_id)
            .ok_or_else(|| "BFT valid-round proof is unavailable".to_string())?;
        Ok(proof.clone())
    }

    pub fn mark_commit_applied(
        &mut self,
        token: &VerifiedBftCommitCertificateV2,
        now_ms: i64,
        timeouts: BftTimeoutsV1,
    ) -> Result<(), String> {
        let timeouts = timeouts.validate()?;
        if token.schedule() != &self.schedule {
            return Err("BFT commit token was verified for another schedule".into());
        }
        let next_schedule = token.next_height_schedule().clone();
        self.schedule = next_schedule.clone();
        self.set = next_schedule.active_set().clone();
        self.height = next_schedule.height();
        self.round = 0;
        self.step = BftStepV2::Propose;
        self.locked_value = None;
        self.locked_round = None;
        self.valid_value = None;
        self.valid_round = None;
        self.valid_round_proof = None;
        self.round_proposers.clear();
        self.proposals.clear();
        self.accepted_proposal_headers.clear();
        self.votes.clear();
        self.future_round_voters.clear();
        self.local_votes.clear();
        self.prevote_quorum_timeout_armed = false;
        self.precommit_quorum_timeout_armed = false;
        self.commit_emitted.clear();
        self.proposal_equivocations.clear();
        self.proposer_priority = next_schedule.starting_priority().clone();
        self.timeouts = timeouts;
        self.step_deadline_ms = Some(step_deadline_ms(
            now_ms,
            timeout_for_step(timeouts, BftStepV2::Propose, 0)?,
            "BFT propose timeout exceeds signed clock range",
            "BFT propose deadline overflow",
        )?);
        let proposer = self.proposer_priority.next_proposer(&self.set)?;
        self.round_proposers.insert(0, proposer.validator_id);
        Ok(())
    }

    fn advance_to_round(
        &mut self,
        target_round: u64,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV2>, String> {
        if !validate_round_advance_target(
            self.round,
            target_round,
            BFT_MAX_TRACKED_ROUNDS_V2,
            BFT_MAX_ROUNDS_PER_HEIGHT_V2,
        )? {
            return Ok(Vec::new());
        }
        while self.round < target_round {
            self.round = self
                .round
                .checked_add(1)
                .ok_or_else(|| "BFT round overflow".to_string())?;
            let proposer = self.proposer_priority.next_proposer(&self.set)?;
            self.round_proposers
                .insert(self.round, proposer.validator_id);
        }
        prune_round_window_state(
            target_round,
            BFT_MAX_TRACKED_ROUNDS_V2,
            RoundWindowCaches {
                proposals: &mut self.proposals,
                votes: &mut self.votes,
                local_votes: &mut self.local_votes,
                commit_emitted: &mut self.commit_emitted,
                future_round_voters: &mut self.future_round_voters,
            },
        );
        self.prevote_quorum_timeout_armed = false;
        self.precommit_quorum_timeout_armed = false;
        self.set_step(BftStepV2::Propose, now_ms)?;
        let mut output = vec![BftConsensusActionV2::RoundAdvanced {
            height: self.height,
            round: self.round,
        }];
        if let Some(proposal) = self.proposals.remove(&target_round) {
            output.extend(self.receive_proposal(proposal, true, now_ms)?);
        }
        for phase in [BftVotePhaseV2::Prevote, BftVotePhaseV2::Precommit] {
            if self.votes.contains_key(&(target_round, phase)) {
                output.extend(self.on_tally_changed(target_round, phase, now_ms)?);
            }
        }
        Ok(output)
    }
}

#[cfg(test)]
#[path = "machine_tests.rs"]
mod tests;

fn timeout_for_step(timeouts: BftTimeoutsV1, step: BftStepV2, round: u64) -> Result<u64, String> {
    let base = match step {
        BftStepV2::Propose => timeouts.propose_ms,
        BftStepV2::Prevote => timeouts.prevote_ms,
        BftStepV2::Precommit => timeouts.precommit_ms,
    };
    let growth = timeouts
        .round_delta_ms
        .checked_mul(round)
        .ok_or_else(|| "BFT V2 round timeout growth overflow".to_string())?;
    base.checked_add(growth)
        .ok_or_else(|| "BFT V2 round timeout overflow".to_string())
}
