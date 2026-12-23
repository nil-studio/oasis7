//! Node adapter for the formal writer's proof-bearing execution path.
//!
//! Raw Node commit callbacks and peer-supplied expected hashes cannot authorize
//! a formal execution. The adapter accepts only the exact durable local
//! continuation prepared by the Node and reports execution hashes from the
//! committed `ExecutionBridgeRecord` result artifact.
use super::{
    EXECUTION_BRIDGE_RECORD_SCHEMA_V3, ExecutionBridgeRecord, formal_writer::FormalWriter, to_cbor,
};
use oasis7_distfs::controlled_authority::formal::{
    FormalRecordKindV1, SignedNormalDurableSetTransitionV1, VerifiedFormalReadAnchorV1,
    coordinator::FormalDurabilityEndpoint,
};
use oasis7_node::{
    NodeExecutionBootstrap, NodeExecutionCommitContext, NodeExecutionCommitOutcome,
    NodeExecutionCommitResult, NodeExecutionGenesisBootstrap, NodeExecutionHook,
    NodeLocalExecutionContinuation,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_runtime::{World, blake3_hex};
use std::sync::{Arc, Mutex};

#[cfg(test)]
#[path = "formal_node_hook_tests.rs"]
mod tests;

#[derive(Clone)]
pub(crate) struct CommittedExecutionEvidence {
    world_id: String,
    canonical_after_state_root: String,
    world_snapshot_root: String,
    formal_record_id: String,
    result: ExecutionBridgeRecord,
}

#[derive(Clone)]
pub(crate) enum CurrentHeadEvidence {
    InitialActivation(NodeExecutionBootstrap),
    Execution(Box<CommittedExecutionEvidence>),
}

pub(crate) trait FormalNodeWriter: Send {
    fn world(&self) -> &World;
    fn world_id(&self) -> &str;
    /// Return the current immutable World cut and its opaque verified formal
    /// anchor. Implementations must not promote endpoint-supplied raw pins.
    fn committed_read_cut(&self) -> Result<(World, VerifiedFormalReadAnchorV1), String> {
        Err("formal writer does not expose a verified committed read cut".into())
    }
    fn retained_initial_read_cut(
        &self,
    ) -> Result<(World, VerifiedFormalReadAnchorV1, NodeExecutionBootstrap), String> {
        Err("formal writer does not expose qualified original genesis history".into())
    }
    /// One bounded storage maintenance page, independent of business commit.
    fn advance_storage_maintenance(&mut self) {}
    fn advance_storage_maintenance_result(&mut self) -> Result<bool, String> {
        Err("formal writer does not support observed storage maintenance".into())
    }
    fn current_head_evidence(&self) -> Result<CurrentHeadEvidence, String>;
    fn pending_continuation(&self) -> Result<Option<NodeLocalExecutionContinuation>, String>;
    fn read_receipt(
        &self,
        budget: Option<&MemoryBudget>,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String>;
    fn prepare(&mut self, continuation: &NodeLocalExecutionContinuation) -> Result<(), String>;
    fn prepare_successor(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        exact_terminal_record_id: &str,
    ) -> Result<(), String>;
    fn prepare_with_durable_set_transition(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        if transition.is_some() {
            return Err("formal writer does not support healthy durable-set transitions".into());
        }
        self.prepare(continuation)
    }
    fn prepare_successor_with_durable_set_transition(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        exact_terminal_record_id: &str,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        if transition.is_some() {
            return Err("formal writer does not support healthy durable-set transitions".into());
        }
        self.prepare_successor(continuation, exact_terminal_record_id)
    }
    fn resume_original(&mut self) -> Result<String, String>;
    fn committed_execution(&self) -> Result<CommittedExecutionEvidence, String>;
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalNodeWriter
    for FormalWriter<P, R>
{
    fn world(&self) -> &World {
        FormalWriter::world(self)
    }

    fn world_id(&self) -> &str {
        &self.anchor().head().record().world.world_id
    }

    fn advance_storage_maintenance(&mut self) {
        FormalWriter::advance_storage_maintenance(self)
    }

    fn advance_storage_maintenance_result(&mut self) -> Result<bool, String> {
        FormalWriter::advance_storage_maintenance_result(self)
    }

    fn committed_read_cut(&self) -> Result<(World, VerifiedFormalReadAnchorV1), String> {
        let anchor = self.anchor().clone();
        let world = self.world().clone();
        let snapshot_root = blake3_hex(&super::snapshot_to_cbor(&world.snapshot())?);
        if snapshot_root != anchor.head().record().after_state_root
            || anchor.head().record().world.world_id != self.world_id()
        {
            return Err("formal publication World differs from qualified writer anchor".into());
        }
        Ok((world, anchor))
    }

    fn current_head_evidence(&self) -> Result<CurrentHeadEvidence, String> {
        let anchor = self.anchor();
        let canonical = anchor.head().record();
        match &canonical.kind {
            FormalRecordKindV1::InitialActivation => Ok(CurrentHeadEvidence::InitialActivation(
                FormalWriter::committed_initial_bootstrap(self)?,
            )),
            FormalRecordKindV1::Execution => {
                let result = self.committed_execution_record()?;
                let snapshot_root = blake3_hex(&to_cbor(self.world().snapshot())?);
                Ok(CurrentHeadEvidence::Execution(Box::new(
                    CommittedExecutionEvidence {
                        world_id: canonical.world.world_id.clone(),
                        canonical_after_state_root: canonical.after_state_root.clone(),
                        world_snapshot_root: snapshot_root,
                        formal_record_id: anchor.head().head().record_id.clone(),
                        result,
                    },
                )))
            }
        }
    }

    fn retained_initial_read_cut(
        &self,
    ) -> Result<(World, VerifiedFormalReadAnchorV1, NodeExecutionBootstrap), String> {
        FormalWriter::retained_initial_read_cut(self)
    }

    fn pending_continuation(&self) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        FormalWriter::pending_continuation(self)
    }

    fn read_receipt(
        &self,
        budget: Option<&MemoryBudget>,
    ) -> Result<Option<NodeLocalExecutionContinuation>, String> {
        self.pending_continuation_with_scratch(budget)
    }

    fn prepare(&mut self, continuation: &NodeLocalExecutionContinuation) -> Result<(), String> {
        FormalWriter::prepare(self, continuation)
    }

    fn prepare_successor(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        exact_terminal_record_id: &str,
    ) -> Result<(), String> {
        FormalWriter::prepare_successor(self, continuation, exact_terminal_record_id)
    }

    fn prepare_with_durable_set_transition(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        FormalWriter::prepare_with_durable_set_transition(self, continuation, transition)
    }

    fn prepare_successor_with_durable_set_transition(
        &mut self,
        continuation: &NodeLocalExecutionContinuation,
        exact_terminal_record_id: &str,
        transition: Option<&SignedNormalDurableSetTransitionV1>,
    ) -> Result<(), String> {
        FormalWriter::prepare_successor_with_durable_set_transition(
            self,
            continuation,
            exact_terminal_record_id,
            transition,
        )
    }

    fn resume_original(&mut self) -> Result<String, String> {
        let proof = FormalWriter::resume_original(self)?;
        proof
            .decision
            .record
            .record_id()
            .map_err(|error| error.to_string())
    }

    fn committed_execution(&self) -> Result<CommittedExecutionEvidence, String> {
        match self.current_head_evidence()? {
            CurrentHeadEvidence::Execution(evidence) => Ok(*evidence),
            CurrentHeadEvidence::InitialActivation(_) => {
                Err("formal InitialActivation has no committed Node execution result".into())
            }
        }
    }
}

/// Publishes an immutable, already-qualified World cut to read-only services.
/// The implementation must swap the complete `(World, anchor)` pair atomically.
pub(crate) trait FormalPublicationSink: Send + Sync {
    fn publish(&self, world: World, anchor: VerifiedFormalReadAnchorV1) -> Result<(), String>;
    #[cfg(test)]
    fn test_boundary_control(
        &self,
    ) -> Result<Option<Arc<crate::formal_live_service::test_control::BoundaryState>>, String> {
        Ok(None)
    }
}

/// An actual `NodeExecutionHook` backed by dual-durable Frozen/qualified formal
/// commits. An initial-activation bootstrap is accepted only through the
/// writer's typed accessor for the signed InitialInput closure; this adapter
/// never accepts raw bootstrap values or invents Node counters and hashes.
pub(crate) struct FormalNodeHook<W: FormalNodeWriter> {
    _identity_lease: Option<Arc<crate::node_keypair_config::RuntimeIdentityLease>>,
    writer: W,
    consumed_terminal: Option<ConsumedTerminal>,
    terminal_action_budget: Option<MemoryBudget>,
    publication_sink: Option<Arc<dyn FormalPublicationSink>>,
    durable_set_arm: Option<Arc<super::formal_durable_set_arm::FormalDurableSetArmControlV1>>,
    admission_gate: Option<Arc<Mutex<()>>>,
    // Same opt-in original pending owner as FormalLiveService, never a second
    // queue or authority. Installed by the explicit Host adapter.
    original_pending:
        Option<Arc<Mutex<crate::formal_live_original_pending_producer::OriginalPendingProducerV1>>>,
}

struct ConsumedTerminal {
    receipt: AdmittedReceipt,
    formal_record_id: String,
}

struct AdmittedReceipt {
    continuation: NodeLocalExecutionContinuation,
    // Fields drop in declaration order. Refund only after the entire continuation drops.
    _receipt_fee: Option<MemoryReservation>,
}

// Admit the minimum owned copy before asking the writer for its receipt.
// The writer owns transient decoding. Before retaining the receipt, extend
// the charge to cover spare capacity in the returned original as well.
fn terminal_action_bytes(
    actions: &Vec<oasis7_node::NodeConsensusAction>,
    include_spare: bool,
) -> Option<usize> {
    let count = if include_spare {
        actions.capacity()
    } else {
        actions.len()
    };
    let backing = count.checked_mul(std::mem::size_of::<oasis7_node::NodeConsensusAction>())?;
    actions.iter().try_fold(backing, |sum, action| {
        if include_spare {
            sum.checked_add(action.submitter_player_id.capacity())?
                .checked_add(action.payload_hash.capacity())?
                .checked_add(action.payload_cbor.capacity())
        } else {
            sum.checked_add(action.submitter_player_id.len())?
                .checked_add(action.payload_hash.len())?
                .checked_add(action.payload_cbor.len())
        }
    })
}

// The caller supplies the expected context, but only the writer knows the
// predecessor strings. Reconcile those and all spare capacity before use.
fn receipt_context_bytes(context: &NodeExecutionCommitContext, spare: bool) -> Option<usize> {
    let actions = terminal_action_bytes(&context.committed_actions, spare)?;
    [
        &context.world_id,
        &context.node_id,
        &context.proposer_id,
        &context.node_block_hash,
        &context.action_root,
    ]
    .into_iter()
    .try_fold(actions, |total, field| {
        total.checked_add(if spare { field.capacity() } else { field.len() })
    })
}

fn receipt_owned_bytes(receipt: &NodeLocalExecutionContinuation) -> Option<usize> {
    let context = receipt_context_bytes(&receipt.context, true)?;
    [
        receipt.predecessor_node_block_hash.as_ref(),
        receipt.predecessor_execution_block_hash.as_ref(),
        receipt.predecessor_execution_state_root.as_ref(),
    ]
    .into_iter()
    .flatten()
    .try_fold(context, |total, field| total.checked_add(field.capacity()))
}

fn reserve_terminal_actions(
    budget: &MemoryBudget,
    bytes: usize,
) -> Result<MemoryReservation, String> {
    budget
        .reserve(bytes, MemoryClass::Ordinary)
        .map_err(|_| "formal terminal Action retention budget exhausted".into())
}

impl<W: FormalNodeWriter> FormalNodeHook<W> {
    // Both reads validate against the caller's exact original. The returned
    // owner either dies before publication or moves into the terminal slot.
    fn read_original_receipt(
        &self,
        context: &NodeExecutionCommitContext,
        missing: &'static str,
        mismatch: &'static str,
    ) -> Result<AdmittedReceipt, String> {
        let mut receipt_fee = self
            .terminal_action_budget
            .as_ref()
            .map(|budget| {
                let bytes = receipt_context_bytes(context, false)
                    .ok_or("formal terminal Action capacity overflow")?;
                reserve_terminal_actions(budget, bytes)
            })
            .transpose()?;
        let continuation = self
            .writer
            .read_receipt(self.terminal_action_budget.as_ref())?
            .ok_or(missing)?;
        if continuation.context != *context {
            return Err(mismatch.into());
        }
        if let (Some(budget), Some(fee)) = (&self.terminal_action_budget, &mut receipt_fee) {
            let actual = receipt_owned_bytes(&continuation)
                .ok_or("formal terminal Action capacity overflow")?;
            if actual > fee.bytes() {
                let mut extra = reserve_terminal_actions(budget, actual - fee.bytes())?;
                fee.merge(&mut extra)?;
            }
        }
        Ok(AdmittedReceipt {
            continuation,
            _receipt_fee: receipt_fee,
        })
    }

    pub(crate) fn with_identity_lease(
        mut self,
        lease: Arc<crate::node_keypair_config::RuntimeIdentityLease>,
    ) -> Self {
        self._identity_lease = Some(lease);
        self
    }

    pub(crate) fn new(writer: W) -> Result<Self, String> {
        Self::new_with_terminal_budget(writer, None)
    }

    pub(crate) fn new_with_terminal_budget(
        writer: W,
        terminal_action_budget: Option<MemoryBudget>,
    ) -> Result<Self, String> {
        let hook = Self {
            terminal_action_budget,
            _identity_lease: None,
            writer,
            consumed_terminal: None,
            publication_sink: None,
            durable_set_arm: None,
            admission_gate: None,
            original_pending: None,
        };
        // Refuse unsupported initial anchors and zero-height pending recovery at
        // construction. A zero-height InitialActivation must pass the distinct
        // qualified-genesis path before the caller can start a NodeRuntime.
        if hook.writer.pending_continuation()?.is_some() {
            hook.bootstrap()?;
        } else {
            match hook.writer.current_head_evidence()? {
                CurrentHeadEvidence::InitialActivation(bootstrap) if bootstrap.height == 0 => {
                    hook.genesis_bootstrap()?.ok_or(
                        "formal zero-height InitialActivation lacks qualified genesis evidence",
                    )?;
                }
                _ => {
                    hook.bootstrap()?;
                }
            }
        }
        Ok(hook)
    }

    /// Attach the public-read publisher before the Node starts. The initial
    /// immutable cut comes only from the writer's verified anchor.
    pub(crate) fn with_publication_sink(
        mut self,
        sink: Arc<dyn FormalPublicationSink>,
    ) -> Result<Self, String> {
        let (world, anchor) = self.writer.committed_read_cut()?;
        sink.publish(world, anchor)?;
        self.publication_sink = Some(sink);
        Ok(self)
    }

    /// Attach the private healthy-transition arm control before Node start.
    /// The hook and in-process operator owner share the same admission gate,
    /// so an arm cannot race an already admitted continuation.
    pub(crate) fn with_durable_set_arm(
        mut self,
        arm: Arc<super::formal_durable_set_arm::FormalDurableSetArmControlV1>,
        admission_gate: Arc<Mutex<()>>,
    ) -> Result<Self, String> {
        arm.set_pending_open(self.writer.pending_continuation()?.is_some())?;
        self.durable_set_arm = Some(arm);
        self.admission_gate = Some(admission_gate);
        Ok(self)
    }

    pub(crate) fn with_original_pending_producer(
        mut self,
        producer: Arc<
            Mutex<crate::formal_live_original_pending_producer::OriginalPendingProducerV1>,
        >,
    ) -> Self {
        self.original_pending = Some(producer);
        self
    }

    fn require_original_pending_open(&self) -> Result<(), String> {
        if let Some(producer) = &self.original_pending {
            producer
                .lock()
                .map_err(|_| "original pending owner lock poisoned".to_string())?
                .ensure_unfrozen_admission()?;
        }
        Ok(())
    }

    fn note_successful_frozen(
        &self,
        continuation: &NodeLocalExecutionContinuation,
    ) -> Result<(), String> {
        if let Some(producer) = &self.original_pending {
            let actual: Vec<&[u8]> = continuation
                .context
                .committed_actions
                .iter()
                .map(|action| action.payload_cbor.as_slice())
                .collect();
            producer
                .lock()
                .map_err(|_| "original pending owner lock poisoned".to_string())?
                .note_successful_frozen_actions(&actual)?;
        }
        Ok(())
    }

    fn mark_pending_open(&self, open: bool) -> Result<(), String> {
        if let Some(arm) = &self.durable_set_arm {
            arm.set_pending_open(open)?;
        }
        Ok(())
    }

    fn armed_transition_for_next_boundary(
        &self,
    ) -> Result<Option<SignedNormalDurableSetTransitionV1>, String> {
        let Some(arm) = &self.durable_set_arm else {
            return Ok(None);
        };
        let (_, anchor) = self.writer.committed_read_cut()?;
        Ok(arm
            .for_next_boundary(&anchor)?
            .map(|intent| intent.transition))
    }

    fn publish_committed_read_cut(&self, expected_record_id: &str) -> Result<(), String> {
        let Some(sink) = &self.publication_sink else {
            return Ok(());
        };
        let (world, anchor) = self.writer.committed_read_cut()?;
        let actual_head = anchor.head().head();
        let actual_record_id = actual_head.record_id.as_str();
        if actual_record_id != expected_record_id {
            return Err(
                "formal read publisher is not at the exact qualified execution head".into(),
            );
        }
        sink.publish(world, anchor)
    }

    pub(crate) fn bootstrap(&self) -> Result<NodeExecutionBootstrap, String> {
        if self.consumed_terminal.is_none()
            && let Some(continuation) = self.writer.pending_continuation()?
        {
            match self.writer.current_head_evidence()? {
                CurrentHeadEvidence::Execution(evidence)
                    if evidence.result.height == continuation.context.height =>
                {
                    result_for_continuation(&continuation, &evidence)?;
                    let bootstrap = self.pending_predecessor_bootstrap(&continuation)?;
                    self.validate_continuation(&continuation, &bootstrap)?;
                    return Ok(bootstrap);
                }
                CurrentHeadEvidence::Execution(evidence)
                    if evidence.result.height > continuation.context.height =>
                {
                    return Err(
                        "formal pending continuation is behind the qualified execution head".into(),
                    );
                }
                CurrentHeadEvidence::InitialActivation(bootstrap)
                    if continuation.predecessor_committed_height == 0 && bootstrap.height == 0 =>
                {
                    let genesis = self
                        .genesis_bootstrap()?
                        .ok_or("formal pending genesis continuation lacks its InitialActivation")?;
                    self.validate_continuation(&continuation, genesis.boundary())?;
                    return Ok(genesis.boundary().clone());
                }
                _ => {
                    if continuation.context.world_id != self.writer.world_id() {
                        return Err(
                            "formal pending continuation world differs from writer anchor".into(),
                        );
                    }
                    return bootstrap_from_pending(&continuation);
                }
            }
        }
        match self.writer.current_head_evidence()? {
            CurrentHeadEvidence::InitialActivation(bootstrap) => {
                bootstrap_from_initial(self.writer.world(), &bootstrap)
            }
            CurrentHeadEvidence::Execution(evidence) => bootstrap_from_execution(&evidence),
        }
    }

    /// Return the dedicated zero-height capability only for the exact
    /// qualified InitialActivation at native position one. The formal writer's
    /// typed initial-result accessor supplies the hashes; the Node adapter
    /// confirms that they bind this immutable World snapshot and record.
    pub(crate) fn genesis_bootstrap(
        &self,
    ) -> Result<Option<NodeExecutionGenesisBootstrap>, String> {
        if self.consumed_terminal.is_some() {
            return Ok(None);
        }
        let (world, anchor, bootstrap) = match self.writer.current_head_evidence()? {
            CurrentHeadEvidence::InitialActivation(bootstrap) => {
                let (world, anchor) = self.writer.committed_read_cut()?;
                (world, anchor, bootstrap)
            }
            CurrentHeadEvidence::Execution(_) => {
                let Some(original) = self.writer.pending_continuation()? else {
                    return Ok(None);
                };
                if original.predecessor_committed_height != 0 || original.context.height != 1 {
                    return Ok(None);
                }
                self.writer.retained_initial_read_cut()?
            }
        };
        if bootstrap.height != 0 {
            return Ok(None);
        }

        let record = anchor.head().record();
        let head = anchor.head().head();
        let world_root = blake3_hex(&super::snapshot_to_cbor(&world.snapshot())?);
        if !matches!(&record.kind, FormalRecordKindV1::InitialActivation)
            || record.position != 1
            || head.position != 1
            || head.record_id != record.record_id().map_err(|error| error.to_string())?
            || record.world.world_id != self.writer.world_id()
            || record.world != anchor.authority().definition().world
            || world.state().time != 0
            || record.after_state_root != world_root
            || bootstrap.execution_state_root != world_root
        {
            return Err(
                "formal genesis evidence differs from qualified InitialActivation World cut".into(),
            );
        }
        nonempty(
            "genesis consensus block hash",
            &bootstrap.consensus_block_hash,
        )?;
        nonempty(
            "genesis execution block hash",
            &bootstrap.execution_block_hash,
        )?;
        let capability = NodeExecutionGenesisBootstrap::from_qualified_initial_activation(
            record.world.world_id.clone(),
            head.record_id,
            bootstrap,
        )?;
        if let Some(continuation) = self.writer.pending_continuation()? {
            self.validate_continuation(&continuation, capability.boundary())?;
        }
        Ok(Some(capability))
    }

    fn pending_predecessor_bootstrap(
        &self,
        continuation: &NodeLocalExecutionContinuation,
    ) -> Result<NodeExecutionBootstrap, String> {
        if continuation.predecessor_committed_height == 0 {
            let genesis = self
                .genesis_bootstrap()?
                .ok_or("formal zero-height predecessor is not a qualified genesis")?;
            return Ok(genesis.boundary().clone());
        }
        bootstrap_from_pending(continuation)
    }

    fn validate_continuation(
        &self,
        continuation: &NodeLocalExecutionContinuation,
        bootstrap: &NodeExecutionBootstrap,
    ) -> Result<(), String> {
        validate_boundary(continuation, bootstrap, self.writer.world_id())
    }
}

fn validate_boundary(
    continuation: &NodeLocalExecutionContinuation,
    bootstrap: &NodeExecutionBootstrap,
    world_id: &str,
) -> Result<(), String> {
    if continuation.context.world_id != world_id
        || continuation.context.node_id.trim().is_empty()
        || continuation.context.proposer_id != continuation.context.node_id
        || continuation.context.node_block_hash.trim().is_empty()
        || continuation.schema_version != 1
        || continuation.next_height != continuation.context.height
        || continuation.context.height
            != continuation
                .predecessor_committed_height
                .checked_add(1)
                .ok_or("formal Node continuation height overflow")?
        || continuation.predecessor_committed_height != bootstrap.height
        || continuation.predecessor_execution_height != bootstrap.height
        || continuation.predecessor_node_block_hash.as_deref()
            != Some(bootstrap.consensus_block_hash.as_str())
        || continuation.predecessor_execution_block_hash.as_deref()
            != Some(bootstrap.execution_block_hash.as_str())
        || continuation.predecessor_execution_state_root.as_deref()
            != Some(bootstrap.execution_state_root.as_str())
    {
        return Err(
            "formal Node continuation differs from its verified predecessor boundary".into(),
        );
    }
    Ok(())
}

/// Only this hook can bind a proposed continuation to the writer's actual
/// Node predecessor. This is not a Node reservation or a consensus decision.
pub(super) struct ControlOriginal<'a>(&'a NodeLocalExecutionContinuation);

impl ControlOriginal<'_> {
    pub(super) fn continuation(&self) -> &NodeLocalExecutionContinuation {
        self.0
    }
}

impl<P: FormalDurabilityEndpoint, R: FormalDurabilityEndpoint> FormalNodeHook<FormalWriter<P, R>> {
    /// Inspect the exact material a future control-only proposal would need.
    /// Do not admit the proposal, arm a transition, reserve or notify Node.
    // dark: #10349. No public route before the control execution cutover.
    #[allow(dead_code)]
    pub(crate) fn inspect_control_original(
        &mut self,
        original: &NodeLocalExecutionContinuation,
    ) -> Result<super::formal_writer::control::ControlMaterialCheck, String> {
        if self.consumed_terminal.is_some()
            || self.admission_gate.is_some()
            || self.durable_set_arm.is_some()
            || self.original_pending.is_some()
            || self.publication_sink.is_some()
            || self.writer.pending_continuation()?.is_some()
        {
            return Err("control material requires an idle isolated Node writer".into());
        }
        let bootstrap = if original.predecessor_committed_height == 0 {
            let genesis = self
                .genesis_bootstrap()?
                .ok_or("control material requires qualified genesis")?;
            genesis.boundary().clone()
        } else {
            self.bootstrap()?
        };
        let checked = checked_control(original, &bootstrap, self.writer.world_id())?;
        self.writer.check_control_material(&checked)
    }
}

/// A historical lookup may reconstruct the expected commitment but cannot
/// obtain a ControlOriginal to submit to a running writer.
pub(super) fn restored_control_body(
    origin: &VerifiedFormalReadAnchorV1,
    bootstrap: &NodeExecutionBootstrap,
    original: &NodeLocalExecutionContinuation,
    before: &World,
    release: &oasis7_runtime::ReleaseSecurityPolicy,
    preview: &super::formal_writer::control::ControlPreview,
    prior: Option<&super::formal_package::DetachedControlJournal>,
) -> Result<oasis7_distfs::controlled_authority::formal::FormalFrozenBodyV1, String> {
    let checked = checked_control(original, bootstrap, &origin.head().record().world.world_id)?;
    super::formal_package::control_material::check_reopen(
        origin, &checked, before, release, preview, prior,
    )
}

#[cfg(test)]
pub(super) fn fixture_control<'a>(
    original: &'a NodeLocalExecutionContinuation,
    bootstrap: &NodeExecutionBootstrap,
    world_id: &str,
) -> Result<ControlOriginal<'a>, String> {
    checked_control(original, bootstrap, world_id)
}

/// Both a proposed original and a persisted one must match the independently
/// authenticated Node boundary, including hashes omitted from the proposal.
fn checked_control<'a>(
    original: &'a NodeLocalExecutionContinuation,
    bootstrap: &NodeExecutionBootstrap,
    world_id: &str,
) -> Result<ControlOriginal<'a>, String> {
    validate_boundary(original, bootstrap, world_id)?;
    // Match PosNodeEngine::compute_block_hash's ordered v1 fields.
    // Stake, epoch and proposal authority still belong to Node itself.
    let context = &original.context;
    if context.node_id.len() > 256
        || context.action_root.len() != 64
        || context.node_block_hash.len() != 64
    {
        return Err("control Node identity or commitment bounds".into());
    }
    let hash = blake3_hex(&to_cbor((
        1_u8,
        &context.world_id,
        context.height,
        context.slot,
        context.epoch,
        &context.proposer_id,
        original
            .predecessor_node_block_hash
            .as_deref()
            .ok_or("control Node predecessor missing")?,
        &context.action_root,
    ))?);
    if context.node_block_hash != hash || context.slot.checked_add(1) != Some(original.next_slot) {
        return Err("control Node proposal hash or slot mismatch".into());
    }
    if original.required_stake == 0
        || original.approved_stake < original.required_stake
        || original
            .approved_stake
            .checked_add(original.rejected_stake)
            .is_none_or(|votes| votes > original.total_stake)
    {
        return Err("invalid control continuation stake counters".into());
    }
    Ok(ControlOriginal(original))
}

fn nonempty(label: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        Err(format!("formal Node {label} is empty"))
    } else {
        Ok(())
    }
}

fn bootstrap_from_initial(
    world: &World,
    bootstrap: &NodeExecutionBootstrap,
) -> Result<NodeExecutionBootstrap, String> {
    if bootstrap.height == 0 || bootstrap.height != world.state().time {
        return Err(
            "formal InitialActivation bootstrap height differs from positive World time".into(),
        );
    }
    let world_root = blake3_hex(&super::snapshot_to_cbor(&world.snapshot())?);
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

fn bootstrap_from_pending(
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

fn bootstrap_from_execution(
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

fn result_for_continuation(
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
        super::governance_authorization::validate_payload(&world, payload_cbor)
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
        let mut timing = super::formal_execution_timing::FormalExecutionTiming::begin(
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
        let mut timing = super::formal_execution_timing::FormalExecutionTiming::begin(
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
        #[cfg(test)]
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
        #[cfg(all(test, unix))]
        super::formal_crash_test_boundary::stop_after("read_published")?;
        Ok(NodeExecutionCommitOutcome::Applied(result))
    }

    fn complete_local_continuation(
        &mut self,
        context: &NodeExecutionCommitContext,
    ) -> Result<(), String> {
        let mut timing = super::formal_execution_timing::FormalExecutionTiming::begin(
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
