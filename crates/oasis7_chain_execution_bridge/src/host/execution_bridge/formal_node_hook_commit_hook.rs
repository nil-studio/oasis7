//! Bootstrap boundary validation and [`NodeExecutionHook`] lifecycle implementation
//! for [`FormalNodeHook`].

use super::{
    CommittedExecutionEvidence, ConsumedTerminal, CurrentHeadEvidence,
    EXECUTION_BRIDGE_RECORD_SCHEMA_V3, FormalNodeHook, FormalNodeWriter, NodeExecutionBootstrap,
    NodeExecutionCommitContext, NodeExecutionCommitOutcome, NodeExecutionCommitResult,
    NodeExecutionGenesisBootstrap, NodeExecutionHook, NodeLocalExecutionContinuation, World,
    blake3_hex,
};

pub(super) fn nonempty(label: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(format!("formal Node {label} is empty"))
    } else {
        Ok(())
    }
}

pub(super) fn bootstrap_from_initial(
    world: &World,
    bootstrap: &NodeExecutionBootstrap,
) -> Result<NodeExecutionBootstrap, String> {
    if bootstrap.height == 0 || bootstrap.height != world.state().time {
        return Err(
            "formal InitialActivation bootstrap height differs from positive World time".into(),
        );
    }
    let world_root = blake3_hex(&super::super::snapshot_to_cbor(&world.snapshot())?);
    if bootstrap.execution_state_root != world_root {
        return Err("formal InitialActivation bootstrap root differs from verified World".into());
    }
    nonempty(
        "initial consensus block hash",
        &bootstrap.consensus_block_hash,
    )?;
    nonempty(
        "initial execution block hash",
        &bootstrap.execution_block_hash,
    )?;
    Ok(bootstrap.clone())
}

pub(super) fn bootstrap_from_pending(
    continuation: &NodeLocalExecutionContinuation,
) -> Result<NodeExecutionBootstrap, String> {
    let height = continuation.predecessor_committed_height;
    if height == 0 {
        return Err(
            "formal pending continuation has predecessor height zero, unsupported by NodeExecutionBootstrap".into(),
        );
    }
    if continuation.schema_version != 1
        || continuation.predecessor_execution_height != height
        || continuation.next_height != continuation.context.height
        || height.checked_add(1) != Some(continuation.context.height)
    {
        return Err("formal pending continuation counter boundary is inconsistent".into());
    }
    let consensus_block_hash = continuation
        .predecessor_node_block_hash
        .as_deref()
        .ok_or("formal pending continuation predecessor Node hash missing")?;
    let execution_block_hash = continuation
        .predecessor_execution_block_hash
        .as_deref()
        .ok_or("formal pending continuation predecessor execution hash missing")?;
    let execution_state_root = continuation
        .predecessor_execution_state_root
        .as_deref()
        .ok_or("formal pending continuation predecessor state root missing")?;
    for (label, value) in [
        ("predecessor Node hash", consensus_block_hash),
        ("predecessor execution hash", execution_block_hash),
        ("predecessor state root", execution_state_root),
    ] {
        nonempty(label, value)?;
    }
    Ok(NodeExecutionBootstrap {
        height,
        consensus_block_hash: consensus_block_hash.into(),
        execution_block_hash: execution_block_hash.into(),
        execution_state_root: execution_state_root.into(),
    })
}

pub(super) fn bootstrap_from_execution(
    evidence: &CommittedExecutionEvidence,
) -> Result<NodeExecutionBootstrap, String> {
    let record = &evidence.result;
    let node_hash = record
        .node_block_hash
        .as_deref()
        .ok_or("formal execution result Node block hash missing")?;
    if record.schema_version != EXECUTION_BRIDGE_RECORD_SCHEMA_V3
        || record.world_id != evidence.world_id
        || record.world_id.trim().is_empty()
        || record.height == 0
        || record.execution_state_root != evidence.canonical_after_state_root
        || record.execution_state_root != evidence.world_snapshot_root
    {
        return Err("formal ExecutionBridgeRecord does not match its qualified World head".into());
    }
    nonempty("Node block hash", node_hash)?;
    nonempty("execution block hash", &record.execution_block_hash)?;
    nonempty("execution state root", &record.execution_state_root)?;
    Ok(NodeExecutionBootstrap {
        height: record.height,
        consensus_block_hash: node_hash.into(),
        execution_block_hash: record.execution_block_hash.clone(),
        execution_state_root: record.execution_state_root.clone(),
    })
}

pub(super) fn result_for_continuation(
    continuation: &NodeLocalExecutionContinuation,
    evidence: &CommittedExecutionEvidence,
) -> Result<NodeExecutionCommitResult, String> {
    let record = &evidence.result;
    let context = &continuation.context;
    if record.schema_version != EXECUTION_BRIDGE_RECORD_SCHEMA_V3
        || evidence.world_id != context.world_id
        || record.world_id != context.world_id
        || record.height != context.height
        || record.node_block_hash.as_deref() != Some(context.node_block_hash.as_str())
        || record.prev_node_block_hash != continuation.predecessor_node_block_hash
        || record.proposer_id.as_deref() != Some(context.proposer_id.as_str())
        || record.action_root.as_deref() != Some(context.action_root.as_str())
        || record.execution_state_root != evidence.canonical_after_state_root
        || record.execution_state_root != evidence.world_snapshot_root
    {
        return Err(
            "formal committed ExecutionBridgeRecord differs from the exact Node continuation"
                .into(),
        );
    }
    nonempty("execution block hash", &record.execution_block_hash)?;
    nonempty("execution state root", &record.execution_state_root)?;
    Ok(NodeExecutionCommitResult {
        execution_height: record.height,
        execution_block_hash: record.execution_block_hash.clone(),
        execution_state_root: record.execution_state_root.clone(),
    })
}

impl<W: FormalNodeWriter> NodeExecutionHook for FormalNodeHook<W> {
    fn validate_governance_action_payload(&self, payload_cbor: &[u8]) -> Result<(), String> {
        let (world, _) = self.writer.committed_read_cut()?;
        super::super::governance_authorization::validate_payload(&world, payload_cbor)
    }

    fn advance_stopped_storage_maintenance(&mut self) -> Result<bool, String> {
        self.writer.advance_storage_maintenance_result()
    }

    fn guarded_local_execution(&self) -> bool {
        true
    }

    fn qualified_local_execution_genesis_bootstrap(
        &mut self,
    ) -> Result<Option<NodeExecutionGenesisBootstrap>, String> {
        self.genesis_bootstrap()
    }

    fn on_commit(
        &mut self,
        _: NodeExecutionCommitContext,
    ) -> Result<NodeExecutionCommitResult, String> {
        Err("formal Node execution requires the exact prepared local continuation".into())
    }

    fn on_commit_with_expected(
        &mut self,
        context: NodeExecutionCommitContext,
        expected_execution_block_hash: Option<&str>,
        expected_execution_state_root: Option<&str>,
    ) -> Result<NodeExecutionCommitResult, String> {
        if expected_execution_block_hash.is_some() || expected_execution_state_root.is_some() {
            return Err(
                "formal Node execution rejects network-supplied expected continuation".into(),
            );
        }
        self.on_commit(context)
    }

    fn prepare_local_continuation(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
    ) -> Result<(), String> {
        let mut timing = super::super::formal_execution_timing::FormalExecutionTiming::begin(
            "node_prepare_continuation",
            continuation.context.height,
        );
        let admission_gate = self.admission_gate.clone();
        let _admission = admission_gate
            .as_ref()
            .map(|gate| {
                gate.lock()
                    .map_err(|_| "formal Node admission gate poisoned".to_string())
            })
            .transpose()?;
        timing.mark("admission_gate_acquired");
        let pending = self.writer.pending_continuation()?;
        timing.mark("pending_read");
        if let Some(consumed) = &self.consumed_terminal {
            let original = pending
                .as_ref()
                .ok_or("formal consumed terminal disappeared before successor preparation")?;
            if original != &consumed.receipt.continuation || original == continuation {
                return Err(
                    "formal successor cannot replace a different or already-consumed request"
                        .into(),
                );
            }
            let evidence = self.writer.committed_execution()?;
            if evidence.formal_record_id != consumed.formal_record_id {
                return Err("formal consumed terminal differs from current qualified head".into());
            }
            result_for_continuation(original, &evidence)?;
            let bootstrap = bootstrap_from_execution(&evidence)?;
            self.validate_continuation(continuation, &bootstrap)?;
            let transition = self.armed_transition_for_next_boundary()?;
            self.mark_pending_open(true)?;
            let prepared = self.writer.prepare_successor_with_durable_set_transition(
                continuation,
                &consumed.formal_record_id,
                transition.as_ref(),
            );
            if prepared.is_ok() {
                self.note_successful_frozen(continuation)?;
            }
            let pending_open = self.writer.pending_continuation()?.is_some();
            self.mark_pending_open(pending_open)?;
            prepared?;
            self.consumed_terminal = None;
            return Ok(());
        }
        if let Some(original) = pending.as_ref() {
            if original != continuation {
                return Err("formal original continuation has priority over a successor".into());
            }
            let bootstrap = self.pending_predecessor_bootstrap(original)?;
            self.validate_continuation(continuation, &bootstrap)?;
            // Reasserting the original Frozen request is idempotent and does not
            // execute it. Node will resume it through on_commit_outcome below.
            self.mark_pending_open(true)?;
            let prepared = self
                .writer
                .prepare_with_durable_set_transition(continuation, None);
            if prepared.is_ok() {
                self.note_successful_frozen(continuation)?;
            }
            let pending_open = self.writer.pending_continuation()?.is_some();
            self.mark_pending_open(pending_open)?;
            return prepared;
        }
        self.require_original_pending_open()?;
        let bootstrap = if continuation.predecessor_committed_height == 0 {
            self.genesis_bootstrap()?
                .ok_or("formal zero-height continuation lacks qualified genesis")?
                .boundary()
                .clone()
        } else {
            self.bootstrap()?
        };
        self.validate_continuation(continuation, &bootstrap)?;
        // The writer persists the exact Frozen material and dual acknowledgements
        // here. It does not execute World until resume_original is called.
        let transition = self.armed_transition_for_next_boundary()?;
        self.mark_pending_open(true)?;
        let prepared = self
            .writer
            .prepare_with_durable_set_transition(continuation, transition.as_ref());
        if prepared.is_ok() {
            self.note_successful_frozen(continuation)?;
        }
        let pending_open = self.writer.pending_continuation()?.is_some();
        self.mark_pending_open(pending_open)?;
        prepared
    }

    fn pending_local_continuation(
        &mut self,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        // The Node calls this once per tick, including idle ticks. Reclamation
        // never changes a continuation or blocks it on closure completion.
        self.writer.advance_storage_maintenance();
        let pending = self.writer.pending_continuation()?;
        if let Some(consumed) = &self.consumed_terminal {
            return match pending {
                Some(pending) if pending == consumed.receipt.continuation => Ok(None),
                Some(_) => Err(
                    "formal pending changed before consumed terminal successor preparation".into(),
                ),
                None => {
                    Err("formal consumed terminal disappeared before successor preparation".into())
                }
            };
        }
        if let Some(original) = &pending {
            match self.writer.current_head_evidence()? {
                CurrentHeadEvidence::Execution(evidence)
                    if evidence.result.height == original.context.height =>
                {
                    result_for_continuation(original, &evidence)?;
                }
                CurrentHeadEvidence::Execution(evidence)
                    if evidence.result.height > original.context.height =>
                {
                    return Err(
                        "formal pending continuation is behind the qualified execution head".into(),
                    );
                }
                _ => {}
            }
        }
        Ok(pending)
    }

    fn on_commit_outcome_with_expected(
        &mut self,
        context: NodeExecutionCommitContext,
        expected_execution_block_hash: Option<&str>,
        expected_execution_state_root: Option<&str>,
    ) -> Result<NodeExecutionCommitOutcome, String> {
        let mut timing = super::super::formal_execution_timing::FormalExecutionTiming::begin(
            "node_commit_outcome",
            context.height,
        );
        if expected_execution_block_hash.is_some() || expected_execution_state_root.is_some() {
            return Err(
                "formal Node execution rejects network-supplied expected continuation".into(),
            );
        }
        if self.consumed_terminal.is_some() {
            return Err(
                "formal terminal continuation was already consumed by this Node runtime".into(),
            );
        }
        let receipt = self.read_original_receipt(
            &context,
            "formal Node execution has no durably prepared original continuation",
            "formal pending Node continuation differs from requested commit",
        )?;
        drop(context);
        #[cfg(any(test, feature = "test_tier_required"))]
        let _test_resume = self
            .publication_sink
            .as_ref()
            .map(|sink| sink.test_boundary_control())
            .transpose()?
            .flatten()
            .map(|control| control.resume_scope(&receipt.continuation.context))
            .transpose()?;
        let proof_record_id = self.writer.resume_original()?;
        timing.mark("original_resumed");
        let evidence = self.writer.committed_execution()?;
        timing.mark("committed_evidence_read");
        if evidence.formal_record_id != proof_record_id {
            return Err("formal writer proof and qualified publication head differ".into());
        }
        let result = result_for_continuation(&receipt.continuation, &evidence)?;
        drop(receipt);
        self.publish_committed_read_cut(&proof_record_id)?;
        timing.mark("read_cut_published");
        #[cfg(all(any(test, feature = "test_tier_required"), unix))]
        super::super::formal_crash_test_boundary::stop_after("read_published")?;
        Ok(NodeExecutionCommitOutcome::Applied(result))
    }

    fn complete_local_continuation(
        &mut self,
        context: &NodeExecutionCommitContext,
    ) -> Result<(), String> {
        let mut timing = super::super::formal_execution_timing::FormalExecutionTiming::begin(
            "node_complete_continuation",
            context.height,
        );
        let admission_gate = self.admission_gate.clone();
        let _admission = admission_gate
            .as_ref()
            .map(|gate| {
                gate.lock()
                    .map_err(|_| "formal Node admission gate poisoned".to_string())
            })
            .transpose()?;
        timing.mark("admission_gate_acquired");
        if self
            .consumed_terminal
            .as_ref()
            .is_some_and(|consumed| consumed.receipt.continuation.context == *context)
        {
            return Ok(());
        }
        let receipt = self.read_original_receipt(
            context,
            "formal completed Node continuation missing",
            "formal completion context differs from original pending Node decision",
        )?;
        let evidence = self.writer.committed_execution()?;
        timing.mark("committed_evidence_read");
        result_for_continuation(&receipt.continuation, &evidence)?;
        // Node invokes completion before persisting its next-slot and action
        // reservation counters. Retain the durable terminal receipt; only the
        // in-memory runtime view marks it consumed. Restart replays the same
        // original until an atomic successor prepare replaces this receipt.
        self.mark_pending_open(false)?;
        self.consumed_terminal = Some(ConsumedTerminal {
            receipt,
            formal_record_id: evidence.formal_record_id,
        });
        Ok(())
    }

    fn restore_to_height(&mut self, _: &str, _: u64) -> Result<bool, String> {
        Err("formal qualified history cannot be rolled back through Node legacy restore".into())
    }
}
