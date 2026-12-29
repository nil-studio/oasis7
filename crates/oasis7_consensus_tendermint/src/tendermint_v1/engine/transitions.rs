use super::*;
use crate::tendermint_common::RoundWindowCaches;
use crate::tendermint_common::has_unique_quorum_power;
use crate::tendermint_common::prune_round_window_state;
use crate::tendermint_common::validate_round_advance_target;

impl BftConsensusMachineV1 {
    pub(super) fn proposal_by_id(&self, round: u64, block_id: &str) -> Option<&BftProposalV1> {
        self.proposals
            .get(&round)
            .filter(|proposal| proposal.header.block_id == block_id)
    }

    pub(super) fn set_step(&mut self, step: BftStepV1, now_ms: i64) -> Result<(), String> {
        self.step = step;
        self.step_deadline_ms = None;
        match step {
            BftStepV1::Propose => {
                self.step_deadline_ms = Some(self.deadline_for_step(step, now_ms)?);
            }
            BftStepV1::Prevote => {
                self.arm_quorum_timeout_if_ready(self.round, BftVotePhaseV1::Prevote, now_ms)?
            }
            BftStepV1::Precommit => {
                self.arm_quorum_timeout_if_ready(self.round, BftVotePhaseV1::Precommit, now_ms)?
            }
        }
        Ok(())
    }

    pub(super) fn deadline_for_step(&self, step: BftStepV1, now_ms: i64) -> Result<i64, String> {
        step_deadline_ms(
            now_ms,
            self.timeouts.for_step(step, self.round)?,
            "BFT phase timeout exceeds signed clock range",
            "BFT phase deadline overflow",
        )
    }

    pub(super) fn arm_quorum_timeout_if_ready(
        &mut self,
        round: u64,
        phase: BftVotePhaseV1,
        now_ms: i64,
    ) -> Result<(), String> {
        if round != self.round {
            return Ok(());
        }
        let (step, armed) = match phase {
            BftVotePhaseV1::Prevote => (BftStepV1::Prevote, self.prevote_quorum_timeout_armed),
            BftVotePhaseV1::Precommit => {
                (BftStepV1::Precommit, self.precommit_quorum_timeout_armed)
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
            BftVotePhaseV1::Prevote => self.prevote_quorum_timeout_armed = true,
            BftVotePhaseV1::Precommit => self.precommit_quorum_timeout_armed = true,
        }
        self.step_deadline_ms = Some(self.deadline_for_step(step, now_ms)?);
        Ok(())
    }

    pub fn on_timeout(
        &mut self,
        now_ms: i64,
        local_validator_id: &str,
    ) -> Result<Vec<BftConsensusActionV1>, String> {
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
            BftStepV1::Propose => {
                self.set_step(BftStepV1::Prevote, now_ms)?;
                let mut output = self
                    .vote_intent(
                        local_validator_id,
                        BftVotePhaseV1::Prevote,
                        BftVoteValueV1::Nil,
                        self.round,
                    )?
                    .map(BftConsensusActionV1::SignVote)
                    .into_iter()
                    .collect::<Vec<_>>();
                output.extend(self.replay_round_tallies(self.round, now_ms)?);
                Ok(output)
            }
            BftStepV1::Prevote => {
                self.set_step(BftStepV1::Precommit, now_ms)?;
                let mut output = self
                    .vote_intent(
                        local_validator_id,
                        BftVotePhaseV1::Precommit,
                        BftVoteValueV1::Nil,
                        self.round,
                    )?
                    .map(BftConsensusActionV1::SignVote)
                    .into_iter()
                    .collect::<Vec<_>>();
                if self
                    .votes
                    .contains_key(&(self.round, BftVotePhaseV1::Precommit))
                {
                    output.extend(self.on_tally_changed(
                        self.round,
                        BftVotePhaseV1::Precommit,
                        now_ms,
                    )?);
                }
                Ok(output)
            }
            BftStepV1::Precommit => {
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

    pub(super) fn valid_round_evidence(
        &self,
        round: u64,
        block_id: &str,
    ) -> Result<BftValidRoundEvidenceV1, String> {
        let proof = self
            .valid_round_proof
            .as_ref()
            .filter(|proof| proof.proposal.round == round && proof.proposal.block_id == block_id)
            .ok_or_else(|| "BFT valid-round proof is unavailable".to_string())?;
        Ok(proof.clone())
    }

    pub fn mark_commit_applied(
        &mut self,
        certificate: &BftCommitCertificateV1,
        now_ms: i64,
        timeouts: BftTimeoutsV1,
    ) -> Result<(), String> {
        let timeouts = timeouts.validate()?;
        if certificate.proposal.block.height != self.height {
            return Err("BFT certificate is not for current height".into());
        }
        verify_commit_certificate_v1(&self.set, &self.round_proposers, certificate)?;
        // Rounds select proposers inside the current height. Once any block
        // commits, advance the persistent cross-height priority exactly once.
        let next_height_priority =
            BftProposerPriorityV1::after_round(&self.set, &self.height_start_priority, 0)?;
        self.height = self
            .height
            .checked_add(1)
            .ok_or_else(|| "BFT height overflow".to_string())?;
        self.round = 0;
        self.step = BftStepV1::Propose;
        self.locked_value = None;
        self.locked_round = None;
        self.valid_value = None;
        self.valid_round = None;
        self.valid_round_proof = None;
        self.round_proposers.clear();
        self.proposals.clear();
        self.votes.clear();
        self.future_round_voters.clear();
        self.local_votes.clear();
        self.prevote_quorum_timeout_armed = false;
        self.precommit_quorum_timeout_armed = false;
        self.commit_emitted.clear();
        self.proposal_equivocations.clear();
        self.height_start_priority = next_height_priority.clone();
        self.proposer_priority = next_height_priority;
        self.timeouts = timeouts;
        self.step_deadline_ms = Some(step_deadline_ms(
            now_ms,
            timeouts.for_step(BftStepV1::Propose, 0)?,
            "BFT propose timeout exceeds signed clock range",
            "BFT propose deadline overflow",
        )?);
        let proposer = self.proposer_priority.next_proposer(&self.set)?;
        self.round_proposers.insert(0, proposer.validator_id);
        Ok(())
    }

    pub(super) fn advance_to_round(
        &mut self,
        target_round: u64,
        now_ms: i64,
    ) -> Result<Vec<BftConsensusActionV1>, String> {
        if !validate_round_advance_target(
            self.round,
            target_round,
            BFT_MAX_TRACKED_ROUNDS_V1,
            BFT_MAX_ROUNDS_PER_HEIGHT_V1,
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
            BFT_MAX_TRACKED_ROUNDS_V1,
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
        self.set_step(BftStepV1::Propose, now_ms)?;
        let mut output = vec![BftConsensusActionV1::RoundAdvanced {
            height: self.height,
            round: self.round,
        }];
        if let Some(proposal) = self.proposals.remove(&target_round) {
            output.extend(self.receive_proposal(proposal, true, now_ms)?);
        }
        for phase in [BftVotePhaseV1::Prevote, BftVotePhaseV1::Precommit] {
            if self.votes.contains_key(&(target_round, phase)) {
                output.extend(self.on_tally_changed(target_round, phase, now_ms)?);
            }
        }
        Ok(output)
    }
}
