use super::{SelectedNodeBftConfigV3, error, worker};
use crate::{
    NodeBftExecutionCommitResultV3, NodeBftExecutionContextV3, NodeBftPrivateCandidateV3,
    NodeError, NodeExecutionHook, NodeRuntime,
};
use oasis7_consensus::{
    AuthorityCommitProof, AuthorityCommitVerifier, BftV3AuthorityCommitVerifier,
    CommitCandidateRef, TrustedCommitAnchor, VerifiedAuthorityCommit, tendermint_v3::*,
};
use oasis7_protected_bft::protected_bft_v3::{BftSignerCheckpointV3, BftSignerProviderV3};
use std::sync::{Arc, Mutex, atomic::Ordering, mpsc};
pub(super) type Hook = Arc<Mutex<Box<dyn NodeExecutionHook>>>;
pub(super) fn verify_bft_v3_authority_commit(
    schedule: &BftHeaderHeightScheduleV3,
    certificate: &FormalBftCertifiedHeaderV3,
) -> Result<VerifiedBftHeaderCertificateV3, NodeError> {
    let verifier = BftV3AuthorityCommitVerifier::new();
    let anchor = TrustedCommitAnchor::bft_v3(schedule.clone());
    let candidate = CommitCandidateRef::bft_v3(Some(schedule.height()), None);
    let proof = AuthorityCommitProof::bft_v3(certificate.clone());
    verifier
        .verify_authority_commit(&anchor, &candidate, &proof)
        .and_then(VerifiedAuthorityCommit::into_bft_v3)
        .map_err(|err| error(err.to_string()))
}
pub(super) fn lock_hook(
    hook: &Hook,
) -> Result<std::sync::MutexGuard<'_, Box<dyn NodeExecutionHook>>, NodeError> {
    hook.lock()
        .map_err(|_| error("wire-3 execution hook poisoned"))
}
pub(super) fn validate_schedule(
    schedule: &BftHeaderHeightScheduleV3,
    selected: &SelectedNodeBftConfigV3,
) -> Result<(), NodeError> {
    if !selected.membership_enabled
        && (schedule
            .active_set()
            .validator(&selected.binding.local_validator_id)
            .is_none()
            || schedule.pending_transition().is_some()
            || schedule.last_activation_height() > 0)
    {
        return Err(error(
            "wire-3 local validator must be active and membership transitions are not enabled",
        ));
    }
    Ok(())
}
pub(super) fn validate_runtime(
    runtime: &NodeRuntime,
    selected: &SelectedNodeBftConfigV3,
) -> Result<(), NodeError> {
    let b = &selected.binding;
    b.validate().map_err(|_| error("wire-3 binding rejected"))?;
    validate_schedule(b.initial_schedule(), selected)?;
    if let Some(network) = &selected.network {
        if network.transport.context() != &BftPeerContextV3::from_handoff(b.handoff()) {
            return Err(error("wire-3 peer transport differs from qualified H"));
        }
        if network.transport.peers().is_empty() || network.transport.peers().len() > 256 {
            return Err(error("wire-3 peer routes missing or oversized"));
        }
        network.exchange.validate_binding(b).map_err(error)?;
        if super::membership::active_key(selected, b.initial_schedule()).is_some() {
            network
                .exchange
                .ensure_local_ready(b.initial_schedule())
                .map_err(error)?;
        }
    } else if b.initial_schedule().active_set().validators().len() != 1 {
        return Err(error(
            "wire-3 multiple validators require explicit public and private peer planes",
        ));
    }
    runtime
        .config
        .network_policy
        .validate_for_runtime_role(runtime.config.role)?;
    if b.scope.world_id != runtime.config.world_id
        || b.local_validator_id != runtime.config.node_id
        || runtime.config.network_policy.node_role_claim
            != oasis7_proto::distributed_dht::PeerNodeRole::ValidatorCore
        || runtime.config.gossip.is_some()
        || runtime.local_execution_bootstrap.is_some()
        || runtime.local_execution_genesis_bootstrap.is_some()
        || runtime.replication_network_consensus_enabled
    {
        return Err(error(
            "wire-3 Node scope/role/bootstrap or peer transport is unsupported",
        ));
    }
    let replication = runtime
        .config
        .replication
        .as_ref()
        .ok_or_else(|| error("wire-3 Node requires durable replication configuration"))?;
    if replication.consensus_signer()?.is_some() {
        return Err(error("wire-3 Node refuses a local consensus signing key"));
    }
    if !selected.membership_enabled
        && !b.provisioned_signing_keys.iter().any(|key| {
            b.initial_schedule()
                .active_set()
                .validator(&b.local_validator_id)
                .is_some_and(|v| v.public_key_hex == key.public_key_hex)
        })
    {
        return Err(error(
            "wire-3 local validator has no provisioned protected key",
        ));
    }
    Ok(())
}
pub(super) fn candidate(
    config: &crate::NodeConfig,
    hook: &Hook,
    schedule: &BftHeaderHeightScheduleV3,
    value: &BftHeaderValueV3,
    selected: &SelectedNodeBftConfigV3,
) -> Result<NodeBftPrivateCandidateV3, NodeError> {
    validate_schedule(schedule, selected)?;
    value
        .validate_for_schedule(schedule)
        .map_err(|_| error("wire-3 public value differs from schedule"))?;
    if !selected.membership_enabled
        && (value.execution_commitment.transition.is_some()
            || value.execution_commitment.transition_ref.is_some())
    {
        return Err(error("wire-3 Node transition activation is not enabled"));
    }
    let mut hook = lock_hook(hook)?;
    let private = hook
        .load_bft_v3_private_candidate(value)
        .map_err(|_| error("wire-3 original private candidate missing"))?;
    validate_private(config, &mut **hook, schedule, &private, selected)?;
    if private.public_value != *value {
        return Err(error("wire-3 loaded private value changed"));
    }
    Ok(private)
}
pub(super) fn validate_private(
    config: &crate::NodeConfig,
    hook: &mut dyn NodeExecutionHook,
    schedule: &BftHeaderHeightScheduleV3,
    candidate: &NodeBftPrivateCandidateV3,
    selected: &SelectedNodeBftConfigV3,
) -> Result<(), NodeError> {
    validate_private_with_originals(config, hook, schedule, candidate, selected, None)
}

#[derive(Debug)]
pub(super) enum PaidStartupError {
    Policy(NodeError),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
}

pub(super) struct PaidStartupPolicy<'a> {
    pub(super) config: &'a crate::NodeConfig,
    pub(super) expected_chain_id: &'a str,
    pub(super) schedule: Option<&'a BftHeaderHeightScheduleV3>,
    pub(super) membership_enabled: bool,
}

/// Validate and decode a V3 startup candidate under `MemoryBudget`.
/// Enforces schedule, membership transition, count, payload size, and payload auth
/// checks; any failure drops decoded actions and refunds their budget immediately.
pub(super) fn decode_paid_startup_actions(
    policy: PaidStartupPolicy<'_>,
    public_value: &BftHeaderValueV3,
    raw_actions: &oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    memory: &oasis7_proto::memory_budget::MemoryBudget,
    work: &mut usize,
    cancel: &mut dyn FnMut() -> bool,
) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, PaidStartupError> {
    if let Some(schedule) = policy.schedule {
        public_value.validate_for_schedule(schedule).map_err(|_| {
            PaidStartupError::Policy(error("wire-3 private candidate schedule rejected"))
        })?;
    }
    if !policy.membership_enabled
        && (public_value.execution_commitment.transition.is_some()
            || public_value.execution_commitment.transition_ref.is_some())
    {
        return Err(PaidStartupError::Policy(error(
            "wire-3 Node transitions are not enabled",
        )));
    }
    let bound = public_value
        .validate_binding()
        .map_err(|_| PaidStartupError::Policy(error("wire-3 candidate header binding rejected")))?;
    let paid = oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
        &bound,
        raw_actions,
        memory,
        work,
        cancel,
    )
    .map_err(PaidStartupError::Actions)?;
    if paid.actions().len() > policy.config.max_engine_pending_consensus_actions {
        return Err(PaidStartupError::Policy(error(
            "wire-3 candidate action count exceeded",
        )));
    }
    for action in paid.actions() {
        if action.payload_cbor.len() > policy.config.max_consensus_action_payload_bytes {
            return Err(PaidStartupError::Policy(error(
                "wire-3 action byte bound exceeded",
            )));
        }
        crate::node_runtime_core::validate_consensus_action_payload_auth_for_chain(
            policy.config,
            policy.expected_chain_id,
            &action.payload_cbor,
        )
        .map_err(PaidStartupError::Policy)?;
    }
    Ok(paid)
}

pub(super) fn validate_private_with_originals(
    config: &crate::NodeConfig,
    hook: &mut dyn NodeExecutionHook,
    schedule: &BftHeaderHeightScheduleV3,
    candidate: &NodeBftPrivateCandidateV3,
    selected: &SelectedNodeBftConfigV3,
    originals: Option<&[crate::NodeConsensusAction]>,
) -> Result<(), NodeError> {
    if let Some(originals) = originals {
        candidate
            .public_value
            .validate_for_schedule(schedule)
            .map_err(|_| error("wire-3 private candidate schedule rejected"))?;
        if !selected.membership_enabled
            && (candidate
                .public_value
                .execution_commitment
                .transition
                .is_some()
                || candidate
                    .public_value
                    .execution_commitment
                    .transition_ref
                    .is_some())
        {
            return Err(error("wire-3 Node transitions are not enabled"));
        }
        let bound = candidate
            .public_value
            .validate_binding()
            .map_err(|_| error("wire-3 candidate header binding rejected"))?;
        oasis7_consensus::formal_bft_payload_v3::ValidatedBftPrivatePayloadV3::verify_originals(
            bound,
            &candidate.actions_cbor,
            originals,
        )
        .map_err(|_| error("wire-3 private originals rejected"))?;
        if originals.len() > config.max_engine_pending_consensus_actions {
            return Err(error("wire-3 candidate action count exceeded"));
        }
        for action in originals {
            if action.payload_cbor.len() > config.max_consensus_action_payload_bytes {
                return Err(error("wire-3 action byte bound exceeded"));
            }
            crate::node_runtime_core::validate_consensus_action_payload_auth_for_chain(
                config,
                selected.binding.scope.chain_id.as_str(),
                &action.payload_cbor,
            )?;
        }
        hook.validate_bft_v3_bound_local_batch(schedule, originals, candidate)
            .map_err(|_| error("wire-3 parent-policy admission rejected"))?;
    } else {
        if candidate.actions_cbor.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
            return Err(error("wire-3 private payload rejected"));
        }
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
            .map_err(|_| error("wire-3 private payload rejected"))?;
        let raw_bytes = candidate.actions_cbor.clone();
        let raw = memory
            .reserve(
                raw_bytes.capacity(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .map_err(|_| error("wire-3 private payload rejected"))?
            .retain(raw_bytes);
        let mut work = raw.len().saturating_mul(4).saturating_add(4096);
        let paid = decode_paid_startup_actions(
            PaidStartupPolicy {
                config,
                expected_chain_id: selected.binding.scope.chain_id.as_str(),
                schedule: Some(schedule),
                membership_enabled: selected.membership_enabled,
            },
            &candidate.public_value,
            &raw,
            &memory,
            &mut work,
            &mut || false,
        )
        .map_err(|err| match err {
            PaidStartupError::Policy(err) => err,
            PaidStartupError::Actions(decode_err) => {
                let _ = decode_err;
                error("wire-3 private payload rejected")
            }
        })?;
        drop(raw);
        hook.validate_bft_v3_action_batch(schedule, paid.actions())
            .map_err(|_| error("wire-3 parent-policy admission rejected"))?;
    }
    let expected = NodeBftExecutionContextV3::from_schedule(schedule);
    if hook
        .current_bft_v3_execution_context(schedule)
        .map_err(|_| error("wire-3 current context unavailable"))?
        != expected
    {
        return Err(error("wire-3 driver current context differs from schedule"));
    }
    hook.preview_bft_v3_candidate(&expected, candidate)
        .map_err(|_| error("wire-3 actual execution rejected"))
}
pub(super) fn validate_result(
    token: &VerifiedBftHeaderCertificateV3,
    result: &NodeBftExecutionCommitResultV3,
) -> Result<(), NodeError> {
    let c = token.bound_header().commitment();
    if result.height != c.height
        || result.header_id != token.block_id()
        || result.execution_commitment_hash
            != token.certified_header().header.execution_commitment_hash
        || result.execution_state_root != c.execution_state_root
        || result.state_root != c.state_root
        || result.post_manifest_hash != c.post_manifest_hash
        || result.driver_install_digest.len() != 64
        || !result
            .driver_install_digest
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(error(
            "wire-3 driver install receipt differs from verified header",
        ));
    }
    Ok(())
}
pub(super) fn restore(
    selected: &SelectedNodeBftConfigV3,
    schedule: &BftHeaderHeightScheduleV3,
    checkpoint: &BftSignerCheckpointV3,
    hook: &Hook,
    config: &crate::NodeConfig,
) -> Result<(BftConsensusMachineV3, Vec<BftConsensusActionV3>), NodeError> {
    if super::membership::active_key(selected, schedule).is_none() {
        if checkpoint.state.journal.is_some() {
            return Err(error("wire-3 inactive follower has a signing journal"));
        }
        return Ok((
            BftConsensusMachineV3::new(
                schedule.clone(),
                selected.binding.local_validator_id.clone(),
                0,
                selected.binding.timeouts,
            )
            .map_err(error)?,
            Vec::new(),
        ));
    }
    let journal = checkpoint
        .state
        .journal
        .as_ref()
        .ok_or_else(|| error("wire-3 protected journal missing"))?;
    for event in &journal.events {
        if let BftSigningJournalEventV3::Proposal { proposal, .. } = event {
            candidate(config, hook, schedule, &proposal.block, selected)?;
        }
    }
    if let Some(intent) = &journal.pending_proposal_intent {
        candidate(config, hook, schedule, &intent.block, selected)?;
    }
    replay_bft_signing_journal_with_effects_v3(
        journal,
        schedule.active_set(),
        schedule,
        selected.binding.timeouts,
    )
    .map_err(error)
}
// Replay visits each verified history height exactly once. Keep the cache
// as the only retained batch owner and record only verified replay heights.
fn retain_replayed_completion(
    cache: &mut Vec<crate::NodeCommittedActionBatch>,
    reconstructed: &mut Vec<u64>,
    batch: crate::NodeCommittedActionBatch,
) -> Result<(), NodeError> {
    let height = batch.height;
    if reconstructed.contains(&height) {
        return Err(error("wire-3 repeated recovery completion height"));
    }
    if let Some(original) = cache.iter().find(|original| original.height == height) {
        if original != &batch {
            return Err(error(
                "wire-3 retained recovery completion differs from replay",
            ));
        }
    } else {
        // Keep the confirmed completion before any subsequent replay,
        // signer, journal or network failure can abort startup.
        cache.push(batch);
    }
    reconstructed.push(height);
    Ok(())
}

fn finish_replayed_completions(
    cache: &mut Vec<crate::NodeCommittedActionBatch>,
    reconstructed: Vec<u64>,
) -> Result<(), NodeError> {
    // The first batch at each recorded height was compared to actual replay.
    // Check every duplicate against that same original before mutating cache.
    if cache.iter().any(|cached| {
        !reconstructed.contains(&cached.height)
            || cache
                .iter()
                .find(|original| original.height == cached.height)
                .is_none_or(|original| original != cached)
    }) {
        return Err(error(
            "wire-3 retained recovery completion lost its original history",
        ));
    }
    cache.sort_unstable_by_key(|batch| reconstructed.iter().position(|h| *h == batch.height));
    cache.dedup_by_key(|batch| batch.height);
    Ok(())
}

pub(super) fn start(runtime: &mut NodeRuntime) -> Result<(), NodeError> {
    if runtime.running.load(Ordering::SeqCst) || runtime.worker.is_some() {
        return Err(NodeError::AlreadyRunning {
            node_id: runtime.config.node_id.clone(),
        });
    }
    let selected = runtime
        .bft_v3_config
        .clone()
        .ok_or_else(|| error("wire-3 mode missing"))?;
    if let Some(network) = &selected.network {
        network.execution.stop_serving();
    }
    validate_runtime(runtime, &selected)?;
    let hook = runtime
        .execution_hook
        .clone()
        .ok_or_else(|| error("wire-3 requires actual execution hook"))?;
    if selected.membership_enabled {
        lock_hook(&hook)?
            .enable_bft_v3_membership_execution()
            .map_err(|_| error("wire-3 driver membership opt-in rejected"))?;
    }
    lock_hook(&hook)?
        .configure_bft_v3_execution(&selected.binding)
        .map_err(|_| error("wire-3 durable configuration rejected"))?;
    let mut driver_history = Vec::new();
    loop {
        let after = driver_history.last().map_or(
            selected.binding.handoff_position,
            |c: &FormalBftCertifiedHeaderV3| c.execution_commitment.height,
        );
        let page = lock_hook(&hook)?
            .load_bft_v3_commit_history_page(&selected.binding, after, 16)
            .map_err(|_| error("wire-3 driver history unavailable"))?;
        if page.is_empty() {
            break;
        }
        if page.len() > 16 || driver_history.len() + page.len() > 64 {
            return Err(error("wire-3 driver history capacity"));
        }
        for c in page {
            let expected = selected
                .binding
                .initial_schedule()
                .height()
                .checked_add(driver_history.len() as u64)
                .ok_or_else(|| error("wire-3 height overflow"))?;
            if c.execution_commitment.height != expected {
                return Err(error("wire-3 driver history gap"));
            }
            driver_history.push(c);
        }
    }
    // Existing queued input must pass the actual H parent policy before a
    // remote acquisition can fence another owner or any signing is possible.
    {
        let pending = runtime
            .pending_consensus_actions
            .lock()
            .map_err(|_| error("wire-3 pending queue poisoned"))?;
        let mut execution = lock_hook(&hook)?;
        for action in pending.iter() {
            super::validate_single_action(action)?;
            action
                .validate()
                .map_err(|_| error("wire-3 queued action rejected"))?;
            crate::node_runtime_core::validate_consensus_action_payload_auth_for_chain(
                &runtime.config,
                selected.binding.scope.chain_id.as_str(),
                &action.payload_cbor,
            )?;
            execution
                .validate_bft_v3_action_payload(&action.payload_cbor)
                .map_err(|_| error("wire-3 queued payload is unsupported"))?;
        }
    }
    // Startup owns &mut NodeRuntime and rejects any existing worker above.
    // These private queues have no concurrent writer before spawn. Preserve
    // lock-health checks before provider acquisition, but borrow originals
    // only during replay comparisons; never hold their locks across a hook.
    drop(
        runtime
            .pending_consensus_actions
            .lock()
            .map_err(|_| error("wire-3 pending queue poisoned"))?,
    );
    drop(
        runtime
            .bft_v3_recovery_batches
            .lock()
            .map_err(|_| error("wire-3 recovery completion cache poisoned"))?,
    );
    let mut lease = selected
        .provider
        .acquire(&selected.binding)
        .map_err(|_| error("wire-3 protected provider acquire rejected"))?;
    let mut checkpoint = lease
        .checkpoint()
        .map_err(|_| error("wire-3 checkpoint unavailable"))?;
    if selected.membership_enabled
        && checkpoint.state.membership_install.is_none()
        && checkpoint.state.pending_driver_apply.is_none()
    {
        checkpoint = lease
            .enable_membership(checkpoint.state.revision, &checkpoint.state.state_digest)
            .map_err(|_| error("wire-3 protected membership enable rejected"))?;
    }
    let history = checkpoint.state.history.clone();
    let initial_pending_apply = checkpoint.state.pending_driver_apply.clone();
    if history.len() > 64 {
        return Err(error("wire-3 H prefix capacity exceeded"));
    }
    selected
        .capacity_exhausted
        .store(history.len() == 64, Ordering::Release);
    if driver_history.len() > history.len()
        || driver_history.iter().zip(&history).any(|(a, b)| a != b)
    {
        return Err(error(
            "wire-3 driver is ahead of or conflicts with protected history",
        ));
    }
    let mut schedule = selected.binding.initial_schedule().clone();
    let mut recovery_batches = Vec::new();
    let mut actual_tip = None;
    for certificate in &history {
        let token = verify_bft_v3_authority_commit(&schedule, certificate)?;
        let value = BftHeaderValueV3 {
            header: certificate.header.clone(),
            execution_commitment: certificate.execution_commitment.clone(),
        };
        let private = candidate(&runtime.config, &hook, &schedule, &value, &selected)?;
        if private.actions_cbor.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
            return Err(error("wire-3 recovered actions rejected"));
        }
        let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
            .map_err(|_| error("wire-3 recovered actions rejected"))?;
        let raw_bytes = private.actions_cbor.clone();
        let raw = memory
            .reserve(
                raw_bytes.capacity(),
                oasis7_proto::memory_budget::MemoryClass::Ordinary,
            )
            .map_err(|_| error("wire-3 recovered actions rejected"))?
            .retain(raw_bytes);
        let mut work = raw.len().saturating_mul(4).saturating_add(4096);
        let paid = super::worker::decode_paid_committed_actions(
            &value,
            &private,
            raw,
            &memory,
            &mut work,
            &mut || false,
        )
        .map_err(|err| {
            let _ = err;
            error("wire-3 recovered actions rejected")
        })?;
        let result = lock_hook(&hook)?
            .commit_bft_v3_certificate(token.clone())
            .map_err(|_| error("wire-3 actual history install rejected"))?;
        validate_result(&token, &result)?;
        if let Some(membership) = &checkpoint.state.membership_install {
            for receipt in membership
                .receipts
                .iter()
                .filter(|r| r.body.installed_head_height == result.height)
            {
                let b = &receipt.body;
                if b.installed_head_commit_ref != result.header_id
                    || b.installed_state_root != result.state_root
                    || b.installed_manifest_hash != result.post_manifest_hash
                    || b.driver_install_digest != result.driver_install_digest
                {
                    return Err(error(
                        "wire-3 membership receipt differs from actual replay",
                    ));
                }
            }
        }
        let pending_match = {
            let pending = runtime
                .pending_consensus_actions
                .lock()
                .map_err(|_| error("wire-3 pending queue poisoned"))?;
            paid.actions().iter().any(|action| pending.contains(action))
        };
        let mut cache = runtime
            .bft_v3_recovery_batches
            .lock()
            .map_err(|_| error("wire-3 recovery completion cache poisoned"))?;
        let cached = cache.iter().find(|batch| batch.height == result.height);
        if initial_pending_apply.as_ref().is_some_and(|pending| {
            pending.height == result.height && pending.header_id == result.header_id
        }) || pending_match
            || cached.is_some()
        {
            let commitment = token.bound_header().commitment();
            let actions = paid.actions().to_vec();
            drop(paid);
            let batch = crate::NodeCommittedActionBatch {
                height: result.height,
                slot: certificate.certificate.proposal.round,
                epoch: commitment.authority_epoch,
                block_hash: result.header_id.clone(),
                action_root: commitment.action_root.clone(),
                committed_at_unix_ms: cached
                    .map_or_else(crate::runtime_util::now_unix_ms, |batch| {
                        batch.committed_at_unix_ms
                    }),
                actions,
            };
            retain_replayed_completion(&mut cache, &mut recovery_batches, batch)?;
        } else {
            drop(paid);
        }
        drop(cache);
        if let Some(receipt) = checkpoint
            .state
            .applied_installs
            .iter()
            .find(|r| r.height == result.height)
        {
            if receipt.header_id != result.header_id
                || receipt.driver_install_digest != result.driver_install_digest
            {
                return Err(error("wire-3 applied receipt differs from replay"));
            }
        } else {
            checkpoint = lease
                .confirm_applied(
                    checkpoint.state.revision,
                    &checkpoint.state.state_digest,
                    result.height,
                    &result.header_id,
                    &result.driver_install_digest,
                )
                .map_err(|_| error("wire-3 pending install confirmation rejected"))?;
        }
        actual_tip = Some(result);
        schedule = token.next_height_schedule().clone();
        validate_schedule(&schedule, &selected)?;
    }
    if checkpoint.state.pending_driver_apply.is_some() {
        return Err(error("wire-3 pending driver apply was not reconciled"));
    }
    if selected.membership_enabled && checkpoint.state.membership_install.is_none() {
        checkpoint = lease
            .enable_membership(checkpoint.state.revision, &checkpoint.state.state_digest)
            .map_err(|_| error("wire-3 protected membership enable rejected"))?;
    }
    // Preserve confirmed notification eligibility even if later current-journal
    // validation fails. A subsequent start replays and compares this cache again.
    {
        let mut cache = runtime
            .bft_v3_recovery_batches
            .lock()
            .map_err(|_| error("wire-3 recovery completion cache poisoned"))?;
        finish_replayed_completions(&mut cache, recovery_batches)?;
    }
    if lock_hook(&hook)?
        .current_bft_v3_execution_context(&schedule)
        .map_err(|_| error("wire-3 context unavailable"))?
        != NodeBftExecutionContextV3::from_schedule(&schedule)
    {
        return Err(error("wire-3 replay tip context mismatch"));
    }
    restore(&selected, &schedule, &checkpoint, &hook, &runtime.config)?;
    if let Some(result) = &actual_tip {
        super::membership::install(&selected, &schedule, result, &mut *lease, &mut checkpoint)?;
    }

    if let Some(network) = &selected.network
        && super::membership::active_key(&selected, &schedule).is_some()
    {
        network
            .exchange
            .ensure_local_ready(&schedule)
            .map_err(error)?;
    }
    if super::membership::active_key(&selected, &schedule).is_some()
        && history.len() < 64
        && checkpoint
            .state
            .journal
            .as_ref()
            .is_some_and(|j| j.height_started_at_ms.is_none())
    {
        checkpoint = lease
            .start_height_timer(checkpoint.state.revision)
            .map_err(|_| error("wire-3 protected timer rejected"))?;
    }
    let (machine, effects) = restore(&selected, &schedule, &checkpoint, &hook, &runtime.config)?;
    let worker = worker::Worker {
        config: runtime.config.clone(),
        selected,
        hook,
        lease: Arc::new(Mutex::new(lease)),
        peers: worker::peer::PeerRuntime::default(),
        checkpoint,
        schedule,
        machine,
        effects: effects.into(),
        recovery_batches: runtime.bft_v3_recovery_batches.clone(),
        pending: runtime.pending_consensus_actions.clone(),
        pending_bytes: runtime.pending_consensus_action_queue_bytes.clone(),
        memory_budget: runtime.memory_budget.clone(),
        state: runtime.state.clone(),
        last_commit: std::time::Instant::now(),
        batches: runtime.committed_action_batches.clone(),
    };
    let (stop_tx, stop_rx) = mpsc::channel();
    let running = runtime.running.clone();
    let state = runtime.state.clone();
    let peer_state = worker
        .selected
        .network
        .as_ref()
        .map(|n| n.execution.clone());
    worker.selected.rotation_requests.open()?;
    crate::runtime_util::lock_state(&runtime.state).last_error = None;
    runtime.running.store(true, Ordering::SeqCst);
    let spawn = runtime
        .runtime_worker_spawner(std::thread::Builder::new().name("oasis7-wire3-node".into()))
        .spawn(move || {
            if let Err(e) = worker.run(stop_rx) {
                crate::runtime_util::lock_state(&state).last_error = Some(e.to_string());
            }
            if let Some(peer_state) = peer_state {
                peer_state.stop_serving();
            }
            running.store(false, Ordering::SeqCst);
        });
    match spawn {
        Ok(worker) => {
            runtime.worker = Some(worker);
            runtime.stop_tx = Some(stop_tx);
            Ok(())
        }
        Err(e) => {
            runtime.running.store(false, Ordering::SeqCst);
            Err(NodeError::ThreadSpawnFailed {
                reason: e.to_string(),
            })
        }
    }
}

#[cfg(test)]
mod recovery_original_tests {
    use super::*;

    fn batch(height: u64, marker: u8) -> crate::NodeCommittedActionBatch {
        crate::NodeCommittedActionBatch {
            height,
            slot: 0,
            epoch: 1,
            block_hash: "a".repeat(64),
            action_root: "b".repeat(64),
            committed_at_unix_ms: 10,
            actions: vec![
                crate::NodeConsensusAction::from_payload(height, "reader", vec![marker]).unwrap(),
            ],
        }
    }

    #[test]
    fn replay_borrows_cached_original_and_preserves_new_eligibility() {
        let prior = batch(2, 2);
        let earlier = batch(1, 1);
        let mut cache = vec![prior.clone()];
        let pointer = cache[0].actions[0].payload_cbor.as_ptr();
        let mut replayed = Vec::new();
        let new_original = earlier.clone();
        let new_pointer = new_original.actions[0].payload_cbor.as_ptr();
        retain_replayed_completion(&mut cache, &mut replayed, new_original).unwrap();
        retain_replayed_completion(&mut cache, &mut replayed, prior.clone()).unwrap();
        assert_eq!(cache[0].actions[0].payload_cbor.as_ptr(), pointer);
        assert_eq!(cache, vec![prior.clone(), earlier.clone()]);
        finish_replayed_completions(&mut cache, replayed).unwrap();
        assert_eq!(cache, vec![earlier, prior]);
        assert_eq!(cache[0].actions[0].payload_cbor.as_ptr(), new_pointer);
        assert_eq!(cache[1].actions[0].payload_cbor.as_ptr(), pointer);
    }

    #[test]
    fn replay_checks_all_duplicate_cached_originals_before_reordering() {
        let prior = batch(2, 2);
        let mut cache = vec![prior.clone(), batch(2, 9)];
        let mut replayed = Vec::new();
        retain_replayed_completion(&mut cache, &mut replayed, prior.clone()).unwrap();
        let before = cache.clone();
        assert!(finish_replayed_completions(&mut cache, replayed).is_err());
        assert_eq!(cache, before);

        let mut cache = vec![prior.clone(), prior.clone()];
        let mut replayed = Vec::new();
        retain_replayed_completion(&mut cache, &mut replayed, prior.clone()).unwrap();
        finish_replayed_completions(&mut cache, replayed).unwrap();
        assert_eq!(cache, vec![prior]);
    }

    #[test]
    fn replay_conflict_or_missing_history_does_not_destroy_retained_cache() {
        let prior = batch(2, 2);
        let mut cache = vec![prior.clone()];
        let mut replayed = Vec::new();
        assert!(retain_replayed_completion(&mut cache, &mut replayed, batch(2, 9)).is_err());
        assert!(replayed.is_empty());
        assert_eq!(cache, vec![prior.clone()]);
        assert!(finish_replayed_completions(&mut cache, Vec::new()).is_err());
        assert_eq!(cache, vec![prior]);
    }

    #[test]
    fn paid_startup_actions_enforce_policy_and_keep_budget_after_raw_wire_drop() {
        use oasis7_bft_protocol::{
            v2::BftScopeV2,
            v3::{BftBlockHeaderV3, actions_cbor_digest_v3},
        };
        use oasis7_consensus::private_actions_budget_v3::DecodeError;
        use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};

        let h = |n: u8| format!("{n:02x}").repeat(32);
        let payload = serde_cbor::to_vec(&serde_json::json!({ "kind": "ping" })).unwrap();
        let action = crate::NodeConsensusAction::from_payload(1, "alice", payload).unwrap();
        let actions_cbor = serde_cbor::to_vec(&[&action]).unwrap();
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: h(1),
            scope: BftScopeV2 {
                world_id: "startup-paid".into(),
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
            action_root: crate::compute_consensus_action_root(std::slice::from_ref(&action))
                .unwrap(),
            event_root: h(8),
            execution_state_root: h(9),
            state_root: h(10),
            projection_root: h(11),
            result_root: h(12),
            transition: None,
            transition_ref: None,
        };
        let public_value = BftHeaderValueV3 {
            header: BftBlockHeaderV3 {
                protocol_version: 3,
                execution_commitment_hash: commitment.digest().unwrap(),
                actions_cbor_digest: actions_cbor_digest_v3(&actions_cbor).unwrap(),
            },
            execution_commitment: commitment,
        };
        let config =
            crate::NodeConfig::new("node-a", "startup-paid", crate::NodeRole::Sequencer).unwrap();
        let action_fee = std::mem::size_of::<crate::NodeConsensusAction>()
            + action.submitter_player_id.len()
            + action.payload_cbor.len()
            + action.payload_hash.len();
        let pool = MemoryBudget::new(actions_cbor.capacity() + action_fee, 0).unwrap();
        let work_limit = 4 * actions_cbor.len();

        let raw = pool
            .reserve(actions_cbor.capacity(), MemoryClass::Ordinary)
            .unwrap()
            .retain(actions_cbor.clone());

        fn policy(cfg: &crate::NodeConfig) -> PaidStartupPolicy<'_> {
            PaidStartupPolicy {
                config: cfg,
                expected_chain_id: cfg.world_id.as_str(),
                schedule: None,
                membership_enabled: false,
            }
        }

        // Action count bound failure after decode must drop PaidPrivateActions and refund budget.
        let mut tight_count = config.clone();
        tight_count.max_engine_pending_consensus_actions = 0;
        assert!(matches!(
            decode_paid_startup_actions(
                policy(&tight_count),
                &public_value,
                &raw,
                &pool,
                &mut { work_limit },
                &mut || false,
            ),
            Err(PaidStartupError::Policy(_))
        ));
        assert_eq!(pool.used(), raw.reserved_bytes());

        // Payload byte bound failure after decode must also refund decoded actions.
        let mut tight_bytes = config.clone();
        tight_bytes.max_consensus_action_payload_bytes = 2;
        assert!(matches!(
            decode_paid_startup_actions(
                policy(&tight_bytes),
                &public_value,
                &raw,
                &pool,
                &mut { work_limit },
                &mut || false,
            ),
            Err(PaidStartupError::Policy(_))
        ));
        assert_eq!(pool.used(), raw.reserved_bytes());

        // Cancellation refunds cleanly back to raw wire reservation.
        assert!(matches!(
            decode_paid_startup_actions(
                policy(&config),
                &public_value,
                &raw,
                &pool,
                &mut { work_limit },
                &mut || true,
            ),
            Err(PaidStartupError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(pool.used(), raw.reserved_bytes());

        // Success: dropping raw wire bytes keeps decoded actions covered under MemoryBudget.
        let paid = decode_paid_startup_actions(
            policy(&config),
            &public_value,
            &raw,
            &pool,
            &mut { work_limit },
            &mut || false,
        )
        .unwrap();
        assert!(paid.uses_budget(&pool));
        assert_eq!(pool.used(), raw.reserved_bytes() + action_fee);
        drop(raw);
        assert_eq!(pool.used(), action_fee);
        assert_eq!(paid.actions(), std::slice::from_ref(&action));
        drop(paid);
        assert_eq!(pool.used(), 0);
    }
}
