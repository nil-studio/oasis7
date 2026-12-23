use super::actions::PaidProposalCandidateExt;
use super::startup::{self, Hook, lock_hook};
use super::{NodeBftStatusV3, SelectedNodeBftConfigV3, error};
use crate::{
    NodeBftExecutionContextV3, NodeCommittedActionBatch, NodeConfig, NodeConsensusAction, NodeError,
};
use oasis7_consensus::tendermint_v3::*;
use oasis7_protected_bft::protected_bft_v3::{BftSignerCheckpointV3, BftSignerLeaseV3};
#[path = "node_bft_v3_worker_peer.rs"]
pub(super) mod peer;
use std::collections::VecDeque;
use std::sync::{
    Arc, Condvar, Mutex,
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
pub(super) struct Worker {
    pub config: NodeConfig,
    pub selected: SelectedNodeBftConfigV3,
    pub hook: Hook,
    pub lease: super::private_exchange::NodeBftSharedSignerV3,
    pub peers: peer::PeerRuntime,
    pub checkpoint: BftSignerCheckpointV3,
    pub schedule: BftHeaderHeightScheduleV3,
    pub machine: BftConsensusMachineV3,
    pub effects: VecDeque<BftConsensusActionV3>,
    pub pending: Arc<Mutex<Vec<NodeConsensusAction>>>,
    pub pending_bytes: Arc<AtomicUsize>,
    pub memory_budget: oasis7_proto::memory_budget::MemoryBudget,
    pub state: Arc<Mutex<crate::node_runtime_core::RuntimeState>>,
    pub last_commit: Instant,
    pub recovery_batches: Arc<Mutex<Vec<NodeCommittedActionBatch>>>,
    pub batches: Arc<(Mutex<Vec<NodeCommittedActionBatch>>, Condvar)>,
}
// Test-only observation: never block on the status mutex, emit synchronous
// logs, or retain candidate data. The most recent 128 stage records are
// exposed with the existing test-visible status snapshot.
struct StageProbe {
    #[cfg(any(test, feature = "test-hooks"))]
    entry: Option<StageProbeEntry>,
}
#[cfg(any(test, feature = "test-hooks"))]
struct StageProbeEntry {
    state: Arc<Mutex<crate::node_runtime_core::RuntimeState>>,
    ordinal: u64,
    start: Instant,
}
impl Drop for StageProbe {
    fn drop(&mut self) {
        #[cfg(any(test, feature = "test-hooks"))]
        if let Some(entry) = &self.entry
            && let Ok(mut state) = entry.state.try_lock()
            && let Some(status) = state.bft_v3_status.as_mut()
        {
            status.exit_stage(entry.ordinal, entry.start.elapsed().as_millis());
        }
    }
}
impl Worker {
    fn stage_probe(&self, stage: &'static str) -> StageProbe {
        #[cfg(any(test, feature = "test-hooks"))]
        {
            let entry = self.state.try_lock().ok().and_then(|mut state| {
                let ordinal = state.bft_v3_status.as_mut()?.enter_stage(
                    self.schedule.height(),
                    self.machine.round(),
                    stage,
                );
                Some(StageProbeEntry {
                    state: self.state.clone(),
                    ordinal,
                    start: Instant::now(),
                })
            });
            StageProbe { entry }
        }
        #[cfg(not(any(test, feature = "test-hooks")))]
        {
            let _ = stage;
            StageProbe {}
        }
    }
    pub(super) fn run(mut self, stop: mpsc::Receiver<()>) -> Result<(), NodeError> {
        self.publish_recovered_completions()?;
        self.publish_status();
        self.publish_peer_view()?;
        loop {
            match stop.try_recv() {
                Ok(()) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                Err(mpsc::TryRecvError::Empty) => {}
            }
            if self.checkpoint.state.history.len() >= 64 {
                return Err(error("wire-3 H prefix capacity exhausted"));
            }
            // Recover every original durable local decision before accepting
            // peer input that could select a different QC or signing slot.
            if let Some(c) = self
                .checkpoint
                .state
                .journal
                .as_ref()
                .and_then(|j| j.pending_commit.clone())
            {
                self.apply_commit(c)?;
                continue;
            }
            if let Some(p) = self
                .checkpoint
                .state
                .journal
                .as_ref()
                .and_then(|j| j.pending_proposal_intent.clone())
            {
                self.sign_proposal(p)?;
            }
            if let Some(v) = self
                .checkpoint
                .state
                .journal
                .as_ref()
                .and_then(|j| j.pending_vote_intent.clone())
            {
                self.sign_vote(v)?;
            }
            while let Some(effect) = self.effects.pop_front() {
                match effect {
                    BftConsensusActionV3::SignVote(v) => self.sign_vote(v)?,
                    BftConsensusActionV3::Commit(c) => self.apply_commit(*c)?,
                    BftConsensusActionV3::RoundAdvanced { .. } => {}
                }
            }
            if self.checkpoint.state.history.len() >= 64 {
                continue;
            }
            self.process_rotation_request()?;
            self.poll_peers()?;
            if self.checkpoint.state.history.len() >= 64 {
                continue;
            }
            if super::membership::active_key(&self.selected, &self.schedule).is_none() {
                self.publish_status();
                match stop.recv_timeout(Duration::from_millis(10)) {
                    Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                }
            }
            if !self.peers.is_catching_up() {
                self.propose()?;
            }
            let now = self
                .signer()?
                .protected_time_ms()
                .map_err(|_| error("wire-3 protected clock unavailable"))?;
            let mut next = self.machine.clone();
            let effects = next
                .on_timeout(now, &self.selected.binding.local_validator_id)
                .map_err(error)?;
            if !effects.is_empty() {
                let mut journal = self.journal()?;
                journal
                    .events
                    .push(BftSigningJournalEventV3::Timeout { now_ms: now });
                self.advance(journal)?;
                self.machine = next;
                self.effects.extend(effects);
            }
            self.publish_status();
            match stop.recv_timeout(Duration::from_millis(10)) {
                Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
        }
    }
    fn publish_recovered_completions(&self) -> Result<(), NodeError> {
        super::completions::publish(
            &self.recovery_batches,
            &self.pending,
            &self.pending_bytes,
            &self.batches,
            self.config.max_committed_action_batches,
            self.config.max_committed_action_batch_bytes,
        )
    }
    pub(super) fn signer(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, Box<dyn BftSignerLeaseV3>>, NodeError> {
        self.lease
            .lock()
            .map_err(|_| error("wire-3 shared signer poisoned"))
    }
    fn publish_peer_view(&self) -> Result<(), NodeError> {
        if let Some(network) = &self.selected.network {
            network
                .execution
                .publish(self.schedule.clone(), self.checkpoint.state.history.clone())
                .map_err(error)?;
        }
        Ok(())
    }
    fn journal(&self) -> Result<BftSigningJournalV3, NodeError> {
        self.checkpoint
            .state
            .journal
            .clone()
            .ok_or_else(|| error("wire-3 journal missing"))
    }
    fn advance(&mut self, journal: BftSigningJournalV3) -> Result<(), NodeError> {
        verify_bft_signing_journal_transition_v3(
            &self.journal()?,
            &journal,
            self.schedule.active_set(),
            &self.schedule,
            self.selected.binding.timeouts,
        )
        .map_err(error)?;
        let mut candidate = self.checkpoint.state.candidate();
        candidate.journal = Some(journal);
        let checkpoint = self
            .signer()?
            .advance(
                self.checkpoint.state.revision,
                &self.checkpoint.state.state_digest,
                candidate,
            )
            .map_err(|_| error("wire-3 journal reservation rejected"))?;
        self.checkpoint = checkpoint;
        Ok(())
    }
    fn propose(&mut self) -> Result<(), NodeError> {
        if self
            .schedule
            .expected_proposer_for_round(self.machine.round())
            .map_err(error)?
            != self.selected.binding.local_validator_id
        {
            return Ok(());
        }
        if self
            .machine
            .proposal_for_round(self.machine.round())
            .is_some()
            || self.last_commit.elapsed() < self.config.tick_interval
        {
            return Ok(());
        }
        let value = if let Some((id, _)) = self.machine.valid() {
            self.journal()?
                .events
                .into_iter()
                .find_map(|event| match event {
                    BftSigningJournalEventV3::Proposal { proposal, .. }
                        if proposal.header.block_id == id =>
                    {
                        Some(proposal.block)
                    }
                    _ => None,
                })
                .ok_or_else(|| error("wire-3 valid value lacks original public proposal"))?
        } else {
            let mut hook = lock_hook(&self.hook)?;
            let expected = NodeBftExecutionContextV3::from_schedule(&self.schedule);
            if hook
                .current_bft_v3_execution_context(&self.schedule)
                .map_err(|_| error("wire-3 current parent unavailable"))?
                != expected
            {
                return Err(error("wire-3 build parent mismatch"));
            }
            use super::actions::LocalCandidate;
            let local = match hook
                .pending_bft_v3_private_candidate(&expected)
                .map_err(|_| error("wire-3 original private reservation recovery failed"))?
            {
                Some(original) => LocalCandidate::Owned(original),
                None => {
                    let Some(actions) = super::actions::select_current_paid(
                        &mut *self
                            .pending
                            .lock()
                            .map_err(|_| error("wire-3 pending queue poisoned"))?,
                        &self.pending_bytes,
                        &expected,
                        self.config.max_engine_pending_consensus_actions,
                        &self.memory_budget,
                    )?
                    else {
                        return Ok(());
                    };
                    actions.build_candidate(&mut **hook, &self.schedule, &expected)?
                }
            };
            let (private, originals) = match &local {
                LocalCandidate::Owned(value) => (value, None),
                LocalCandidate::Paid(value, proposal) => (&**value, Some(proposal.actions())),
            };
            startup::validate_private_with_originals(
                &self.config,
                &mut **hook,
                &self.schedule,
                private,
                &self.selected,
                originals,
            )?;
            let digest = hook
                .retain_bft_v3_private_candidate(&expected, private)
                .map_err(|_| error("wire-3 original private candidate retention failed"))?;
            if !canonical_digest(&digest) {
                return Err(error("wire-3 private retention receipt malformed"));
            }
            match local {
                LocalCandidate::Owned(value) => value.public_value,
                LocalCandidate::Paid(value, _) => value.public_value.clone(),
            }
        };
        let intent = self
            .machine
            .proposal_intent(value, &self.selected.binding.local_validator_id)
            .map_err(error)?;
        self.sign_proposal(intent)
    }
    fn sign_proposal(&mut self, intent: BftProposalIntentV3) -> Result<(), NodeError> {
        if self
            .machine
            .proposal_intent(
                intent.block.clone(),
                &self.selected.binding.local_validator_id,
            )
            .map_err(error)?
            != intent
        {
            return Err(error("wire-3 proposal intent changed"));
        }
        startup::candidate(
            &self.config,
            &self.hook,
            &self.schedule,
            &intent.block,
            &self.selected,
        )?;
        let mut journal = self.journal()?;
        if let Some(pending) = &journal.pending_proposal_intent {
            if pending != &intent {
                return Err(error("different wire-3 proposal already reserved"));
            }
        } else {
            journal.pending_proposal_intent = Some(intent.clone());
            self.advance(journal)?;
        }
        let stage = self.stage_probe("sign_proposal");
        let (proposal, checkpoint) = self
            .signer()?
            .sign_proposal(self.checkpoint.state.revision, &intent)
            .map_err(|_| error("wire-3 protected proposal signing failed"))?;
        drop(stage);
        let mut unsigned = proposal.header.clone();
        unsigned.signature_hex.clear();
        if unsigned != intent.header
            || proposal.block != intent.block
            || proposal.valid_round_evidence != intent.valid_round_evidence
        {
            return Err(error("wire-3 provider signed a different proposal"));
        }
        self.checkpoint = checkpoint;
        startup::candidate(
            &self.config,
            &self.hook,
            &self.schedule,
            &proposal.block,
            &self.selected,
        )?;
        let now = self
            .journal()?
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                BftSigningJournalEventV3::Proposal {
                    proposal: p,
                    local: true,
                    now_ms,
                } if **p == proposal => Some(*now_ms),
                _ => None,
            })
            .ok_or_else(|| error("wire-3 signed proposal missing from protected journal"))?;
        self.effects.extend(
            self.machine
                .receive_proposal(proposal.clone(), true, now)
                .map_err(error)?,
        );
        self.broadcast(BftPublicPeerMessageV3::Proposal(Box::new(proposal)));
        Ok(())
    }
    fn sign_vote(&mut self, intent: BftVoteIntentV3) -> Result<(), NodeError> {
        let mismatched_position =
            intent.height != self.schedule.height() || intent.round != self.machine.round();
        if mismatched_position
            && retired_unreserved_vote(
                &intent,
                self.schedule.height(),
                self.machine.round(),
                self.journal()?.pending_vote_intent.as_ref(),
            )
        {
            return Ok(());
        }
        let exact = self
            .machine
            .vote_intent(
                intent.validator_id.clone(),
                intent.phase,
                intent.value.clone(),
                intent.round,
            )
            .map_err(error)?;
        if exact.is_none() {
            return Ok(());
        }
        if exact.as_ref() != Some(&intent) {
            return Err(error("wire-3 vote intent changed"));
        }
        if let oasis7_bft_protocol::v3::BftVoteValueV3::Block { block_id } = &intent.value {
            let value = self
                .journal()?
                .events
                .into_iter()
                .rev()
                .find_map(|event| match event {
                    BftSigningJournalEventV3::Proposal { proposal, .. }
                        if &proposal.header.block_id == block_id =>
                    {
                        Some(proposal.block)
                    }
                    _ => None,
                })
                .ok_or_else(|| error("wire-3 vote lacks its original proposal"))?;
            startup::candidate(
                &self.config,
                &self.hook,
                &self.schedule,
                &value,
                &self.selected,
            )?;
        }
        let mut journal = self.journal()?;
        if let Some(pending) = &journal.pending_vote_intent {
            if pending != &intent {
                return Err(error("different wire-3 vote already reserved"));
            }
        } else {
            journal.pending_vote_intent = Some(intent.clone());
            self.advance(journal)?;
        }
        let stage = self.stage_probe("sign_vote");
        let (vote, checkpoint) = self
            .signer()?
            .sign_vote(self.checkpoint.state.revision, &intent)
            .map_err(|_| error("wire-3 protected vote signing failed"))?;
        drop(stage);
        if vote.height != intent.height
            || vote.round != intent.round
            || vote.phase != intent.phase
            || vote.value != intent.value
            || vote.validator_id != intent.validator_id
        {
            return Err(error("wire-3 provider signed a different vote"));
        }
        self.checkpoint = checkpoint;
        let now = self
            .journal()?
            .events
            .iter()
            .rev()
            .find_map(|e| match e {
                BftSigningJournalEventV3::Vote {
                    vote: v,
                    local: true,
                    now_ms,
                } if **v == vote => Some(*now_ms),
                _ => None,
            })
            .ok_or_else(|| error("wire-3 signed vote missing from journal"))?;
        self.effects.extend(
            self.machine
                .record_local_vote(vote.clone(), now)
                .map_err(error)?,
        );
        self.broadcast(BftPublicPeerMessageV3::Vote(Box::new(vote)));
        Ok(())
    }
    fn apply_commit(&mut self, certificate: FormalBftCertifiedHeaderV3) -> Result<(), NodeError> {
        let token = startup::verify_bft_v3_authority_commit(&self.schedule, &certificate)?;
        let committed = certificate.clone();
        let value = BftHeaderValueV3 {
            header: certificate.header.clone(),
            execution_commitment: certificate.execution_commitment.clone(),
        };
        let stage = self.stage_probe("commit_candidate_validate");
        let private = startup::candidate(
            &self.config,
            &self.hook,
            &self.schedule,
            &value,
            &self.selected,
        )?;
        drop(stage);
        if private.actions_cbor.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
            return Err(error("wire-3 committed private bytes rejected"));
        }
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
            .map_err(|_| error("wire-3 committed private bytes rejected"))?;
        let raw_bytes = private.actions_cbor.clone();
        let raw = memory
            .reserve(
                raw_bytes.capacity(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .map_err(|_| error("wire-3 committed private bytes rejected"))?
            .retain(raw_bytes);
        let mut work = raw.len().saturating_mul(4).saturating_add(4096);
        let paid =
            decode_paid_committed_actions(&value, &private, raw, &memory, &mut work, &mut || false)
                .map_err(|err| {
                    match err {
                        PaidWorkerCommitError::Binding(msg) => {
                            let _ = msg;
                        }
                        PaidWorkerCommitError::Actions(decode_err) => {
                            let _ = decode_err;
                        }
                    }
                    error("wire-3 committed private bytes rejected")
                })?;
        if let Some(network) = &self.selected.network {
            network.execution.invalidate_parent().map_err(error)?;
        }
        if super::membership::active_key(&self.selected, &self.schedule).is_some() {
            let mut journal = self.journal()?;
            if let Some(pending) = &journal.pending_commit {
                if pending != &certificate {
                    return Err(error("different wire-3 commit already reserved"));
                }
            } else {
                journal.pending_commit = Some(certificate.clone());
                self.advance(journal)?;
            }
        }
        let stage = self.stage_probe("append_qc");
        let checkpoint = self
            .signer()?
            .append_committed_certificate(
                self.checkpoint.state.revision,
                &self.checkpoint.state.state_digest,
                certificate,
            )
            .map_err(|_| error("wire-3 protected QC append failed"))?;
        drop(stage);
        self.checkpoint = checkpoint;
        self.selected
            .capacity_exhausted
            .store(self.checkpoint.state.history.len() >= 64, Ordering::Release);
        let stage = self.stage_probe("apply_world");
        let result = lock_hook(&self.hook)?
            .commit_bft_v3_certificate(token.clone())
            .map_err(|_| error("wire-3 durable actual commit failed"))?;
        startup::validate_result(&token, &result)?;
        drop(stage);
        let stage = self.stage_probe("confirm_applied");
        let checkpoint = self
            .signer()?
            .confirm_applied(
                self.checkpoint.state.revision,
                &self.checkpoint.state.state_digest,
                result.height,
                &result.header_id,
                &result.driver_install_digest,
            )
            .map_err(|_| error("wire-3 applied install confirmation failed"))?;
        drop(stage);
        let _publication = self.stage_probe("commit_to_status");
        self.checkpoint = checkpoint;
        if self.checkpoint.state.pending_driver_apply.is_some()
            || self
                .checkpoint
                .state
                .applied_installs
                .last()
                .is_none_or(|r| {
                    r.height != result.height
                        || r.header_id != result.header_id
                        || r.driver_install_digest != result.driver_install_digest
                })
        {
            return Err(error("wire-3 provider omitted exact applied receipt"));
        }
        let now = self
            .signer()?
            .protected_time_ms()
            .map_err(|_| error("wire-3 protected clock unavailable"))?;
        let c = token.bound_header().commitment();
        {
            let mut pending = self
                .pending
                .lock()
                .map_err(|_| error("wire-3 pending queue poisoned"))?;
            crate::node_runtime_batch_retention::retire_completed_pending_actions(
                &mut pending,
                &self.pending_bytes,
                paid.actions(),
            );
        }
        let actions = paid.actions().to_vec();
        drop(paid);
        crate::push_committed_action_batch(
            &self.batches,
            NodeCommittedActionBatch {
                height: c.height,
                slot: token.certificate().proposal.round,
                epoch: c.authority_epoch,
                block_hash: result.header_id.clone(),
                action_root: c.action_root.clone(),
                committed_at_unix_ms: now,
                actions,
            },
            self.config.max_committed_action_batches,
            self.config.max_committed_action_batch_bytes,
        );
        self.broadcast(BftPublicPeerMessageV3::Commit(Box::new(committed)));
        self.peers.height_advanced();
        self.schedule = token.next_height_schedule().clone();
        startup::validate_schedule(&self.schedule, &self.selected)?;
        {
            let lease = self.lease.clone();
            let mut signer = lease.lock().map_err(|_| error("wire-3 signer poisoned"))?;
            super::membership::install(
                &self.selected,
                &self.schedule,
                &result,
                &mut **signer,
                &mut self.checkpoint,
            )?;
        }
        self.publish_peer_view()?;
        self.last_commit = Instant::now();
        if self.checkpoint.state.history.len() >= 64 {
            self.publish_status();
            return Ok(());
        }
        if super::membership::active_key(&self.selected, &self.schedule).is_none() {
            let (machine, _) = startup::restore(
                &self.selected,
                &self.schedule,
                &self.checkpoint,
                &self.hook,
                &self.config,
            )?;
            self.machine = machine;
            self.effects.clear();
            self.publish_status();
            return Ok(());
        }
        let checkpoint = self
            .signer()?
            .start_height_timer(self.checkpoint.state.revision)
            .map_err(|_| error("wire-3 successor timer rejected"))?;
        self.checkpoint = checkpoint;
        let (machine, effects) = startup::restore(
            &self.selected,
            &self.schedule,
            &self.checkpoint,
            &self.hook,
            &self.config,
        )?;
        self.machine = machine;
        self.effects = effects.into();
        self.publish_status();
        Ok(())
    }
    fn publish_status(&self) {
        let mut state = crate::runtime_util::lock_state(&self.state);
        #[cfg(any(test, feature = "test-hooks"))]
        let stage_trace = state
            .bft_v3_status
            .as_mut()
            .map(|status| std::mem::take(&mut status.stage_trace))
            .unwrap_or_default();
        state.bft_v3_status = Some(NodeBftStatusV3 {
            #[cfg(any(test, feature = "test-hooks"))]
            stage_trace,
            running: true,
            height: self.schedule.height(),
            round: self.machine.round(),
            committed_height: self.schedule.height().saturating_sub(1),
            durable_event_count: self
                .checkpoint
                .state
                .journal
                .as_ref()
                .map_or(0, |j| j.events.len()),
            blocked_reason: None,
            observation: Some(super::NodeBftObservationV1 {
                observed_at_unix_ms: crate::runtime_util::now_unix_ms(),
                world_id: self.schedule.scope().world_id.clone(),
                chain_id: self.schedule.scope().chain_id.clone(),
                operator_instance_id: self.selected.binding.operator_instance_id.clone(),
                authority_epoch: self.schedule.authority_epoch(),
                height: self.schedule.height(),
                round: self.machine.round(),
                active_set_hash: self.schedule.active_set().set_hash().into(),
                pending_set_hash: self
                    .schedule
                    .pending_transition()
                    .map(|t| t.new_validator_set_hash.clone()),
                binding_digest: self.checkpoint.state.binding_digest.clone(),
                checkpoint_revision: self.checkpoint.state.revision,
                observed_lease_generation: self.checkpoint.lease_generation,
                window_start_height: self.selected.binding.initial_schedule().height(),
                committed_window_heights: self.checkpoint.state.history.len(),
                pending_driver_apply: self.checkpoint.state.pending_driver_apply.is_some(),
                last_applied_height: self
                    .checkpoint
                    .state
                    .applied_installs
                    .last()
                    .map(|r| r.height),
                last_applied_header_id: self
                    .checkpoint
                    .state
                    .applied_installs
                    .last()
                    .map(|r| r.header_id.clone()),
            }),
        });
        state.tick_count = state.tick_count.saturating_add(1);
        state.last_tick_unix_ms = Some(crate::runtime_util::now_unix_ms());
        let s = &mut state.consensus;
        s.mode = crate::NodeConsensusMode::TendermintV3;
        s.latest_height = self.schedule.height().saturating_sub(1);
        s.committed_height = s.latest_height;
        s.network_committed_height = s.latest_height;
        s.replication_persisted_height = s.latest_height;
        s.validator_set_hash = self.schedule.active_set().set_hash().into();
        if let Some(last) = self.checkpoint.state.history.last() {
            s.last_block_hash = last.header.block_id().ok();
            s.last_execution_height = last.execution_commitment.height;
            s.last_execution_block_hash = Some(last.header.execution_commitment_hash.clone());
            s.last_execution_state_root =
                Some(last.execution_commitment.execution_state_root.clone());
        }
    }
}
fn canonical_digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.selected.rotation_requests.close();
        self.peers.cancel();
        if let Some(network) = &self.selected.network {
            network.execution.stop_serving();
        }
    }
}

// Volatile effects can be overtaken by a later event in one inbound batch.
// The protected original intent is never retired; replay/recovery must finish
// it or fail-stop. This predicate is deliberately specific to SignVote, so an
// older-round independently verified Commit remains admissible.
fn retired_unreserved_vote(
    intent: &BftVoteIntentV3,
    height: u64,
    round: u64,
    reserved: Option<&BftVoteIntentV3>,
) -> bool {
    (intent.height != height || intent.round != round) && reserved != Some(intent)
}

#[derive(Debug)]
pub(crate) enum PaidWorkerCommitError {
    Binding(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
}

/// Decode committed private candidate actions under `MemoryBudget`,
/// verifying binding against the committed `BftHeaderValueV3` and dropping
/// `raw_actions` before returning `PaidPrivateActions`.
pub(crate) fn decode_paid_committed_actions(
    expected_value: &BftHeaderValueV3,
    candidate: &crate::NodeBftPrivateCandidateV3,
    raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut usize,
    cancel: &mut dyn FnMut() -> bool,
) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, PaidWorkerCommitError>
{
    if raw_actions.as_slice() != candidate.actions_cbor.as_slice() {
        return Err(PaidWorkerCommitError::Binding(
            "budgeted committed actions differ from candidate wire bytes".into(),
        ));
    }
    if candidate.public_value != *expected_value {
        return Err(PaidWorkerCommitError::Binding(
            "committed candidate public value differs from verified header".into(),
        ));
    }
    let bound = expected_value
        .validate_binding()
        .map_err(PaidWorkerCommitError::Binding)?;
    let paid = oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
        &bound,
        &raw_actions,
        memory,
        work,
        cancel,
    )
    .map_err(PaidWorkerCommitError::Actions)?;
    drop(raw_actions);
    Ok(paid)
}

#[cfg(test)]
mod paid_worker_commit_tests {
    use super::*;

    #[test]
    fn paid_worker_commit_decode_drops_raw_wire_and_recovers_on_errors() {
        use oasis7_bft_protocol::{
            v2::BftScopeV2,
            v3::{BFT_PROTOCOL_VERSION_V3, BftBlockHeaderV3, actions_cbor_digest_v3},
        };
        use oasis7_consensus::{
            node_consensus_action::{NodeConsensusAction, compute_consensus_action_root},
            private_actions_budget_v3::DecodeError,
            tendermint_v3::FormalBftExecutionCommitmentV1,
        };
        use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

        let h = |n: u8| format!("{n:02x}").repeat(32);
        let payload = serde_cbor::to_vec(&serde_json::json!({ "kind": "ping" })).unwrap();
        let actions = vec![NodeConsensusAction::from_payload(1, "player-1", payload).unwrap()];
        let actions_cbor = serde_cbor::to_vec(&actions).unwrap();
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: h(1),
            scope: BftScopeV2 {
                world_id: "worker-paid".into(),
                chain_id: "chain".into(),
                genesis_hash: h(2),
            },
            height: 4,
            parent_commit_ref: h(3),
            parent_tick: 3,
            parent_semantic_state_root: h(4),
            authority_epoch: 1,
            active_validator_set_hash: h(5),
            schedule_policy_hash: h(6),
            manifest_hash: h(7),
            post_manifest_hash: h(7),
            action_root: compute_consensus_action_root(&actions).unwrap(),
            event_root: h(8),
            execution_state_root: h(9),
            state_root: h(10),
            projection_root: h(11),
            result_root: h(12),
            transition: None,
            transition_ref: None,
        };
        let header = BftBlockHeaderV3 {
            protocol_version: BFT_PROTOCOL_VERSION_V3,
            execution_commitment_hash: commitment.digest().unwrap(),
            actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
        };
        let expected_value = BftHeaderValueV3 {
            header,
            execution_commitment: commitment,
        };
        let candidate = crate::NodeBftPrivateCandidateV3 {
            public_value: expected_value.clone(),
            actions_cbor: actions_cbor.clone(),
        };
        let memory = MemoryBudget::new(16 << 20, 0).unwrap();
        let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
            pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes)
        };
        let decode_limit = 4 * actions_cbor.len();

        // Mismatched raw bytes rejected before decode and refunded cleanly.
        let mut wrong = actions_cbor.clone();
        wrong[0] ^= 1;
        assert!(matches!(
            decode_paid_committed_actions(
                &expected_value,
                &candidate,
                reserve_raw(&memory, wrong),
                &memory,
                &mut { decode_limit },
                &mut || false,
            ),
            Err(PaidWorkerCommitError::Binding(_))
        ));
        assert_eq!(memory.used(), 0);

        // Candidate public_value mismatch rejected before decode and refunded.
        let mut wrong_candidate = candidate.clone();
        wrong_candidate.public_value.header.actions_cbor_digest = h(99);
        assert!(matches!(
            decode_paid_committed_actions(
                &expected_value,
                &wrong_candidate,
                reserve_raw(&memory, actions_cbor.clone()),
                &memory,
                &mut { decode_limit },
                &mut || false,
            ),
            Err(PaidWorkerCommitError::Binding(_))
        ));
        assert_eq!(memory.used(), 0);

        // Foreign pool rejected without leaking either pool.
        let foreign = MemoryBudget::new(16 << 20, 0).unwrap();
        assert!(matches!(
            decode_paid_committed_actions(
                &expected_value,
                &candidate,
                reserve_raw(&foreign, actions_cbor.clone()),
                &memory,
                &mut { decode_limit },
                &mut || false,
            ),
            Err(PaidWorkerCommitError::Actions(DecodeError::WrongOwner))
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), 0);

        // Cancellation refunds cleanly.
        assert!(matches!(
            decode_paid_committed_actions(
                &expected_value,
                &candidate,
                reserve_raw(&memory, actions_cbor.clone()),
                &memory,
                &mut { decode_limit },
                &mut || true,
            ),
            Err(PaidWorkerCommitError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(memory.used(), 0);

        // Success: drops raw bytes while retaining PaidPrivateActions under memory.
        let raw = reserve_raw(&memory, actions_cbor);
        let paid = decode_paid_committed_actions(
            &expected_value,
            &candidate,
            raw,
            &memory,
            &mut { decode_limit },
            &mut || false,
        )
        .unwrap();
        assert!(paid.uses_budget(&memory));
        assert_eq!(paid.actions(), actions.as_slice());
        assert_eq!(memory.used(), paid.reserved_bytes());
        drop(paid);
        assert_eq!(memory.used(), 0);
    }
}
