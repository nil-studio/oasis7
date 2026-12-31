use std::fs::File;
use std::path::{Path, PathBuf};

use oasis7_bft_protocol::{BftProposalV1, BftVoteV1};
use oasis7_consensus::tendermint_v1::{
    BftHeightProposerScheduleV1, BftProposalIntentV1, BftSigningJournalEventV1,
    BftSigningJournalV1, BftVoteIntentV1, VerifiedBftCommitCertificateV1,
};

use crate::NodeError;

const BFT_WAL_SCHEMA_VERSION: u32 = 4;
const BFT_WAL_FILE: &str = "tendermint-v1.wal.cbor";
const BFT_WAL_LOCK_FILE: &str = "tendermint-v1.wal.lock";
const BFT_WAL_ANCHOR_FILE: &str = "tendermint-v1.anchor.cbor";
const BFT_WAL_PROTECTED_FILE: &str = "tendermint-v1.protected.cbor";
const BFT_WAL_PROTECTED_MARKER_FILE: &str = "tendermint-v1.protected-mode.cbor";

pub type BftWalStateV1 = BftSigningJournalV1;
pub type BftWalEventV1 = BftSigningJournalEventV1;

pub struct BftWalStore {
    directory: PathBuf,
    state: BftWalStateV1,
    local_validator_id: String,
    local_signing_public_key: String,
    _lock: File,
}

impl BftWalStore {
    /// Open signer state for cold recovery using only the operator-configured
    /// genesis schedule as the fixed identity anchor. The returned WAL state
    /// is untrusted until the caller has replayed complete commit history and
    /// calls `validate_schedule` with the derived schedule before signing.
    pub fn open_for_recovery(
        directory: &Path,
        genesis_schedule: &BftHeightProposerScheduleV1,
        local_validator_id: &str,
        local_signing_public_key: &str,
        has_committed_history: bool,
    ) -> Result<Self, NodeError> {
        if genesis_schedule.height() != 1
            || genesis_schedule.parent_commit_ref() != genesis_schedule.scope().genesis_hash
        {
            return Err(NodeError::Consensus {
                reason: "BFT recovery must be anchored to the configured genesis schedule".into(),
            });
        }
        Self::open(
            directory,
            genesis_schedule,
            local_validator_id,
            local_signing_public_key,
            has_committed_history,
        )
    }

    pub fn open(
        directory: &Path,
        schedule: &BftHeightProposerScheduleV1,
        local_validator_id: &str,
        local_signing_public_key: &str,
        has_committed_history: bool,
    ) -> Result<Self, NodeError> {
        if local_validator_id.trim().is_empty()
            || local_signing_public_key.len() != 64
            || !local_signing_public_key
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(NodeError::Consensus {
                reason: "BFT WAL requires a canonical local validator identity and public key"
                    .into(),
            });
        }
        ensure_directory(directory)?;
        if path_exists_without_following(directory.join(BFT_WAL_PROTECTED_MARKER_FILE).as_path())
            || path_exists_without_following(directory.join(BFT_WAL_PROTECTED_FILE).as_path())
        {
            return Err(NodeError::Consensus {
                reason: "protected BFT signer state is present; refusing local WAL downgrade"
                    .into(),
            });
        }
        let lock = acquire_wal_lock(directory)?;

        let state_path = directory.join(BFT_WAL_FILE);
        let anchor_path = directory.join(BFT_WAL_ANCHOR_FILE);
        let anchor_exists = path_exists_without_following(anchor_path.as_path());
        let state_exists = path_exists_without_following(state_path.as_path());
        if anchor_exists {
            validate_anchor(
                anchor_path.as_path(),
                schedule,
                local_validator_id,
                local_signing_public_key,
            )?;
        } else if state_exists || has_committed_history {
            return Err(NodeError::Consensus {
                reason: "BFT signer WAL anchor is missing while state/history exists; preserve evidence and stop".into(),
            });
        }
        let state = if state_exists {
            read_state(state_path.as_path())?
        } else {
            if has_committed_history || anchor_exists {
                return Err(NodeError::Consensus {
                    reason:
                        "BFT signer WAL is missing after committed history; preserve state and stop"
                            .into(),
                });
            }
            if schedule.height() != 1
                || schedule.parent_commit_ref() != schedule.scope().genesis_hash
            {
                return Err(NodeError::Consensus {
                    reason: "BFT WAL may only be initialized from the configured genesis schedule"
                        .into(),
                });
            }
            persist_anchor(
                directory,
                schedule,
                local_validator_id,
                local_signing_public_key,
            )?;
            let state = state_for_schedule(schedule, local_validator_id, local_signing_public_key);
            persist_state(directory, &state)?;
            state
        };
        validate_local_identity(
            &state,
            schedule,
            local_validator_id,
            local_signing_public_key,
        )?;
        validate_local_wal_events(&state)?;
        Ok(Self {
            directory: directory.to_path_buf(),
            state,
            local_validator_id: local_validator_id.to_string(),
            local_signing_public_key: local_signing_public_key.to_string(),
            _lock: lock,
        })
    }

    pub fn state(&self) -> &BftWalStateV1 {
        &self.state
    }

    pub fn validate_schedule(
        &self,
        schedule: &BftHeightProposerScheduleV1,
    ) -> Result<(), NodeError> {
        validate_schedule_binding(&self.state, schedule)
    }

    /// Persist the first local clock sample used to initialize this height's
    /// phase timers. Recovery must reuse this value rather than restarting
    /// timeout windows from process startup time.
    pub fn ensure_height_started_at(&mut self, now_ms: i64) -> Result<i64, NodeError> {
        if let Some(started_at_ms) = self.state.height_started_at_ms {
            return Ok(started_at_ms);
        }
        if now_ms < 0 {
            return Err(NodeError::Consensus {
                reason: "BFT height start time cannot be negative".into(),
            });
        }
        let mut next = self.state.clone();
        next.height_started_at_ms = Some(now_ms);
        self.persist(next)?;
        Ok(now_ms)
    }

    pub fn append_event(&mut self, event: BftWalEventV1) -> Result<(), NodeError> {
        if matches!(
            &event,
            BftWalEventV1::Proposal { local: true, .. } | BftWalEventV1::Vote { local: true, .. }
        ) {
            return Err(NodeError::Consensus {
                reason: "local BFT signatures must pass through a durable intent reservation"
                    .into(),
            });
        }
        if self.state.pending_commit.is_some() {
            return Err(NodeError::Consensus {
                reason: "BFT WAL already has a pending commit; height events are closed".into(),
            });
        }
        validate_event_time(&self.state, &event)?;
        if self.state.events.iter().any(|existing| existing == &event) {
            return Ok(());
        }
        let mut next = self.state.clone();
        next.events.push(event);
        self.persist(next)
    }

    pub fn reserve_proposal_intent(
        &mut self,
        intent: BftProposalIntentV1,
    ) -> Result<(), NodeError> {
        if self.state.pending_commit.is_some() {
            return Err(NodeError::Consensus {
                reason: "BFT WAL has a pending commit; proposal signing is closed".into(),
            });
        }
        require_height_start_time(&self.state)?;
        validate_proposal_intent_for_state(
            &self.state,
            &intent,
            self.local_validator_id.as_str(),
            self.local_signing_public_key.as_str(),
        )?;
        if let Some(existing) = self
            .state
            .events
            .iter()
            .filter_map(|event| local_proposal_event(event, self.local_validator_id.as_str()))
            .find(|proposal| {
                proposal.header.round == intent.header.round
                    && proposal.header.proposer_id == intent.header.proposer_id
            })
        {
            return if proposal_matches_intent(existing, &intent) {
                Ok(())
            } else {
                Err(NodeError::Consensus {
                    reason: "BFT proposal signing slot conflicts with a completed WAL decision"
                        .into(),
                })
            };
        }
        let mut next = self.state.clone();
        match next.pending_proposal_intent.as_ref() {
            Some(existing) if existing == &intent => return Ok(()),
            Some(_) => {
                return Err(NodeError::Consensus {
                    reason: "BFT WAL contains a conflicting pending proposal signing intent".into(),
                });
            }
            None => next.pending_proposal_intent = Some(intent),
        }
        self.persist(next)
    }

    pub fn append_local_proposal(
        &mut self,
        intent: &BftProposalIntentV1,
        proposal: BftProposalV1,
        now_ms: i64,
    ) -> Result<(), NodeError> {
        if self.state.pending_commit.is_some() {
            return Err(NodeError::Consensus {
                reason: "BFT WAL has a pending commit; proposal signing is closed".into(),
            });
        }
        require_height_start_time(&self.state)?;
        validate_proposal_intent_for_state(
            &self.state,
            intent,
            self.local_validator_id.as_str(),
            self.local_signing_public_key.as_str(),
        )?;
        let expected_header = intent.header.clone();
        let mut actual_header = proposal.header.clone();
        actual_header.signature_hex.clear();
        if self.state.pending_proposal_intent.as_ref() != Some(intent)
            || !expected_header.signature_hex.is_empty()
            || actual_header != expected_header
            || proposal.block != intent.block
            || proposal.valid_round_evidence != intent.valid_round_evidence
            || proposal.header.verify_signature().is_err()
            || proposal.validate_binding().is_err()
            || proposal.header.proposer_id != self.local_validator_id
            || proposal.header.public_key_hex != self.local_signing_public_key
        {
            if let Some(existing) = self
                .state
                .events
                .iter()
                .filter_map(|event| local_proposal_event(event, self.local_validator_id.as_str()))
                .find(|existing| {
                    existing.header.round == proposal.header.round
                        && existing.header.proposer_id == proposal.header.proposer_id
                })
                && existing == &proposal
                && proposal_matches_intent(existing, intent)
            {
                return Ok(());
            }
            return Err(NodeError::Consensus {
                reason: "BFT signed proposal does not match its durable intent".into(),
            });
        }
        validate_event_time(
            &self.state,
            &BftWalEventV1::Proposal {
                proposal: Box::new(proposal.clone()),
                local: true,
                now_ms,
            },
        )?;
        let mut next = self.state.clone();
        next.events.push(BftWalEventV1::Proposal {
            proposal: Box::new(proposal),
            local: true,
            now_ms,
        });
        next.pending_proposal_intent = None;
        self.persist(next)
    }

    pub fn reserve_vote_intent(&mut self, intent: BftVoteIntentV1) -> Result<(), NodeError> {
        if self.state.pending_commit.is_some() {
            return Err(NodeError::Consensus {
                reason: "BFT WAL has a pending commit; vote signing is closed".into(),
            });
        }
        require_height_start_time(&self.state)?;
        validate_vote_intent_for_state(&self.state, &intent, self.local_validator_id.as_str())?;
        if let Some(existing) = self
            .state
            .events
            .iter()
            .filter_map(|event| local_vote_event(event, self.local_validator_id.as_str()))
            .find(|vote| {
                vote.round == intent.round
                    && vote.phase == intent.phase
                    && vote.validator_id == intent.validator_id
            })
        {
            return if vote_matches_intent(existing, &intent) {
                Ok(())
            } else {
                Err(NodeError::Consensus {
                    reason: "BFT vote signing slot conflicts with a completed WAL decision".into(),
                })
            };
        }
        let mut next = self.state.clone();
        match next.pending_vote_intent.as_ref() {
            Some(existing) if existing == &intent => return Ok(()),
            Some(_) => {
                return Err(NodeError::Consensus {
                    reason: "BFT WAL contains a conflicting pending signing intent".into(),
                });
            }
            None => next.pending_vote_intent = Some(intent),
        }
        self.persist(next)
    }

    pub fn append_local_vote(
        &mut self,
        intent: &BftVoteIntentV1,
        vote: BftVoteV1,
        now_ms: i64,
    ) -> Result<(), NodeError> {
        if self.state.pending_commit.is_some() {
            return Err(NodeError::Consensus {
                reason: "BFT WAL has a pending commit; vote signing is closed".into(),
            });
        }
        require_height_start_time(&self.state)?;
        validate_vote_intent_for_state(&self.state, intent, self.local_validator_id.as_str())?;
        if self.state.pending_vote_intent.as_ref() != Some(intent)
            || vote.height != intent.height
            || vote.round != intent.round
            || vote.phase != intent.phase
            || vote.validator_id != intent.validator_id
            || vote.value != intent.value
            || vote.validator_id != self.local_validator_id
            || vote.public_key_hex != self.local_signing_public_key
            || vote.verify_signature().is_err()
        {
            if let Some(existing) = self
                .state
                .events
                .iter()
                .filter_map(|event| local_vote_event(event, self.local_validator_id.as_str()))
                .find(|existing| {
                    existing.round == vote.round
                        && existing.phase == vote.phase
                        && existing.validator_id == vote.validator_id
                })
                && existing == &vote
                && vote_matches_intent(existing, intent)
            {
                return Ok(());
            }
            return Err(NodeError::Consensus {
                reason: "BFT signed vote does not match its durable intent".into(),
            });
        }
        validate_event_time(
            &self.state,
            &BftWalEventV1::Vote {
                vote: Box::new(vote.clone()),
                local: true,
                now_ms,
            },
        )?;
        let mut next = self.state.clone();
        next.events.push(BftWalEventV1::Vote {
            vote: Box::new(vote),
            local: true,
            now_ms,
        });
        next.pending_vote_intent = None;
        self.persist(next)
    }

    pub fn reserve_commit(
        &mut self,
        verified: &VerifiedBftCommitCertificateV1,
    ) -> Result<(), NodeError> {
        require_height_start_time(&self.state)?;
        validate_schedule_binding(&self.state, verified.schedule())?;
        let certificate = verified.certificate().clone();
        let mut next = self.state.clone();
        match next.pending_commit.as_ref() {
            Some(existing) if existing == &certificate => return Ok(()),
            Some(_) => {
                return Err(NodeError::Consensus {
                    reason: "BFT WAL contains a conflicting pending commit certificate".into(),
                });
            }
            None => next.pending_commit = Some(certificate),
        }
        self.persist(next)
    }

    pub fn complete_commit(
        &mut self,
        verified: &VerifiedBftCommitCertificateV1,
    ) -> Result<(), NodeError> {
        validate_schedule_binding(&self.state, verified.schedule())?;
        if self.state.pending_commit.as_ref() != Some(verified.certificate()) {
            return Err(NodeError::Consensus {
                reason: "BFT WAL advances only after the exact verified pending certificate".into(),
            });
        }
        self.persist(state_for_schedule(
            verified.next_height_schedule(),
            self.local_validator_id.as_str(),
            self.local_signing_public_key.as_str(),
        ))
    }

    /// Reconcile the only safe crash window: the hook already committed the
    /// exact pending QC, and independent history replay proved its next-height
    /// schedule. Caller must not invoke this with a merely syntactic QC.
    pub fn complete_history_commit(
        &mut self,
        verified: &VerifiedBftCommitCertificateV1,
    ) -> Result<(), NodeError> {
        validate_schedule_binding(&self.state, verified.schedule())?;
        let schedule = verified.next_height_schedule();
        if self.state.height.checked_add(1) != Some(schedule.height())
            || self.state.pending_commit.as_ref() != Some(verified.certificate())
            || verified.certificate().proposal.block.height != self.state.height
            || verified.certificate().proposal.block.parent_commit_ref
                != self.state.parent_commit_ref
        {
            return Err(NodeError::Consensus {
                reason: "BFT WAL cannot reconcile without its exact committed pending QC".into(),
            });
        }
        self.persist(state_for_schedule(
            schedule,
            self.local_validator_id.as_str(),
            self.local_signing_public_key.as_str(),
        ))
    }

    fn persist(&mut self, next: BftWalStateV1) -> Result<(), NodeError> {
        persist_state(&self.directory, &next)?;
        self.state = next;
        Ok(())
    }
}

mod storage_io;
mod validation;
use storage_io::*;
use validation::*;

#[cfg(test)]
#[path = "node_bft_wal_tests.rs"]
mod tests;
