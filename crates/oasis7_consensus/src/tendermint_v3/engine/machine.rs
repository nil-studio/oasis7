use std::collections::{BTreeMap, BTreeSet};

use ed25519_dalek::SigningKey;
use oasis7_bft_protocol::{
    v2::BFT_MAX_VALIDATORS_V2 as BFT_MAX_VALIDATORS_V3,
    v3::{
        BftHeaderCommitCertificateV3, BftProposalHeaderV3, BftValidRoundEvidenceV3, BftVotePhaseV3,
        BftVoteV3, BftVoteValueV3,
    },
};
use serde::{Deserialize, Serialize};

use super::super::{
    BFT_MAX_ROUNDS_PER_HEIGHT_V3, BftHeaderHeightScheduleV3, BftProposerPriorityV2,
    BftPublicProposalV3, BftValidatorSetV2, FormalBftCertifiedHeaderV3,
    VerifiedBftHeaderCertificateV3, verify_commit_certificate_v3,
};
use super::VoteTally;
use crate::tendermint_v1::BftTimeoutsV1;
use oasis7_consensus_tendermint::tendermint_common::{
    FutureRoundWindow, QuorumVoteErrorLabels, ensure_cached_vote_capacity,
    expected_proposer_in_window, is_safe_to_prevote, record_future_round_voter,
    try_ensure_cached_proposal_capacity, validate_local_precommit_lock,
    validate_local_prevote_safety, verify_distinct_quorum_votes,
};

mod proposal;
pub use proposal::BftProposalIntentV3;

const BFT_MAX_TRACKED_ROUNDS_V3: u64 = 64;
pub const BFT_MAX_EQUIVOCATIONS_V3: usize = BFT_MAX_VALIDATORS_V3;
pub const BFT_MAX_CACHED_VOTES_V3: usize =
    4 * BFT_MAX_VALIDATORS_V3 * (BFT_MAX_TRACKED_ROUNDS_V3 as usize + 1);
pub const BFT_MAX_CACHED_PROPOSAL_BYTES_V3: usize = 16 * 1024 * 1024;
pub const BFT_MAX_PROPOSAL_EQUIVOCATIONS_V3: usize = 4096;
const BFT_MAX_ACCEPTED_PROPOSAL_HEADERS_V3: usize = BFT_MAX_ROUNDS_PER_HEIGHT_V3 as usize + 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BftStepV3 {
    Propose,
    Prevote,
    Precommit,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BftVoteIntentV3 {
    pub height: u64,
    pub round: u64,
    pub phase: BftVotePhaseV3,
    pub value: BftVoteValueV3,
    pub validator_id: String,
    pub schedule_policy_hash: String,
}

impl BftVoteIntentV3 {
    pub fn sign(&self, set: &BftValidatorSetV2, key: &SigningKey) -> Result<BftVoteV3, String> {
        let validator = set
            .validator(self.validator_id.as_str())
            .ok_or_else(|| "local BFT signer is not in the active set".to_string())?;
        if validator.public_key_hex != hex::encode(key.verifying_key().to_bytes()) {
            return Err("local BFT signer key does not match validator set".into());
        }
        BftVoteV3::sign(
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
pub enum BftConsensusActionV3 {
    SignVote(BftVoteIntentV3),
    Commit(Box<FormalBftCertifiedHeaderV3>),
    RoundAdvanced { height: u64, round: u64 },
}

/// Deterministic Alg. 1 state for one fixed-set height. Signature decisions are
/// deliberately requested from the caller so it can durably reserve the exact
/// slot before exposing the signed vote.
#[derive(Debug, Clone)]
pub struct BftConsensusMachineV3 {
    schedule: BftHeaderHeightScheduleV3,
    set: BftValidatorSetV2,
    local_validator_id: String,
    timeouts: BftTimeoutsV1,
    height: u64,
    round: u64,
    step: BftStepV3,
    locked_value: Option<String>,
    locked_round: Option<u64>,
    valid_value: Option<String>,
    valid_round: Option<u64>,
    valid_round_proof: Option<BftValidRoundEvidenceV3>,
    proposer_priority: BftProposerPriorityV2,
    round_proposers: BTreeMap<u64, String>,
    proposals: BTreeMap<u64, BftPublicProposalV3>,
    accepted_proposal_headers: BTreeMap<u64, BftProposalHeaderV3>,
    votes: BTreeMap<(u64, BftVotePhaseV3), VoteTally>,
    future_round_voters: BTreeMap<u64, BTreeSet<String>>,
    local_votes: BTreeMap<(u64, BftVotePhaseV3), BftVoteV3>,
    prevote_quorum_timeout_armed: bool,
    precommit_quorum_timeout_armed: bool,
    commit_emitted: BTreeSet<(u64, String)>,
    proposal_equivocations: BTreeMap<(u64, String), (BftProposalHeaderV3, BftProposalHeaderV3)>,
    step_deadline_ms: Option<i64>,
}

impl BftConsensusMachineV3 {
    pub fn new(
        schedule: BftHeaderHeightScheduleV3,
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
        let timeout = i64::try_from(timeout_for_step(timeouts, BftStepV3::Propose, 0)?)
            .map_err(|_| "BFT propose timeout exceeds signed clock range".to_string())?;
        let step_deadline_ms = now_ms
            .checked_add(timeout)
            .ok_or_else(|| "BFT propose deadline overflow".to_string())?;
        Ok(Self {
            schedule,
            set,
            local_validator_id,
            timeouts,
            height,
            round: 0,
            step: BftStepV3::Propose,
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

    pub fn schedule(&self) -> &BftHeaderHeightScheduleV3 {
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

    pub fn step(&self) -> BftStepV3 {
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

    pub fn proposal_for_round(&self, round: u64) -> Option<&BftPublicProposalV3> {
        self.proposals.get(&round)
    }

    pub fn round_proposers(&self) -> &BTreeMap<u64, String> {
        &self.round_proposers
    }

    pub fn equivocation_evidence(&self) -> Vec<(&BftVoteV3, &BftVoteV3)> {
        self.votes
            .values()
            .flat_map(|tally| tally.evidence().map(|(first, second)| (first, second)))
            .collect()
    }

    pub fn proposal_equivocation_evidence(
        &self,
    ) -> impl Iterator<Item = (&BftProposalHeaderV3, &BftProposalHeaderV3)> {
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
        first: &BftProposalHeaderV3,
        second: &BftProposalHeaderV3,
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
            super::super::validate_proposal_header_v3(&self.set, header)?;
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
        if self.proposal_equivocations.len() >= BFT_MAX_PROPOSAL_EQUIVOCATIONS_V3 {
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
        phase: BftVotePhaseV3,
        value: BftVoteValueV3,
        round: u64,
    ) -> Result<Option<BftVoteIntentV3>, String> {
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
        Ok(Some(BftVoteIntentV3 {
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
        vote: BftVoteV3,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV3>, String> {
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

    fn validate_local_vote_rule(&self, vote: &BftVoteV3) -> Result<(), String> {
        match (&vote.phase, &vote.value) {
            (BftVotePhaseV3::Prevote, BftVoteValueV3::Block { block_id }) => {
                validate_local_prevote_safety(
                    self.proposal_by_id(vote.round, block_id)
                        .map(|proposal| proposal.header.valid_round),
                    self.locked_value.as_deref(),
                    self.locked_round,
                    block_id,
                )?;
            }
            (BftVotePhaseV3::Precommit, BftVoteValueV3::Block { block_id }) => {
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
        vote: BftVoteV3,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        self.receive_vote_inner(vote, true, now_ms)
    }

    fn receive_vote_inner(
        &mut self,
        vote: BftVoteV3,
        allow_future_advance: bool,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        self.validate_vote_position(&vote)?;
        let slot = (vote.round, vote.phase);
        ensure_cached_vote_capacity(&self.votes, &slot, &vote, BFT_MAX_CACHED_VOTES_V3)?;
        let mut output = Vec::new();
        if vote.round > self.round && allow_future_advance {
            output.extend(self.observe_future_round_message(
                vote.round,
                vote.validator_id.as_str(),
                now_ms,
            )?);
        }
        let tally = self.votes.entry(slot).or_insert_with(VoteTally::new);
        let inserted = tally.insert(vote.clone())?;
        if !inserted {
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
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        if record_future_round_voter(
            &mut self.future_round_voters,
            &self.set,
            self.round,
            round,
            validator_id,
            FutureRoundWindow {
                max_rounds_per_height: BFT_MAX_ROUNDS_PER_HEIGHT_V3,
                max_tracked_rounds: BFT_MAX_TRACKED_ROUNDS_V3,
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
            BFT_MAX_TRACKED_ROUNDS_V3,
            BFT_MAX_ROUNDS_PER_HEIGHT_V3,
            || Ok(priority.next_proposer(&self.set)?.validator_id),
        )
    }

    pub fn receive_proposal(
        &mut self,
        proposal: BftPublicProposalV3,
        locally_validated: bool,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        super::super::validate_proposal_header_v3(&self.set, &proposal.header)?;
        if proposal.header.height != self.height {
            return Err("BFT proposal height is not current".into());
        }
        if proposal.header.schedule_policy_hash != self.schedule.policy_hash() {
            return Err("BFT V3 proposal differs from its current schedule".into());
        }
        if proposal.header.round > self.round
            && proposal.header.round.saturating_sub(self.round) > BFT_MAX_TRACKED_ROUNDS_V3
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
        proposal.block.validate_for_schedule(&self.schedule)?;
        if proposal.block.execution_commitment.parent_commit_ref
            != self.schedule.parent_commit_ref()
            || proposal.block.execution_commitment.manifest_hash
                != self.schedule.parent_manifest_hash()
        {
            return Err("BFT V3 proposal differs from its current schedule".into());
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
        try_ensure_cached_proposal_capacity(
            &self.proposals,
            proposal.encoded_len()?,
            BFT_MAX_CACHED_PROPOSAL_BYTES_V3,
            BftPublicProposalV3::encoded_len,
        )?;
        if self.accepted_proposal_headers.len() >= BFT_MAX_ACCEPTED_PROPOSAL_HEADERS_V3 {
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
        if proposal_round != self.round || self.step != BftStepV3::Propose {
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
            BftVoteValueV3::Block {
                block_id: proposal_id,
            }
        } else {
            BftVoteValueV3::Nil
        };
        self.set_step(BftStepV3::Prevote, now_ms)?;
        output.extend(
            self.vote_intent(
                &self.local_validator_id,
                BftVotePhaseV3::Prevote,
                value,
                self.round,
            )?
            .map(BftConsensusActionV3::SignVote),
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
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        let mut output = Vec::new();
        for phase in [BftVotePhaseV3::Prevote, BftVotePhaseV3::Precommit] {
            if self.votes.contains_key(&(round, phase)) {
                output.extend(self.on_tally_changed(round, phase, now_ms)?);
            }
        }
        Ok(output)
    }

    fn validate_valid_round_evidence(&self, proposal: &BftPublicProposalV3) -> Result<(), String> {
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
        super::super::validate_proposal_header_v3(&self.set, &evidence.proposal)?;
        let target_value = BftVoteValueV3::Block {
            block_id: proposal.header.block_id.clone(),
        };
        verify_distinct_quorum_votes::<_, _, _, BFT_MAX_EQUIVOCATIONS_V3>(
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
                    || vote.phase != BftVotePhaseV3::Prevote
                    || vote.schedule_policy_hash != self.schedule.policy_hash()
                    || vote.value != target_value
                {
                    return Ok(false);
                }
                super::super::validate_vote_v3(&self.set, vote)?;
                Ok(true)
            },
        )?;
        Ok(())
    }

    fn validate_vote_position(&self, vote: &BftVoteV3) -> Result<u64, String> {
        if vote.height != self.height {
            return Err("BFT vote height is not current".into());
        }
        if vote.schedule_policy_hash != self.schedule.policy_hash() {
            return Err("BFT V3 vote schedule policy mismatch".into());
        }
        super::super::validate_vote_v3(&self.set, vote)
    }

    fn on_tally_changed(
        &mut self,
        round: u64,
        phase: BftVotePhaseV3,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV3>, String> {
        let tally = self
            .votes
            .get(&(round, phase))
            .cloned()
            .ok_or_else(|| "BFT vote tally disappeared".to_string())?;
        let mut output = Vec::new();
        self.arm_quorum_timeout_if_ready(round, phase, now_ms)?;
        if phase == BftVotePhaseV3::Prevote {
            let mut values = BTreeSet::new();
            for vote in tally.votes() {
                values.insert(vote.value.clone());
            }
            for value in values {
                if tally.power_for(&self.set, &value)? < self.set.quorum_voting_power() {
                    continue;
                }
                match &value {
                    BftVoteValueV3::Nil => {
                        if round == self.round && self.step == BftStepV3::Prevote {
                            self.set_step(BftStepV3::Precommit, now_ms)?;
                            output.extend(
                                self.vote_intent(
                                    &self.local_validator_id,
                                    BftVotePhaseV3::Precommit,
                                    BftVoteValueV3::Nil,
                                    round,
                                )?
                                .map(BftConsensusActionV3::SignVote),
                            );
                            if self.votes.contains_key(&(round, BftVotePhaseV3::Precommit)) {
                                output.extend(self.on_tally_changed(
                                    round,
                                    BftVotePhaseV3::Precommit,
                                    now_ms,
                                )?);
                            }
                        }
                    }
                    BftVoteValueV3::Block { block_id } => {
                        if self.proposal_by_id(round, block_id).is_none() {
                            continue;
                        }
                        if self
                            .valid_round
                            .is_none_or(|valid_round| round > valid_round)
                        {
                            self.valid_value = Some(block_id.clone());
                            self.valid_round = Some(round);
                            self.valid_round_proof = Some(BftValidRoundEvidenceV3 {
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
                        if round == self.round && self.step == BftStepV3::Prevote {
                            self.locked_value = Some(block_id.clone());
                            self.locked_round = Some(round);
                            self.set_step(BftStepV3::Precommit, now_ms)?;
                            output.extend(
                                self.vote_intent(
                                    &self.local_validator_id,
                                    BftVotePhaseV3::Precommit,
                                    value.clone(),
                                    round,
                                )?
                                .map(BftConsensusActionV3::SignVote),
                            );
                            if self.votes.contains_key(&(round, BftVotePhaseV3::Precommit)) {
                                output.extend(self.on_tally_changed(
                                    round,
                                    BftVotePhaseV3::Precommit,
                                    now_ms,
                                )?);
                            }
                        }
                    }
                }
            }
        } else if phase == BftVotePhaseV3::Precommit {
            let mut values = BTreeSet::new();
            for vote in tally.votes() {
                values.insert(vote.value.clone());
            }
            for value in values {
                if let BftVoteValueV3::Block { block_id } = &value
                    && tally.power_for(&self.set, &value)? >= self.set.quorum_voting_power()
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
                    let certificate = FormalBftCertifiedHeaderV3::new(
                        BftHeaderCommitCertificateV3 {
                            proposal: proposal.header.clone(),
                            valid_round_evidence: proposal.valid_round_evidence.clone(),
                            precommits,
                        },
                        proposal.block.header.clone(),
                        proposal.block.execution_commitment.clone(),
                    )?;
                    verify_commit_certificate_v3(&self.schedule, &certificate)?;
                    self.commit_emitted.insert((round, block_id.clone()));
                    output.push(BftConsensusActionV3::Commit(Box::new(certificate)));
                }
            }
        }
        Ok(output)
    }
}

mod transitions;

fn timeout_for_step(timeouts: BftTimeoutsV1, step: BftStepV3, round: u64) -> Result<u64, String> {
    let base = match step {
        BftStepV3::Propose => timeouts.propose_ms,
        BftStepV3::Prevote => timeouts.prevote_ms,
        BftStepV3::Precommit => timeouts.precommit_ms,
    };
    timeouts.for_step_ms(
        base,
        round,
        "BFT V3 round timeout growth overflow",
        "BFT V3 round timeout overflow",
    )
}
