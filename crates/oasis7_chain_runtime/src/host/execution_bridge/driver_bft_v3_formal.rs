//! Actual private-input World execution for the independently admitted wire 3.
//! No method here publishes a canonical head or grants signing authority.
use super::*;
use oasis7_bft_protocol::v3::{BFT_PROTOCOL_VERSION_V3, BftBlockHeaderV3, actions_cbor_digest_v3};
use oasis7_formal_protocol::bft::{
    BftHeaderHeightScheduleV3, BftProfileTargetV2, BoundFormalBftHeaderV3,
    FormalBftCertifiedHeaderV3, VerifiedBftHandoffTargetV2, VerifiedBftHeaderCertificateV3,
    verify_formal_bft_handoff_v2, verify_formal_bft_header_certificate_v3,
};

/// Public commitments only; private input is retained separately by the caller.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct FormalBftHeaderCandidateV3 {
    pub(crate) header: BftBlockHeaderV3,
    pub(crate) commitment: FormalBftExecutionCommitmentV1,
}

pub(crate) struct FormalBftHeaderExecutionV3 {
    handoff: VerifiedBftHandoffTargetV2,
    schedule: BftHeaderHeightScheduleV3,
    parent_record: CanonicalRecordV1,
    parent_world: RuntimeWorld,
    parent_result_tree: FormalBusinessResultTreeV1,
    business_reader: formal_business_package::SharedBusinessReader,
    retained_nodes: Arc<formal_dependencies::RecordingBusinessIndexReaderV1>,
    tip: Option<VerifiedBftHeaderCertificateV3>,
}

/// A replay result remains private. The durable publisher must reread and
/// reproduce every height before creating its own publication capability.
pub(crate) struct ExecutedFormalHeaderV3 {
    pub(crate) candidate: FormalBftHeaderCandidateV3,
    pub(crate) world: RuntimeWorld,
    pub(crate) snapshot_bytes: Vec<u8>,
    pub(crate) journal_bytes: Vec<u8>,
    pub(crate) result_tree: FormalBusinessResultTreeV1,
    pub(crate) result_delta:
        oasis7_distfs::controlled_authority::formal::business_index::BusinessIndexDeltaV1,
}

impl FormalBftHeaderExecutionV3 {
    pub(crate) fn from_handoff(
        anchor: VerifiedFormalReadAnchorV1,
        target: BftProfileTargetV2,
        material: &ClosedRecord,
        source: Arc<dyn BusinessIndexNodeReader + Send + Sync>,
        seed: Vec<(String, Vec<u8>)>,
        strict: bool,
    ) -> Result<Self, String> {
        let handoff = verify_formal_bft_handoff_v2(&anchor, target)?;
        validate_handoff_material_for_scope(&anchor, &handoff.target().scope, material)?;
        let retained_nodes = if strict {
            formal_dependencies::RecordingBusinessIndexReaderV1::new_strict(source, seed)?
        } else {
            formal_dependencies::RecordingBusinessIndexReaderV1::new(source, seed)?
        };
        let business_reader = formal_business_package::SharedBusinessReader(retained_nodes.clone());
        let restored = restore_handoff_world(&anchor, material, &business_reader)?;
        let semantic = restored
            .world
            .execution_state_identity()
            .map_err(|error| format!("read wire 3 H semantic root: {error:?}"))?
            .state_root_hash;
        let manifest = restored
            .world
            .current_manifest_hash()
            .map_err(|error| format!("read wire 3 H manifest: {error:?}"))?;
        let schedule = handoff.initial_schedule_after_handoff_replay(&semantic, &manifest)?;
        // Validate the real H and parent policy immediately, independently of
        // any future QC. Keep the execution parent itself unattached.
        let mut checked = restored.world.clone();
        checked
            .attach_formal_bft_header_handoff_parent_v3(&handoff, &schedule)
            .map_err(|error| format!("bind actual wire 3 H: {error:?}"))?;
        Ok(Self {
            handoff,
            schedule,
            parent_record: anchor.head().record().clone(),
            parent_world: restored.world,
            parent_result_tree: restored.result_tree,
            business_reader,
            retained_nodes,
            tip: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn schedule(&self) -> &BftHeaderHeightScheduleV3 {
        &self.schedule
    }
    #[cfg(test)]
    pub(crate) fn parent_world(&self) -> &RuntimeWorld {
        &self.parent_world
    }

    pub(crate) fn build_candidate(
        &self,
        private_actions: &[u8],
    ) -> Result<FormalBftHeaderCandidateV3, String> {
        Ok(self.execute(private_actions)?.candidate)
    }

    /// Replay one original candidate independently of the prefix recorder.
    /// Both authenticated read views use the candidate's strictly closed byte set.
    fn execute_closed_candidate(
        &self,
        private_actions: &[u8],
        seed: Vec<(String, Vec<u8>)>,
    ) -> Result<ExecutedFormalHeaderV3, String> {
        let reader = formal_dependencies::RecordingBusinessIndexReaderV1::new_strict(
            self.retained_nodes.clone(),
            seed,
        )?;
        let candidate = self.with_candidate_reader(reader.clone())?;
        let executed = candidate.execute(private_actions)?;
        if reader
            .accessed_nodes()?
            .keys()
            .ne(reader.recorded_refs()?.iter())
        {
            return Err("closed candidate archive contains unobserved dependencies".into());
        }
        Ok(executed)
    }

    fn with_candidate_reader(
        &self,
        reader: Arc<formal_dependencies::RecordingBusinessIndexReaderV1>,
    ) -> Result<Self, String> {
        Ok(Self {
            handoff: self.handoff.clone(),
            schedule: self.schedule.clone(),
            parent_record: self.parent_record.clone(),
            parent_world: self
                .parent_world
                .clone_with_independent_formal_history_reader(reader.clone())?,
            parent_result_tree: self.parent_result_tree.clone(),
            business_reader: formal_business_package::SharedBusinessReader(reader.clone()),
            retained_nodes: reader,
            tip: self.tip.clone(),
        })
    }

    pub(crate) fn verify_and_execute(
        &self,
        entry: &FormalBftCertifiedHeaderV3,
        private_actions: &[u8],
    ) -> Result<(VerifiedBftHeaderCertificateV3, ExecutedFormalHeaderV3), String> {
        let verified = verify_formal_bft_header_certificate_v3(&self.schedule, entry)?;
        let paid = decode_bound_actions_paid(verified.bound_header(), private_actions)?;
        let actions_digest = verified.bound_header().header().actions_cbor_digest.clone();
        let actions = paid.actions().to_vec();
        drop(paid);
        let executed = self.execute_with_actions(actions_digest, actions, private_actions)?;
        if executed.candidate.header != entry.header
            || executed.candidate.commitment != entry.execution_commitment
        {
            return Err("wire 3 certificate differs from actual World execution".into());
        }
        Ok((verified, executed))
    }

    /// Dark #8337. Verify the certified header and perform a single budgeted decode +
    /// catalog retention pass under `MemoryBudget`, dropping `raw_actions` before
    /// retaining `OwnedBatch`.
    #[allow(dead_code)] // dark: #8337
    pub(super) fn verify_and_retain_paid_catalog(
        &self,
        entry: &FormalBftCertifiedHeaderV3,
        raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
        policy: PaidFormalCatalogPolicy<'_>,
    ) -> Result<
        (
            VerifiedBftHeaderCertificateV3,
            super::super::super::super::super::driver_replicated_input::borrowed_catalog::OwnedBatch,
        ),
        PaidFormalVerifyError,
    >{
        let verified = verify_formal_bft_header_certificate_v3(&self.schedule, entry)
            .map_err(PaidFormalVerifyError::Certificate)?;
        let batch =
            decode_and_retain_paid_bound_catalog(verified.bound_header(), raw_actions, policy)?;
        Ok((verified, batch))
    }

    /// Advance only through actual, sequential H-anchored execution. This is
    /// replay state, not proof that the record was durably committed.
    pub(crate) fn replay_next(
        &mut self,
        entry: &FormalBftCertifiedHeaderV3,
        private_actions: &[u8],
    ) -> Result<ExecutedFormalHeaderV3, String> {
        let (verified, executed) = self.verify_and_execute(entry, private_actions)?;
        for node in &executed.result_delta.node_writes {
            self.business_reader
                .cache_content_node(&node.digest, &node.bytes)?;
        }
        self.schedule = verified.next_height_schedule().clone();
        self.parent_world = executed.world.clone();
        self.parent_result_tree = executed.result_tree.clone();
        self.tip = Some(verified);
        Ok(executed)
    }

    /// Detached test preview through the same execution, authorization, manifest
    /// and commitment pipeline. This cannot publish or install a canonical cut.
    #[cfg(all(test, feature = "test_tier_full"))]
    pub(crate) fn preview_candidate_world_for_test(
        &self,
        private_actions: &[u8],
    ) -> Result<RuntimeWorld, String> {
        self.execute(private_actions).map(|executed| executed.world)
    }

    fn execute(&self, private_actions: &[u8]) -> Result<ExecutedFormalHeaderV3, String> {
        let actions_digest = actions_cbor_digest_v3(private_actions)?;
        let paid = decode_unbound_actions_paid(private_actions)?;
        let actions = paid.actions().to_vec();
        drop(paid);
        self.execute_with_actions(actions_digest, actions, private_actions)
    }

    fn execute_with_actions(
        &self,
        actions_digest: String,
        actions: Vec<oasis7_consensus::node_consensus_action::NodeConsensusAction>,
        private_actions: &[u8],
    ) -> Result<ExecutedFormalHeaderV3, String> {
        let action_root = super::super::super::action_root(&actions)?;
        let schedule = &self.schedule;
        let parent = &self.parent_world;
        let identity = parent
            .execution_state_identity()
            .map_err(|error| format!("read wire 3 parent semantic root: {error:?}"))?;
        let manifest = parent
            .current_manifest_hash()
            .map_err(|error| format!("read wire 3 parent manifest: {error:?}"))?;
        if schedule.activation_digest() != self.handoff.activation_digest()
            || schedule.scope() != &self.handoff.target().scope
            || schedule.parent_tick() != parent.state().time
            || schedule.parent_state_root() != identity.state_root_hash
            || schedule.parent_manifest_hash() != manifest
            || schedule.height()
                != parent
                    .state()
                    .time
                    .checked_add(1)
                    .ok_or("wire 3 execution tick overflow")?
            || parent.pending_actions_len() != 0
            || parent.pending_effects_len() != 0
        {
            return Err("wire 3 execution differs from its exact replayed parent".into());
        }
        super::super::validate_world_scope_for_scope(parent, schedule.scope())?;
        let input_hash =
            execution_input_hash(&self.handoff, schedule, &action_root, &actions_digest)?;
        let commit_context = super::super::make_commit_context_for_binding(
            schedule.scope(),
            schedule.authority_epoch(),
            FORMAL_BFT_EXECUTION_TICK_AUTHORITY,
            schedule.height(),
            input_hash.clone(),
            actions,
        )?;
        let runtime_actions = super::super::super::decode_closed_runtime_actions(&commit_context)?;
        super::super::governance::validate_validator_transition_action_schedule_v2(
            schedule,
            &runtime_actions,
        )?;
        let mut next_world = parent.clone();
        match &self.tip {
            Some(tip) => {
                if tip.next_height_schedule() != schedule {
                    return Err("wire 3 replay tip has a foreign successor schedule".into());
                }
                next_world.attach_formal_bft_header_successor_parent_v3(&self.handoff, tip)
            }
            None => next_world.attach_formal_bft_header_handoff_parent_v3(&self.handoff, schedule),
        }
        .map_err(|error| format!("attach actual wire 3 World parent: {error:?}"))?;
        let executed = super::super::execution::finish_prepared_world_transition(
            super::super::execution::PreparedWorldTransition {
                parent,
                next_world,
                scope: schedule.scope(),
                authority_epoch: schedule.authority_epoch(),
                schedule,
                height: schedule.height(),
                input_hash: &input_hash,
                action_root: &action_root,
                tick_authority: FORMAL_BFT_EXECUTION_TICK_AUTHORITY,
                commit_context,
                runtime_actions,
            },
        )?;
        let projection_root =
            oasis7_world_service::formal_projection::commitments_for_world(&executed.world)?
                .root()?;
        let new_results = newly_recorded_results(parent, &executed.world)?;
        let parent_result_root = self.parent_result_tree.root()?;
        let result_update = FormalBusinessResultTreeV1::extend_bft_successor(
            oasis7_world_service::formal_result::FormalBftResultSuccessorInputV1 {
                world: &executed.world,
                identity: &self.parent_record.world,
                height: schedule.height(),
                parent_result_root: &parent_result_root,
                execution_state_root: &executed.execution_state_root,
                previous: &self.parent_result_tree,
                new_results: &new_results,
                reader: &self.business_reader,
            },
        )?;
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: BFT_FORMAL_EXECUTION_DOMAIN_V1.to_owned(),
            schema_version: 1,
            profile: self.handoff.target().profile.clone(),
            profile_version: self.handoff.target().profile_version,
            activation_digest: self.handoff.activation_digest().to_owned(),
            scope: schedule.scope().clone(),
            height: schedule.height(),
            parent_commit_ref: schedule.parent_commit_ref().to_owned(),
            parent_tick: schedule.parent_tick(),
            parent_semantic_state_root: schedule.parent_state_root().to_owned(),
            authority_epoch: schedule.authority_epoch(),
            active_validator_set_hash: schedule.active_set().set_hash().to_owned(),
            schedule_policy_hash: schedule.policy_hash().to_owned(),
            manifest_hash: schedule.parent_manifest_hash().to_owned(),
            post_manifest_hash: executed.post_manifest_hash,
            action_root,
            event_root: executed.event_root,
            execution_state_root: executed.execution_state_root,
            state_root: executed.state_root,
            projection_root,
            result_root: result_update.tree.root()?,
            transition: executed.transition,
            transition_ref: executed.transition_ref,
        };
        commitment.validate()?;
        let header = BftBlockHeaderV3 {
            protocol_version: BFT_PROTOCOL_VERSION_V3,
            execution_commitment_hash: commitment.digest()?,
            actions_cbor_digest: actions_digest,
        };
        let bound = BoundFormalBftHeaderV3::bind(header.clone(), commitment.clone())?;
        decode_bound_actions_paid(&bound, private_actions)?;
        Ok(ExecutedFormalHeaderV3 {
            candidate: FormalBftHeaderCandidateV3 { header, commitment },
            world: executed.world,
            snapshot_bytes: executed.snapshot_bytes,
            journal_bytes: executed.journal_bytes,
            result_tree: result_update.tree,
            result_delta: result_update.delta,
        })
    }
}

fn decode_bound_actions_paid(
    bound: &BoundFormalBftHeaderV3,
    private_actions: &[u8],
) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, String> {
    if private_actions.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
        return Err("wire 3 private actions byte capacity".into());
    }
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
        .map_err(|_| "wire 3 private actions memory budget".to_string())?;
    let raw_bytes = private_actions.to_vec();
    let raw = memory
        .reserve(
            raw_bytes.capacity(),
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .map_err(|_| "wire 3 private actions raw memory budget".to_string())?
        .retain(raw_bytes);
    let mut work = raw.len().saturating_mul(4).saturating_add(4096);
    oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
        bound,
        &raw,
        &memory,
        &mut work,
        &mut || false,
    )
    .map_err(|err| format!("wire 3 private actions rejected: {err:?}"))
}

fn decode_unbound_actions_paid(
    private_actions: &[u8],
) -> Result<oasis7_consensus::private_actions_budget_v3::PaidPrivateActions, String> {
    if private_actions.len() > oasis7_bft_protocol::BFT_MAX_ACTIONS_CBOR_BYTES_V1 {
        return Err("wire 3 private actions byte capacity".into());
    }
    let memory = oasis7_proto::memory_budget::MemoryBudget::new(16 << 20, 0)
        .map_err(|_| "wire 3 private actions memory budget".to_string())?;
    let raw_bytes = private_actions.to_vec();
    let raw = memory
        .reserve(
            raw_bytes.capacity(),
            oasis7_proto::memory_budget::MemoryClass::Ordinary,
        )
        .map_err(|_| "wire 3 private actions raw memory budget".to_string())?
        .retain(raw_bytes);
    let mut work = raw.len().saturating_mul(4).saturating_add(4096);
    oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_unbound(
        &raw,
        &memory,
        &mut work,
        &mut || false,
    )
    .map_err(|err| format!("wire 3 private actions rejected: {err:?}"))
}

fn execution_input_hash(
    handoff: &VerifiedBftHandoffTargetV2,
    schedule: &BftHeaderHeightScheduleV3,
    action_root: &str,
    actions_digest: &str,
) -> Result<String, String> {
    let payload = (
        "oasis7.formal.bft.execution_input.v3",
        handoff.activation_digest(),
        schedule.scope(),
        schedule.height(),
        schedule.parent_commit_ref(),
        schedule.parent_tick(),
        schedule.parent_state_root(),
        schedule.authority_epoch(),
        schedule.active_set().set_hash(),
        schedule.policy_hash(),
        schedule.parent_manifest_hash(),
        action_root,
        actions_digest,
    );
    super::super::cbor_digest(&payload, "encode wire 3 execution input", None)
}

#[path = "driver_bft_v3_formal_private.rs"]
mod private;
pub(crate) use private::{
    PRIVATE_HEADER_PREFIX_MAX_BYTES_V3, PrivateHeaderEntryV3, PrivateHeaderPrefixV3,
};

#[path = "driver_bft_v3_formal_storage.rs"]
mod storage;

#[path = "driver_bft_v3_formal_prefix.rs"]
#[cfg(not(test))]
mod prefix;
#[cfg(test)]
#[path = "driver_bft_v3_formal_prefix.rs"]
pub(crate) mod prefix;
pub(crate) use prefix::{
    ArchivedOriginalSourceReaderV1, CommittedPrefixArchiveRefV1, FormalBftHeaderLedgerExecutionV3,
    FormalBftHeaderNodeDriverV3, OriginalCandidateArchivePinV1, OriginalSourceArchivePinV1,
    ReplayedCommittedPrefixV1, ReplayedOriginalCandidateV1,
};

#[allow(dead_code)] // dark: #8337
#[derive(Debug)]
pub(super) enum PaidFormalVerifyError {
    Certificate(String),
    Actions(oasis7_consensus::private_actions_budget_v3::DecodeError),
    Catalog(super::super::super::super::super::driver_replicated_input::borrowed_catalog::Error),
}

#[allow(dead_code)] // dark: #8337
pub(super) struct PaidFormalCatalogPolicy<'a> {
    pub(super) memory: &'a oasis7_proto::memory_budget::MemoryBudget,
    pub(super) decode_work: &'a mut usize,
    pub(super) catalog_work: &'a mut oasis7_wasm_abi::CanonicalCborWorkV1,
    pub(super) cancel: &'a mut dyn FnMut() -> bool,
    pub(super) maximum: usize,
}

/// Dark #8337. Single-pass budgeted decode + catalog retention for a bound formal
/// BFT header, dropping `raw_actions` before retaining `OwnedBatch`.
#[allow(dead_code)] // dark: #8337
pub(super) fn decode_and_retain_paid_bound_catalog(
    bound: &BoundFormalBftHeaderV3,
    raw_actions: oasis7_proto::memory_budget::ReservedValue<Vec<u8>>,
    policy: PaidFormalCatalogPolicy<'_>,
) -> Result<
    super::super::super::super::super::driver_replicated_input::borrowed_catalog::OwnedBatch,
    PaidFormalVerifyError,
> {
    let paid = oasis7_consensus::private_actions_budget_v3::PaidPrivateActions::decode_bound(
        bound,
        &raw_actions,
        policy.memory,
        policy.decode_work,
        policy.cancel,
    )
    .map_err(PaidFormalVerifyError::Actions)?;
    drop(raw_actions);
    super::super::super::super::super::driver_replicated_input::borrowed_catalog::retain_paid_actions(
        paid.into_reserved(),
        policy.memory,
        policy.catalog_work,
        policy.cancel,
        policy.maximum,
    )
    .map_err(PaidFormalVerifyError::Catalog)
}

#[cfg(test)]
mod paid_formal_verify_tests {
    use super::*;

    #[test]
    fn single_pass_paid_bound_catalog_bridge_keeps_budget_and_recovers() {
        use oasis7_bft_protocol::v2::BftScopeV2;
        use oasis7_consensus::{
            node_consensus_action::{NodeConsensusAction, compute_consensus_action_root},
            private_actions_budget_v3::DecodeError,
        };
        use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
        use oasis7_runtime::Action as RuntimeAction;
        use oasis7_simulator::{Action as SimulatorAction, ActionSubmitter};
        use oasis7_wasm_abi::CanonicalCborWorkV1;
        use oasis7_world_service::consensus_action_payload::{
            ConsensusActionPayloadEnvelope, encode_paid_canonical_consensus_payload_v1,
        };

        let h = |n: u8| format!("{n:02x}").repeat(32);
        let maximum = 16 << 20;
        let memory = MemoryBudget::new(maximum, 0).unwrap();
        let allowance = || CanonicalCborWorkV1 {
            visits_remaining: 1_000_000,
            bytes_remaining: 16 << 20,
            max_depth: 64,
            max_map_keys: 256,
            max_key_bytes: 4096,
        };
        let envelopes = [
            ConsensusActionPayloadEnvelope::from_simulator_action(
                SimulatorAction::RegisterPowerPlant {
                    facility_id: "plant".into(),
                    location_id: "site".into(),
                    owner: oasis7_simulator::ResourceOwner::Location {
                        location_id: "site".into(),
                    },
                    capacity_per_tick: 100,
                    fuel_cost_per_pu: 1,
                    maintenance_cost: 2,
                    efficiency: 0.1,
                    degradation: -0.0,
                },
                ActionSubmitter::System,
            ),
            ConsensusActionPayloadEnvelope::from_runtime_action(RuntimeAction::RegisterAgent {
                agent_id: "runtime".into(),
                pos: oasis7_agent_api::world_action::GeoPos::new(1, 2, 3),
            }),
        ];
        let actions: Vec<NodeConsensusAction> = {
            let mut work = allowance();
            envelopes
                .iter()
                .enumerate()
                .map(|(i, env)| {
                    let wire = encode_paid_canonical_consensus_payload_v1(
                        env,
                        &memory,
                        &mut work,
                        &mut || false,
                        maximum,
                    )
                    .unwrap();
                    NodeConsensusAction::from_payload(1 + i as u64, "transport", wire.to_vec())
                        .unwrap()
                })
                .collect()
        };
        let actions_cbor = serde_cbor::to_vec(&actions).unwrap();
        let commitment = FormalBftExecutionCommitmentV1 {
            domain: "oasis7.formal.bft.execution.v1".into(),
            schema_version: 1,
            profile: "bft".into(),
            profile_version: 1,
            activation_digest: h(1),
            scope: BftScopeV2 {
                world_id: "formal-exec-paid".into(),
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
        let bound = BoundFormalBftHeaderV3::bind(header, commitment).unwrap();
        let reserve_raw = |pool: &MemoryBudget, bytes: Vec<u8>| {
            pool.reserve(bytes.capacity(), MemoryClass::Ordinary)
                .unwrap()
                .retain(bytes)
        };
        let decode_limit = 4 * actions_cbor.len();

        // Tampered raw bytes rejected by bound digest check and refunded cleanly.
        let mut wrong = actions_cbor.clone();
        wrong[0] ^= 1;
        assert!(matches!(
            decode_and_retain_paid_bound_catalog(
                &bound,
                reserve_raw(&memory, wrong),
                PaidFormalCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
            ),
            Err(PaidFormalVerifyError::Actions(DecodeError::WrongDigest))
        ));
        assert_eq!(memory.used(), 0);

        // Foreign pool rejected without leaking either pool.
        let foreign = MemoryBudget::new(maximum, 0).unwrap();
        assert!(matches!(
            decode_and_retain_paid_bound_catalog(
                &bound,
                reserve_raw(&foreign, actions_cbor.clone()),
                PaidFormalCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || false,
                    maximum,
                },
            ),
            Err(PaidFormalVerifyError::Actions(DecodeError::WrongOwner))
        ));
        assert_eq!(foreign.used(), 0);
        assert_eq!(memory.used(), 0);

        // Cancellation refunds raw bytes and decoded allocations cleanly.
        assert!(matches!(
            decode_and_retain_paid_bound_catalog(
                &bound,
                reserve_raw(&memory, actions_cbor.clone()),
                PaidFormalCatalogPolicy {
                    memory: &memory,
                    decode_work: &mut { decode_limit },
                    catalog_work: &mut allowance(),
                    cancel: &mut || true,
                    maximum,
                },
            ),
            Err(PaidFormalVerifyError::Actions(DecodeError::Cancelled))
        ));
        assert_eq!(memory.used(), 0);

        // Success: drops raw bytes, retains OwnedBatch, preserves -0.0, refunds on drop.
        let raw = reserve_raw(&memory, actions_cbor);
        let raw_bytes = raw.reserved_bytes();
        let batch = decode_and_retain_paid_bound_catalog(
            &bound,
            raw,
            PaidFormalCatalogPolicy {
                memory: &memory,
                decode_work: &mut { decode_limit },
                catalog_work: &mut allowance(),
                cancel: &mut || false,
                maximum,
            },
        )
        .unwrap();
        assert!(batch.uses_budget(&memory));
        assert!(memory.used() > 0 && memory.used() != raw_bytes);
        assert_eq!(batch.actions().len(), envelopes.len());
        let sim: Vec<_> = batch.simulator_actions().collect();
        assert_eq!(sim.len(), 1);
        if let SimulatorAction::RegisterPowerPlant { degradation, .. } = sim[0].1 {
            assert_eq!(degradation.to_bits(), (-0.0_f64).to_bits());
        } else {
            panic!("expected RegisterPowerPlant simulator action");
        }
        drop(batch);
        assert_eq!(memory.used(), 0);
    }
}
