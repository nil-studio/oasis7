//! #8337 Candidate for an already authenticated, bootstrap-free commit.
//! The caller owns consensus root, uniqueness and formal tick verification.
use super::super::world_service_cleanup_v2::{RetainedBatchError, check_paid_routes};
use oasis7_consensus::replicated_execution_input::{
    REPLICATED_EXECUTION_INPUT_ACTION_ID, REPLICATED_EXECUTION_INPUT_SUBMITTER,
};
use oasis7_node::{NodeConsensusAction, NodeExecutionCommitContext};
use oasis7_proto::{
    budgeted_cbor::DecodeError,
    memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_service::consensus_action_payload::{
    RetainedCatalogV1, RetainedRecordV1, retain_borrowed_committed_catalog_v1,
};

#[derive(Debug)]
pub(in super::super) enum Error {
    Input(DecodeError),
    Bootstrap,
    Agent(oasis7_node::SignedAgentRefusal),
    Batch(RetainedBatchError),
}

pub(in super::super) struct Batch<'a> {
    catalog: RetainedCatalogV1,
    commit: &'a NodeExecutionCommitContext,
    // Keep all action and view capacity charged until the last borrow ends.
    _views: ReservedValue<Vec<ReservedValue<&'a Vec<u8>>>>,
}

/// Only expose agent intents after every signature and correlation passed.
/// The retained batch owns all decoded records until the last borrow ends.
pub(in super::super) struct CheckedAgents<'a>(Batch<'a>);
impl CheckedAgents<'_> {
    #[cfg(test)]
    pub(in super::super) fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.0._views.uses_budget(memory)
    }

    #[cfg(test)]
    pub(in super::super) fn commit(&self) -> &NodeExecutionCommitContext {
        self.0.commit
    }

    pub(in super::super) fn intents(
        &self,
    ) -> impl ExactSizeIterator<
        Item = (
            &NodeConsensusAction,
            &oasis7_world_service::SubmitIntentRequest<oasis7_world_service::WorldServicePayloadV1>,
        ),
    > {
        self.0
            .records()
            .map(|(action, record)| (action, record.intent().expect("checked agent intent")))
    }
}

impl<'a> Batch<'a> {
    pub(in super::super) fn check_agents(
        self,
        expected: &oasis7_world_service::WorldIdentity,
        memory: &MemoryBudget,
        work: &mut CanonicalCborWorkV1,
        cancelled: &mut dyn FnMut() -> bool,
    ) -> Result<CheckedAgents<'a>, Error> {
        if !self._views.uses_budget(memory) {
            return Err(Error::Input(DecodeError::Memory));
        }
        charge(work, cancelled, 1, expected.world_id.len())?;
        if self.commit.world_id != expected.world_id || self.catalog.records().is_empty() {
            return Err(Error::Input(DecodeError::Invalid));
        }
        for (_, record) in self.records() {
            let request = record.intent().ok_or(Error::Input(DecodeError::Invalid))?;
            oasis7_node::verify_signed_agent_fields_v1(
                request,
                &expected.world_id,
                &expected.genesis_digest,
                memory,
                work,
                cancelled,
            )
            .map_err(Error::Agent)?;
        }
        charge(work, cancelled, 1, 0)?;
        Ok(CheckedAgents(self))
    }
}

impl Batch<'_> {
    /// Consume the entire retained batch. Neither the context nor the
    /// signed request can be substituted between routing and application.
    pub(in super::super) fn apply_cleanup(
        self,
        world: &mut oasis7_runtime::World,
        expected_world: &oasis7_world_service::WorldIdentity,
    ) -> Result<super::super::world_service_execution::StagedResults, String> {
        use oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody;
        let [record] = self.catalog.records() else {
            return Err("cleanup requires exactly one committed action".into());
        };
        let ConsensusActionPayloadBody::WorldCleanupV2 { request } = &record.envelope().body else {
            return Err("committed action is not cleanup v2".into());
        };
        super::super::world_service_cleanup_v2::apply_cleanup(
            world,
            self.commit,
            Some(expected_world),
            request,
        )
    }

    pub(in super::super) fn records(
        &self,
    ) -> impl ExactSizeIterator<Item = (&NodeConsensusAction, &RetainedRecordV1)> {
        self.commit
            .committed_actions
            .iter()
            .zip(self.catalog.records())
    }

    pub(in super::super) fn simulator_actions(
        &self,
    ) -> impl Iterator<
        Item = (
            &NodeConsensusAction,
            &oasis7_simulator::Action,
            &oasis7_simulator::ActionSubmitter,
        ),
    > {
        simulator_actions_from_records(self.records())
    }
}

/// Retain decoded envelopes alongside an independently paid action vector.
/// Dropping the original encoded wire bytes cannot leave the actions uncovered.
pub(in super::super) struct OwnedBatch {
    catalog: RetainedCatalogV1,
    actions: ReservedValue<Vec<NodeConsensusAction>>,
}

impl OwnedBatch {
    #[cfg(test)]
    pub(in super::super) fn uses_budget(&self, memory: &MemoryBudget) -> bool {
        self.actions.uses_budget(memory)
    }

    pub(in super::super) fn actions(&self) -> &[NodeConsensusAction] {
        self.actions.as_slice()
    }

    pub(in super::super) fn records(
        &self,
    ) -> impl ExactSizeIterator<Item = (&NodeConsensusAction, &RetainedRecordV1)> {
        self.actions.iter().zip(self.catalog.records())
    }

    pub(in super::super) fn simulator_actions(
        &self,
    ) -> impl Iterator<
        Item = (
            &NodeConsensusAction,
            &oasis7_simulator::Action,
            &oasis7_simulator::ActionSubmitter,
        ),
    > {
        simulator_actions_from_records(self.records())
    }
}

fn simulator_actions_from_records<'a>(
    records: impl Iterator<Item = (&'a NodeConsensusAction, &'a RetainedRecordV1)>,
) -> impl Iterator<
    Item = (
        &'a NodeConsensusAction,
        &'a oasis7_simulator::Action,
        &'a oasis7_simulator::ActionSubmitter,
    ),
> {
    use oasis7_world_service::consensus_action_payload::ConsensusActionPayloadBody;
    records.filter_map(|(action, record)| match &record.envelope().body {
        ConsensusActionPayloadBody::SimulatorAction {
            action: sim_action,
            submitter,
        } => Some((action, sim_action, submitter)),
        _ => None,
    })
}

/// Materialize an independently paid canonical result graph from a stable
/// Host source. The caller retains the original through both passes. The
/// transient wire allocation is released before ownership goes downstream.
pub(in super::super) fn paid_result(
    result: &oasis7_world_service::CanonicalIntentResultV1,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<
    oasis7_proto::memory_budget::PaidValue<oasis7_world_service::CanonicalIntentResultV1>,
    oasis7_world_service::consensus_action_payload::RuntimeIntentConversionError,
> {
    use oasis7_world_service::consensus_action_payload::{
        RuntimeIntentConversionError::{Decode, Encode},
        decode_paid_canonical_result_v1, encode_paid_canonical_result_v1,
    };
    let wire = encode_paid_canonical_result_v1(result, memory, work, cancelled, maximum)
        .map_err(Encode)?;
    decode_paid_canonical_result_v1(&wire, memory, work, cancelled, maximum).map_err(Decode)
}

fn charge(
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    visits: usize,
    bytes: usize,
) -> Result<(), Error> {
    if cancelled() {
        return Err(Error::Input(DecodeError::Cancelled));
    }
    let exhausted = || Error::Input(DecodeError::Work);
    let remaining = work
        .visits_remaining
        .checked_sub(visits as u64)
        .ok_or_else(exhausted)?;
    work.bytes_remaining = work
        .bytes_remaining
        .checked_sub(bytes as u64)
        .ok_or_else(exhausted)?;
    work.visits_remaining = remaining;
    Ok(())
}

pub(in super::super) fn action_vec_bytes(
    actions: &Vec<NodeConsensusAction>,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<usize, Error> {
    charge(work, cancelled, actions.len(), 0)?;
    let overflow = || Error::Input(DecodeError::Memory);
    let mut total = actions
        .capacity()
        .checked_mul(std::mem::size_of::<NodeConsensusAction>())
        .ok_or_else(overflow)?;
    for action in actions {
        charge(work, cancelled, 1, 0)?;
        total = total
            .checked_add(action.payload_cbor.capacity())
            .and_then(|n| n.checked_add(action.submitter_player_id.capacity()))
            .and_then(|n| n.checked_add(action.payload_hash.capacity()))
            .ok_or_else(overflow)?;
    }
    Ok(total)
}

fn validate_and_build_views<'a>(
    actions: &'a [NodeConsensusAction],
    mut backing: oasis7_proto::memory_budget::MemoryReservation,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
) -> Result<ReservedValue<Vec<ReservedValue<&'a Vec<u8>>>>, Error> {
    let overflow = || Error::Input(DecodeError::Memory);
    let mut views = Vec::new();
    views
        .try_reserve_exact(actions.len())
        .map_err(|_| overflow())?;
    if views.capacity() != actions.len() {
        return Err(overflow());
    }
    for action in actions {
        let bytes = &action.payload_cbor;
        // Each borrowed root carries its own share without a second pool debit.
        let fee = backing.split(bytes.capacity()).map_err(|_| overflow())?;
        charge(
            work,
            cancelled,
            1,
            action
                .submitter_player_id
                .len()
                .checked_mul(2)
                .ok_or_else(overflow)?,
        )?;
        let player = action.submitter_player_id.trim();
        if action.action_id == REPLICATED_EXECUTION_INPUT_ACTION_ID
            || player == REPLICATED_EXECUTION_INPUT_SUBMITTER
        {
            return Err(Error::Bootstrap);
        }
        if action.action_id == 0 || player.is_empty() || action.payload_hash.len() != 64 {
            return Err(Error::Input(DecodeError::Invalid));
        }
        // Avoid formatting potentially large diagnostics on invalid input.
        let mut hash = blake3::Hasher::new();
        for chunk in bytes.chunks(8192) {
            charge(work, cancelled, 1, chunk.len())?;
            hash.update(chunk);
        }
        charge(work, cancelled, 1, 64)?;
        if hash.finalize().to_hex().as_str() != action.payload_hash {
            return Err(Error::Input(DecodeError::Invalid));
        }
        views.push(fee.retain(bytes));
    }
    Ok(backing.retain(views))
}

pub(in super::super) fn retain<'a>(
    context: &'a NodeExecutionCommitContext,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<Batch<'a>, Error> {
    let actions = &context.committed_actions;
    let overflow = || Error::Input(DecodeError::Memory);
    let slots = actions
        .len()
        .checked_mul(std::mem::size_of::<ReservedValue<&Vec<u8>>>())
        .ok_or_else(overflow)?;
    // Admission is atomic across all borrowed originals. Read capacity
    // metadata only until we know the entire commit fits. The decoder's
    // per-root owned-byte ceiling remains independent of wire capacity.
    let total = action_vec_bytes(actions, work, cancelled)?
        .checked_add(slots)
        .ok_or_else(overflow)?;
    let backing = memory
        .reserve(total, MemoryClass::Ordinary)
        .map_err(|e| Error::Input(DecodeError::Pool(e)))?;
    let views = validate_and_build_views(actions, backing, work, cancelled)?;
    let catalog =
        retain_borrowed_committed_catalog_v1(views.as_slice(), memory, work, cancelled, maximum)
            .map_err(|e| Error::Batch(RetainedBatchError::Catalog(e)))?;
    check_paid_routes(catalog.routes(), false)
        .map_err(|e| Error::Batch(RetainedBatchError::Composition(e)))?;
    Ok(Batch {
        catalog,
        commit: context,
        _views: views,
    })
}

/// Retain a decoded catalog for an already-budgeted action vector.
/// Transient view reservations are released once the owned catalog is built;
/// any failure drops both transient reservations and the owned action vector.
pub(in super::super) fn retain_paid_actions(
    actions: ReservedValue<Vec<NodeConsensusAction>>,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut dyn FnMut() -> bool,
    maximum: usize,
) -> Result<OwnedBatch, Error> {
    if !actions.uses_budget(memory) {
        return Err(Error::Input(DecodeError::Memory));
    }
    let overflow = || Error::Input(DecodeError::Memory);
    let required = action_vec_bytes(&actions, work, cancelled)?;
    if actions.reserved_bytes() < required {
        return Err(Error::Input(DecodeError::Memory));
    }
    let slots = actions
        .len()
        .checked_mul(std::mem::size_of::<ReservedValue<&Vec<u8>>>())
        .ok_or_else(overflow)?;
    let mut transient = slots;
    for action in actions.iter() {
        transient = transient
            .checked_add(action.payload_cbor.capacity())
            .ok_or_else(overflow)?;
    }
    let backing = memory
        .reserve(transient, MemoryClass::Ordinary)
        .map_err(|e| Error::Input(DecodeError::Pool(e)))?;
    let catalog = {
        let views = validate_and_build_views(actions.as_slice(), backing, work, cancelled)?;
        let catalog = retain_borrowed_committed_catalog_v1(
            views.as_slice(),
            memory,
            work,
            cancelled,
            maximum,
        )
        .map_err(|e| Error::Batch(RetainedBatchError::Catalog(e)))?;
        check_paid_routes(catalog.routes(), false)
            .map_err(|e| Error::Batch(RetainedBatchError::Composition(e)))?;
        catalog
    };
    Ok(OwnedBatch { catalog, actions })
}

#[cfg(test)]
pub(in super::super) fn assert_batch_recovery(
    candidate: &NodeExecutionCommitContext,
    memory: &MemoryBudget,
    maximum: usize,
    allowance: impl Fn() -> CanonicalCborWorkV1,
) {
    let baseline = memory.used();
    let actions = &candidate.committed_actions;
    let total = actions.capacity() * std::mem::size_of::<NodeConsensusAction>()
        + actions.len() * std::mem::size_of::<ReservedValue<&Vec<u8>>>()
        + actions
            .iter()
            .map(|a| {
                a.payload_cbor.capacity()
                    + a.submitter_player_id.capacity()
                    + a.payload_hash.capacity()
            })
            .sum::<usize>();
    // A one-byte shortfall must refuse the entire batch before
    // reading player text or hashing even the first payload.
    let pressure = memory
        .reserve(maximum - baseline - total + 1, MemoryClass::Ordinary)
        .unwrap();
    let mut short = allowance();
    let before = short.bytes_remaining;
    assert!(
        matches!(retain(candidate,memory,&mut short,&mut ||false,maximum),
                    Err(Error::Input(DecodeError::Pool(e))) if e.requested==total && e.used==maximum-total+1)
    );
    assert_eq!(short.bytes_remaining, before);
    assert_eq!(memory.used(), maximum - total + 1);
    drop(pressure);
    // Cancel after at least one view has been retained and a
    // second reservation split. Both parts must be released.
    let second_view = 3 + actions[0].payload_cbor.len().div_ceil(8192);
    let mut admitted_polls = 0;
    assert!(matches!(
        retain(
            candidate,
            memory,
            &mut allowance(),
            &mut || {
                if memory.used() > baseline {
                    assert_eq!(memory.used(), baseline + total);
                    admitted_polls += 1;
                }
                admitted_polls == second_view
            },
            maximum
        ),
        Err(Error::Input(DecodeError::Cancelled))
    ));
    assert_eq!(admitted_polls, second_view);
    assert_eq!(memory.used(), baseline);
}
