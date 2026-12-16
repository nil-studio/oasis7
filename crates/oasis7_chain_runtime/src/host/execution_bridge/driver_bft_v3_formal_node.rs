//! Actual qualified-H Node driver. Legacy execution remains unavailable here.
use super::super::super::super::super::storage as common_storage;
use super::super::super::formal_dependencies;
use super::super::super::formal_prefix_files as files;
use super::*;
use oasis7_consensus::tendermint_v3::BftHeaderValueV3;
use oasis7_protected_bft::protected_bft_v3::BftSignerBindingV3;
use oasis7_node::{
    NodeBftBuildContextV3, NodeBftExecutionCommitResultV3, NodeBftExecutionContextV3,
    NodeBftExecutionHeadV3, NodeBftPrivateCandidatePackageV3, NodeBftPrivateCandidateV3,
    NodeExecutionHook,
};

fn encode_private_actions(
    actions: &[oasis7_node::NodeConsensusAction],
    rejected: &str,
) -> Result<Vec<u8>, String> {
    let size = private_action_size(actions, rejected)?;
    super::super::super::super::encode_measured_actions(actions, size)
}

fn private_action_size(
    actions: &[oasis7_node::NodeConsensusAction],
    rejected: &str,
) -> Result<usize, String> {
    if actions.len() > oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 {
        return Err(rejected.to_owned());
    }
    super::super::super::super::measure_action_batch(
        actions,
        oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1,
        rejected,
    )
}

// Keep the scratch fee outside the byte buffer so every return (including
// a rejected candidate) releases the allocation before returning its charge.
fn with_validation_bytes<T>(
    actions: &[oasis7_node::NodeConsensusAction],
    pool: Option<&oasis7_proto::memory_budget::MemoryBudget>,
    validate: impl FnOnce(&[u8]) -> Result<T, String>,
) -> Result<T, String> {
    use oasis7_proto::memory_budget::MemoryClass;
    let size = private_action_size(actions, "Node immutable parent-policy admission rejected")?;
    let _fee = pool
        .map(|memory| memory.reserve(size, MemoryClass::Ordinary))
        .transpose()
        .map_err(|_| "Node proposal validation scratch budget exhausted")?;
    let bytes = super::super::super::super::encode_measured_actions(actions, size)?;
    if pool.is_some() && bytes.capacity() != size {
        return Err("Node proposal validation scratch capacity mismatch".into());
    }
    validate(&bytes)
}

#[path = "driver_bft_v3_covered_source.rs"]
mod covered_source;
#[path = "driver_bft_v3_node_private_store.rs"]
mod private_store;
pub(super) use covered_source::{hold_completed_local_publication, verify_archived_original_source};
use private_store::NodePrivateStore;

#[cfg(test)]
#[path = "driver_bft_v3_actual_hook_trace.rs"]
pub(crate) mod hook_trace;

pub(crate) struct FormalBftHeaderNodeDriverV3 {
    execution: FormalBftHeaderLedgerExecutionV3,
    private: NodePrivateStore,
    initial_schedule: BftHeaderHeightScheduleV3,
    material_identity: String,
    configured_binding: Option<String>,
    cursor_height: u64,
    installed_world: RuntimeWorld,
    peer_network: bool,
    membership_enabled: bool,
}
impl FormalBftHeaderNodeDriverV3 {
    fn build_from_actions(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        encode: impl FnOnce() -> Result<Vec<u8>, String>,
    ) -> Result<NodeBftPrivateCandidateV3, String> {
        self.exact_parent(expected)?;
        if self.private.candidate(expected.height)?.is_some() {
            return Err("Node height has an original private candidate to resume".into());
        }
        let actions_cbor = encode()?;
        let candidate = self
            .execution
            .origin
            .build_candidate(&actions_cbor)
            .map_err(|_| "Node action execution rejected")?;
        if !self.membership_enabled
            && (candidate.commitment.transition.is_some()
                || candidate.commitment.transition_ref.is_some())
        {
            return Err("Node membership transitions are not installed".into());
        }
        Ok(NodeBftPrivateCandidateV3 {
            public_value: BftHeaderValueV3 {
                header: candidate.header,
                execution_commitment: candidate.commitment,
            },
            actions_cbor,
        })
    }

    #[cfg(test)]
    pub(crate) fn build_paid_local(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        actions: &[oasis7_node::NodeConsensusAction],
        pool: &oasis7_proto::memory_budget::MemoryBudget,
    ) -> Result<oasis7_proto::memory_budget::ReservedValue<NodeBftPrivateCandidateV3>, String> {
        let size = private_action_size(actions, "Node action execution rejected")?;
        let fee = pool
            .reserve(size, oasis7_proto::memory_budget::MemoryClass::Ordinary)
            .map_err(|_| "Node candidate output budget exhausted")?;
        let candidate = self.build_from_actions(expected, || {
            super::super::super::super::encode_measured_actions(actions, size)
        })?;
        if candidate.actions_cbor.capacity() != size {
            return Err("Node candidate output capacity mismatch".into());
        }
        Ok(fee.retain(candidate))
    }

    // The integration harness opts into the proposal pool. Startup and live
    // routing retain the existing admission policy until separately enabled.
    #[cfg(test)]
    pub(crate) fn validate_local_proposal(
        &mut self,
        schedule: &BftHeaderHeightScheduleV3,
        actions: &[oasis7_node::NodeConsensusAction],
        memory: &oasis7_proto::memory_budget::MemoryBudget,
    ) -> Result<(), String> {
        self.validate_action_batch_with_pool(schedule, actions, Some(memory))
    }

    fn validate_action_batch_with_pool(
        &mut self,
        schedule: &BftHeaderHeightScheduleV3,
        actions: &[oasis7_node::NodeConsensusAction],
        pool: Option<&oasis7_proto::memory_budget::MemoryBudget>,
    ) -> Result<(), String> {
        let context = self.current_bft_v3_execution_context(schedule)?;
        with_validation_bytes(actions, pool, |bytes| {
            self.check_parent_batch(&context, bytes)
        })
    }

    fn check_parent_batch(
        &mut self,
        context: &NodeBftExecutionContextV3,
        bytes: &[u8],
    ) -> Result<(), String> {
        let actual = self
            .execution
            .origin
            .build_candidate(bytes)
            .map_err(|_| "Node immutable parent-policy admission rejected")?;
        if actual.commitment.height != context.height
            || (!self.membership_enabled
                && (actual.commitment.transition.is_some()
                    || actual.commitment.transition_ref.is_some()))
        {
            return Err("Node batch changes unsupported membership".into());
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn validate_bound_local_batch(
        &mut self,
        schedule: &BftHeaderHeightScheduleV3,
        candidate: &NodeBftPrivateCandidateV3,
    ) -> Result<(), String> {
        let context = self.current_bft_v3_execution_context(schedule)?;
        self.check_parent_batch(&context, &candidate.actions_cbor)
    }

    pub(crate) fn open_from_handoff(
        records: &Path,
        store: LocalCasStore,
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV2,
        material: ClosedRecord,
        source: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<Self, String> {
        Self::open_with_network_mode(records, store, anchor, target, material, source, false)
    }
    /// Multi-validator admission is explicit and must be paired with the
    /// runtime's authenticated public and separately authorized private paths.
    pub(crate) fn open_from_handoff_with_peer_network(
        records: &Path,
        store: LocalCasStore,
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV2,
        material: ClosedRecord,
        source: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
    ) -> Result<Self, String> {
        Self::open_with_network_mode(records, store, anchor, target, material, source, true)
    }
    fn open_with_network_mode(
        records: &Path,
        store: LocalCasStore,
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV2,
        material: ClosedRecord,
        source: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
        peer_network: bool,
    ) -> Result<Self, String> {
        validate_storage_paths(records, store.root())
            .map_err(|error| recovery_stage("storage_paths", error))?;
        let (mut private, retained_source) = NodePrivateStore::open(records, store.clone(), source)
            .map_err(|error| recovery_stage("private_store", error))?;
        let mut execution = FormalBftHeaderLedgerExecutionV3::open_for_node(
            records,
            store,
            anchor,
            target,
            material,
            retained_source,
            true,
        )?;
        let initial_schedule = execution.origin.schedule.clone();
        if (!peer_network && initial_schedule.active_set().validators().len() != 1)
            || initial_schedule.pending_transition().is_some()
        {
            return Err(
                "native header Node requires explicit peer networking for multiple validators and does not yet admit pending transitions".into(),
            );
        }
        let cursor_height = execution.origin.handoff.handoff_position();
        let ledger_origin = execution.ledger.origin_digest()?;
        let material_identity = node_material_identity(
            &ledger_origin,
            private.instance_id(),
            execution.ledger.material_pin_digest()?,
        )?;
        capture_h_index(&execution.origin).map_err(|error| recovery_stage("h_index", error))?;
        let nodes = execution.origin.retained_nodes.accessed_nodes()?;
        private
            .bind_origin(
                &ledger_origin,
                &material_identity,
                cursor_height,
                &nodes,
                &mut |bytes| execution.ledger.reserve_external_material(bytes),
            )
            .map_err(|error| recovery_stage("bind_origin", error))?;
        execution
            .ledger
            .reserve_external_material(private.usage()?)?;
        let installed_world = execution.origin.parent_world.clone();
        Ok(Self {
            peer_network,
            membership_enabled: false,
            installed_world,
            execution,
            private,
            initial_schedule,
            material_identity,
            configured_binding: None,
            cursor_height,
        })
    }
    #[cfg(test)]
    pub(crate) fn inject_publication_failure(
        &mut self,
        height: u64,
        phase: &str,
    ) -> Result<(), String> {
        self.execution
            .inject_publication_failure(height, phase, false)
    }
    #[cfg(test)]
    pub(crate) fn clear_publication_failure(&mut self) {
        self.execution.ledger.clear_publication_failure();
    }
    pub(crate) fn handoff(&self) -> &VerifiedBftHandoffTargetV2 {
        &self.execution.origin.handoff
    }
    pub(crate) fn initial_schedule(&self) -> &BftHeaderHeightScheduleV3 {
        &self.initial_schedule
    }
    pub(crate) fn material_identity(&self) -> &str {
        &self.material_identity
    }
    pub(crate) fn world(&self) -> &RuntimeWorld {
        &self.installed_world
    }

    fn check_binding(&self, binding: &BftSignerBindingV3) -> Result<String, String> {
        binding
            .validate()
            .map_err(|_| "Node signer binding rejected")?;
        if binding.initial_schedule() != &self.initial_schedule
            || binding.material_identity != self.material_identity
            || binding.handoff().target_digest() != self.handoff().target_digest()
            || binding.handoff().activation_digest() != self.handoff().activation_digest()
            || (!self.peer_network && self.initial_schedule.active_set().validators().len() != 1)
            || self.initial_schedule.pending_transition().is_some()
        {
            return Err(
                "Node signer binding differs from original actual H or supported membership".into(),
            );
        }
        let digest = binding
            .digest()
            .map_err(|_| "Node signer binding digest rejected")?;
        if self
            .configured_binding
            .as_ref()
            .is_some_and(|expected| expected != &digest)
        {
            return Err("Node restart changed its configured signer binding".into());
        }
        Ok(digest)
    }
    fn require_configured(&self) -> Result<(), String> {
        if self.configured_binding.is_none() {
            return Err("formal header Node driver is not configured".into());
        }
        Ok(())
    }
    /// Rebuild the exact parent before every preview. Failed or alternative
    /// previews cannot contaminate retained dependency observations.
    fn reset_parent(&mut self) -> Result<(), String> {
        #[cfg(test)]
        let stage = hook_trace::Span::enter(hook_trace::Stage::LedgerReload, self.cursor_height);
        self.execution.ledger.reload()?;
        #[cfg(test)]
        hook_trace::Span::complete(stage, None);
        #[cfg(test)]
        let stage = hook_trace::Span::enter(hook_trace::Stage::UsageReserve, self.cursor_height);
        self.execution
            .ledger
            .reserve_external_material(self.private.usage()?)?;
        #[cfg(test)]
        hook_trace::Span::complete(stage, None);
        let h = self.handoff().handoff_position();
        if self.cursor_height == h {
            #[cfg(test)]
            let stage =
                hook_trace::Span::enter(hook_trace::Stage::InitialHandoff, self.cursor_height);
            let seed = self.private.origin_nodes()?;
            self.execution.origin = FormalBftHeaderExecutionV3::from_handoff(
                self.execution.inputs.anchor.clone(),
                self.execution.inputs.target.clone(),
                &self.execution.inputs.material,
                self.execution.inputs.source.clone(),
                seed,
                true,
            )?;
            #[cfg(test)]
            hook_trace::Span::complete(stage, None);
        } else {
            #[cfg(test)]
            let stage = hook_trace::Span::enter(hook_trace::Stage::VerifiedCut, self.cursor_height);
            let record = self
                .execution
                .ledger
                .record_at(self.cursor_height)
                .ok_or("Node replay cursor lost its original canonical record")?;
            let id = record.input().certificate.header.block_id()?;
            self.execution.verified_cut(self.cursor_height, &id)?;
            #[cfg(test)]
            hook_trace::Span::complete(stage, None);
        }
        // Historical replay is read-only: it must reject an unrecorded node.
        // Live execution may derive new nodes, but all parent reads must still
        // resolve solely through this verified strict overlay.
        #[cfg(test)]
        let stage = hook_trace::Span::enter(hook_trace::Stage::OriginMerge, self.cursor_height);
        let verified_parent = self.execution.origin.retained_nodes.clone();
        let mut parent_nodes: std::collections::BTreeMap<_, _> =
            self.private.origin_nodes()?.into_iter().collect();
        for (digest, bytes) in verified_parent.recorded_nodes()? {
            if parent_nodes
                .get(&digest)
                .is_some_and(|original| original != &bytes)
            {
                return Err("verified Node parent dependency bytes conflict".into());
            }
            parent_nodes.insert(digest, bytes);
        }
        let seed: Vec<_> = parent_nodes.into_iter().collect();
        let strict_source = formal_dependencies::RecordingBusinessIndexReaderV1::new_strict(
            verified_parent,
            seed.clone(),
        )?;
        #[cfg(test)]
        hook_trace::Span::complete(stage, None);
        #[cfg(test)]
        let stage = hook_trace::Span::enter(hook_trace::Stage::LiveHandoff, self.cursor_height);
        let mut live = FormalBftHeaderExecutionV3::from_handoff(
            self.execution.inputs.anchor.clone(),
            self.execution.inputs.target.clone(),
            &self.execution.inputs.material,
            strict_source,
            seed,
            false,
        )?;
        #[cfg(test)]
        hook_trace::Span::complete(stage, None);
        #[cfg(test)]
        let stage = hook_trace::Span::enter(hook_trace::Stage::HistoryReplay, self.cursor_height);
        #[cfg(test)]
        let mut replayed = 0u64;
        for record in self
            .execution
            .ledger
            .records()
            .filter(|record| record.height() <= self.cursor_height)
        {
            let entry = record.input();
            live.replay_next(&entry.certificate, &entry.actions_cbor)?;
            #[cfg(test)]
            {
                replayed += 1;
            }
        }
        #[cfg(test)]
        hook_trace::Span::complete(stage, Some(replayed));
        self.execution.origin = live;
        Ok(())
    }
    fn expected(&self) -> NodeBftExecutionContextV3 {
        NodeBftExecutionContextV3::from_schedule(&self.execution.origin.schedule)
    }
    fn exact_parent(&mut self, expected: &NodeBftExecutionContextV3) -> Result<(), String> {
        self.require_configured()?;
        self.reset_parent()?;
        if &self.expected() != expected {
            return Err("Node candidate uses a stale or foreign actual parent".into());
        }
        Ok(())
    }
    fn validate_candidate(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        candidate: &NodeBftPrivateCandidateV3,
    ) -> Result<(), String> {
        self.exact_parent(expected)?;
        let actual = self
            .execution
            .origin
            .build_candidate(&candidate.actions_cbor)
            .map_err(|_| "Node private candidate actual execution rejected")?;
        if actual.header != candidate.public_value.header
            || actual.commitment != candidate.public_value.execution_commitment
            || (!self.membership_enabled
                && (actual.commitment.transition.is_some()
                    || actual.commitment.transition_ref.is_some()))
        {
            return Err(
                "Node candidate differs from actual execution or supported membership".into(),
            );
        }
        Ok(())
    }
    /// Test-only detached World from the original qualified-parent execution.
    /// It does not retain a candidate, append a QC or install a canonical head.
    #[cfg(all(test, feature = "test_tier_full"))]
    pub(crate) fn preview_candidate_world_for_test(
        &mut self,
        context: NodeBftBuildContextV3,
    ) -> Result<RuntimeWorld, String> {
        self.exact_parent(&context.execution)?;
        if self.private.candidate(context.execution.height)?.is_some() {
            return Err("Node height has an original private candidate to resume".into());
        }
        if !self.membership_enabled {
            return Err("test World membership preview requires explicit opt-in".into());
        }
        let actions_cbor =
            encode_private_actions(&context.actions, "Node action execution rejected")?;
        self.execution
            .origin
            .preview_candidate_world_for_test(&actions_cbor)
    }

    fn private_candidate(
        &self,
        value: &BftHeaderValueV3,
    ) -> Result<NodeBftPrivateCandidateV3, String> {
        value
            .validate_binding()
            .map_err(|_| "Node public candidate binding rejected")?;
        let height = value.execution_commitment.height;
        let candidate = if let Some(candidate) = self.private.candidate_for_value(value)? {
            candidate
        } else {
            let input = self
                .execution
                .ledger
                .record_at(height)
                .ok_or("original Node private candidate is unavailable")?
                .input();
            NodeBftPrivateCandidateV3 {
                public_value: BftHeaderValueV3 {
                    header: input.certificate.header,
                    execution_commitment: input.certificate.execution_commitment,
                },
                actions_cbor: input.actions_cbor,
            }
        };
        if &candidate.public_value != value {
            return Err("Node requested different private bytes or public candidate".into());
        }
        Ok(candidate)
    }
}

impl NodeExecutionHook for FormalBftHeaderNodeDriverV3 {
    fn enable_bft_v3_membership_execution(&mut self) -> Result<(), String> {
        if self.membership_enabled {
            return Ok(());
        }
        if self.configured_binding.is_some() {
            return Err("enable header Node membership before configuring execution".into());
        }
        self.membership_enabled = true;
        Ok(())
    }
    fn on_commit(
        &mut self,
        _: oasis7_node::NodeExecutionCommitContext,
    ) -> Result<oasis7_node::NodeExecutionCommitResult, String> {
        Err("qualified-H header driver refuses legacy execution".into())
    }
    fn configure_bft_v3_execution(
        &mut self,
        binding: &BftSignerBindingV3,
    ) -> Result<Option<NodeBftExecutionHeadV3>, String> {
        let digest = self.check_binding(binding)?;
        self.configured_binding = Some(digest);
        self.cursor_height = self.handoff().handoff_position();
        self.reset_parent()?;
        // Structural disk history cannot itself authorize a Node head.
        Ok(None)
    }
    fn current_bft_v3_execution_context(
        &mut self,
        schedule: &BftHeaderHeightScheduleV3,
    ) -> Result<NodeBftExecutionContextV3, String> {
        self.require_configured()?;
        self.reset_parent()?;
        if schedule != &self.execution.origin.schedule {
            return Err("Node protocol and actual execution cursors differ".into());
        }
        Ok(self.expected())
    }
    fn pending_bft_v3_private_candidate(
        &mut self,
        expected: &NodeBftExecutionContextV3,
    ) -> Result<Option<NodeBftPrivateCandidateV3>, String> {
        self.exact_parent(expected)?;
        self.private.candidate(expected.height)
    }
    fn build_bft_v3_candidate(
        &mut self,
        context: NodeBftBuildContextV3,
    ) -> Result<NodeBftPrivateCandidateV3, String> {
        self.build_from_actions(&context.execution, || {
            encode_private_actions(&context.actions, "Node action execution rejected")
        })
    }
    fn preview_bft_v3_candidate(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        candidate: &NodeBftPrivateCandidateV3,
    ) -> Result<(), String> {
        self.validate_candidate(expected, candidate)
    }
    fn retain_bft_v3_private_candidate(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        candidate: &NodeBftPrivateCandidateV3,
    ) -> Result<String, String> {
        self.validate_candidate(expected, candidate)?;
        let nodes = self.execution.origin.retained_nodes.accessed_nodes()?;
        self.private.retain(candidate, &nodes, &mut |bytes| {
            self.execution.ledger.reserve_external_material(bytes)
        })
    }
    fn export_bft_v3_private_candidate(
        &mut self,
        value: &BftHeaderValueV3,
    ) -> Result<NodeBftPrivateCandidatePackageV3, String> {
        self.require_configured()?;
        self.private.export(value)
    }
    fn retain_received_bft_v3_private_candidate(
        &mut self,
        expected: &NodeBftExecutionContextV3,
        package: &NodeBftPrivateCandidatePackageV3,
    ) -> Result<String, String> {
        if package.dependency_nodes.len() > formal_dependencies::MAX_RETAINED_INDEX_NODES
            || !package.dependency_nodes.windows(2).all(|w| w[0].0 < w[1].0)
        {
            return Err("received Node dependency order/count differs".into());
        }
        let mut total = 0usize;
        for (digest, bytes) in &package.dependency_nodes {
            formal_dependencies::validate_node(digest, bytes)?;
            total = total
                .checked_add(bytes.len())
                .filter(|n| *n <= formal_dependencies::MAX_RETAINED_INDEX_TOTAL_BYTES)
                .ok_or("received Node dependency byte capacity")?;
        }
        let supplied: std::collections::BTreeMap<_, _> =
            package.dependency_nodes.iter().cloned().collect();
        formal_dependencies::validate_nodes(&supplied)?;
        // Never seed the strict parent with untrusted network material. The
        // actual transition must independently reproduce this exact closure.
        self.validate_candidate(expected, &package.candidate)?;
        let nodes = self.execution.origin.retained_nodes.accessed_nodes()?;
        if nodes != supplied {
            return Err("received Node dependencies differ from actual original transition".into());
        }
        self.private
            .retain_received(&package.candidate, &nodes, &mut |bytes| {
                self.execution.ledger.reserve_external_material(bytes)
            })
    }
    fn load_bft_v3_private_candidate(
        &mut self,
        value: &BftHeaderValueV3,
    ) -> Result<NodeBftPrivateCandidateV3, String> {
        self.require_configured()?;
        self.private_candidate(value)
    }
    fn lookup_bft_v3_public_value(
        &mut self,
        height: u64,
        header_id: &str,
    ) -> Result<Option<BftHeaderValueV3>, String> {
        self.require_configured()?;
        if header_id.len() != 64
            || !header_id
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err("Node public lookup header identity rejected".into());
        }
        if let Some(value) = self.private.public_value(height, header_id)? {
            return Ok(Some(value));
        }
        self.execution.ledger.reload()?;
        let Some(record) = self.execution.ledger.record_at(height) else {
            return Ok(None);
        };
        let input = record.input();
        let value = BftHeaderValueV3 {
            header: input.certificate.header,
            execution_commitment: input.certificate.execution_commitment,
        };
        if value.block_id()? != header_id {
            return Ok(None);
        }
        Ok(Some(value))
    }
    fn validate_bft_v3_action_payload(&mut self, payload: &[u8]) -> Result<(), String> {
        self.require_configured()?;
        // Actual batch execution still checks the original signed payload and
        // immutable parent policy before retention or signing.
        let envelope =
            oasis7_world_service::consensus_action_payload::decode_consensus_action_payload_envelope(payload)
                .map_err(|_| "Node action payload encoding rejected")?;
        match envelope.body {
            oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody::RuntimeAction {
                ..
            } => Ok(()),
            _ => Err("formal header Node requires a closed RuntimeAction payload".into()),
        }
    }
    fn validate_bft_v3_action_batch(
        &mut self,
        schedule: &BftHeaderHeightScheduleV3,
        actions: &[oasis7_node::NodeConsensusAction],
    ) -> Result<(), String> {
        self.validate_action_batch_with_pool(schedule, actions, None)
    }
    fn load_bft_v3_commit_history_page(
        &mut self,
        binding: &BftSignerBindingV3,
        after: u64,
        max: usize,
    ) -> Result<Vec<FormalBftCertifiedHeaderV3>, String> {
        self.check_binding(binding)?;
        if max == 0 || max > 64 {
            return Err("Node history page capacity".into());
        }
        self.execution.ledger.reload()?;
        Ok(self
            .execution
            .ledger
            .records()
            .filter(|record| record.height() > after)
            .take(max)
            .map(|record| record.input().certificate)
            .collect())
    }
    fn commit_bft_v3_certificate(
        &mut self,
        token: VerifiedBftHeaderCertificateV3,
    ) -> Result<NodeBftExecutionCommitResultV3, String> {
        self.require_configured()?;
        self.reset_parent()?;
        if token.schedule() != &self.execution.origin.schedule {
            return Err("Node commit differs from actual parent schedule".into());
        }
        let certificate = token.certified_header().clone();
        let value = BftHeaderValueV3 {
            header: certificate.header.clone(),
            execution_commitment: certificate.execution_commitment.clone(),
        };
        let private = self.private_candidate(&value)?;
        let executed = self
            .execution
            .origin
            .replay_next(&certificate, &private.actions_cbor)
            .map_err(|_| "Node canonical private execution rejected")?;
        let nodes = self.execution.origin.retained_nodes.accessed_nodes()?;
        let height = certificate.execution_commitment.height;
        let previous = if height == self.initial_schedule.height() {
            self.execution.ledger.origin_digest()?
        } else {
            self.execution
                .ledger
                .record_at(height - 1)
                .ok_or("Node canonical predecessor unavailable")?
                .digest()?
        };
        let entry = PrivateHeaderEntryV3 {
            certificate: certificate.clone(),
            actions_cbor: private.actions_cbor,
        };
        let record = storage::Record::from_actual(
            self.execution.ledger.origin()?,
            &previous,
            &entry,
            &executed,
            nodes.keys().cloned().collect(),
        )?;
        self.execution
            .ledger
            .reserve_external_material(self.private.usage()?)?;
        let mut entries = self
            .execution
            .ledger
            .records()
            .filter(|record| record.height() < height)
            .map(|record| record.input().certificate)
            .collect::<Vec<_>>();
        entries.push(certificate.clone());
        let public_prefix = FormalBftCertifiedHeaderPrefixV3 {
            schema_version: 1,
            entries,
        };
        self.execution
            .ledger
            .charge_proof(public_prefix.canonical_bytes()?.len())?;
        self.execution.ledger.accept_prepared(
            record,
            &executed.snapshot_bytes,
            &executed.journal_bytes,
            &nodes,
            &self.execution.store,
            true,
        )?;
        // Obtain the installed World only from a fresh strict durable replay.
        let cut = self.execution.verified_cut(height, token.block_id())?;
        let c = cut.proof().commitment();
        let install = blake3_hex(
            &serde_cbor::to_vec(&(
                "oasis7.formal.bft.node_install.v3",
                &self.material_identity,
                cut.durable_record_digest(),
                token.block_id(),
                &certificate.header.execution_commitment_hash,
                &c.execution_state_root,
                &c.state_root,
                &c.post_manifest_hash,
            ))
            .map_err(|_| "encode exact Node canonical install")?,
        );
        self.installed_world = cut.world().clone();
        self.cursor_height = height;
        let installed_semantic_root = self
            .world()
            .execution_state_identity()
            .map_err(|_| "installed Node World identity unavailable")?
            .state_root_hash;
        if installed_semantic_root != c.state_root {
            return Err("installed Node World differs from durable execution receipt".into());
        }
        Ok(NodeBftExecutionCommitResultV3 {
            height,
            header_id: token.block_id().into(),
            execution_commitment_hash: certificate.header.execution_commitment_hash,
            execution_state_root: c.execution_state_root.clone(),
            state_root: installed_semantic_root,
            post_manifest_hash: c.post_manifest_hash.clone(),
            driver_install_digest: install,
        })
    }
}

pub(super) fn node_material_identity(
    ledger_origin: &str,
    instance_id: &str,
    material_pin: &str,
) -> Result<String, String> {
    Ok(blake3_hex(
        &serde_cbor::to_vec(&(
            "oasis7.formal.bft.node_material.v3",
            ledger_origin,
            instance_id,
            material_pin,
        ))
        .map_err(|_| "encode original Node material identity")?,
    ))
}

/// Retain the bounded complete H index before the first signing lease: future
/// actions can touch branches no earlier proposal happened to observe.
pub(super) fn capture_h_index(origin: &FormalBftHeaderExecutionV3) -> Result<(), String> {
    use oasis7_distfs::controlled_authority::formal::business_index::{
        BUSINESS_INDEX_DEPTH, BusinessIndexNodeKindV1, BusinessIndexNodeV1, empty_subtree_hashes,
    };
    let empty = empty_subtree_hashes()?;
    let mut stack = vec![(
        origin.parent_result_tree.index_root().node_root.clone(),
        0usize,
    )];
    let mut visited = std::collections::BTreeSet::new();
    while let Some((digest, depth)) = stack.pop() {
        if depth > BUSINESS_INDEX_DEPTH {
            return Err("Node H index depth exceeded".into());
        }
        if digest == empty[depth] || !visited.insert((digest.clone(), depth)) {
            continue;
        }
        if visited.len() > formal_dependencies::MAX_RETAINED_INDEX_NODES {
            return Err("Node H index count capacity".into());
        }
        let bytes = origin
            .retained_nodes
            .read_node(&digest)?
            .ok_or("original Node H index node missing")?;
        match BusinessIndexNodeV1::decode(&bytes)?.kind {
            BusinessIndexNodeKindV1::Branch {
                depth: stored,
                left_hash,
                right_hash,
            } if usize::from(stored) == depth && depth < BUSINESS_INDEX_DEPTH => {
                stack.push((right_hash, depth + 1));
                stack.push((left_hash, depth + 1));
            }
            BusinessIndexNodeKindV1::Leaf(_) if depth == BUSINESS_INDEX_DEPTH => {}
            _ => return Err("Node H index node depth differs".into()),
        }
    }
    Ok(())
}

#[test]
fn private_action_output_checks_count_and_encoded_size_independently() {
    use oasis7_consensus::formal_bft_payload_v3::BFT_PRIVATE_ACTIONS_MAX_COUNT_V3 as MAX;
    use oasis7_node::NodeConsensusAction;

    let mut batch: Vec<_> = (1..=MAX)
        .map(|id| NodeConsensusAction::from_payload(id as u64, "v0", vec![24, 255]).unwrap())
        .collect();
    let original = serde_cbor::to_vec(&batch).unwrap();
    assert_eq!(encode_private_actions(&batch, "limit").unwrap(), original);
    use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
    let pool = MemoryBudget::new(original.len() + 8, 7).unwrap();
    let held = pool.reserve(1, MemoryClass::Ordinary).unwrap();
    let rejected = with_validation_bytes(&batch, Some(&pool), |bytes| {
        assert_eq!(bytes, original.as_slice());
        assert_eq!(pool.used(), original.len() + 1);
        Err::<(), _>("driver rejection".to_owned())
    });
    assert_eq!(rejected.unwrap_err(), "driver rejection");
    assert_eq!(pool.used(), 1);
    drop(held);
    let blocker = pool.reserve(2, MemoryClass::Ordinary).unwrap();
    assert_eq!(
        with_validation_bytes::<()>(&batch, Some(&pool), |_| panic!("unpaid validation"))
            .unwrap_err(),
        "Node proposal validation scratch budget exhausted"
    );
    assert_eq!(pool.used(), 2);
    drop(blocker);
    let length = with_validation_bytes(&batch, Some(&pool), |bytes| Ok(bytes.len())).unwrap();
    assert_eq!(length, original.len());
    assert_eq!(pool.used(), 0);
    batch.push(NodeConsensusAction::from_payload(MAX as u64 + 1, "v0", vec![1]).unwrap());
    assert_eq!(
        encode_private_actions(&batch, "count").unwrap_err(),
        "count"
    );

    // Every 255 costs two CBOR bytes in the historical integer sequence.
    let payload = vec![255; oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 / 2];
    let large = NodeConsensusAction::from_payload(1, "v0", payload).unwrap();
    assert_eq!(
        encode_private_actions(&[large], "bytes").unwrap_err(),
        "bytes"
    );
}
