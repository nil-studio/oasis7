//! Shared paid preparation of the existing per-tick consensus record.
//! No event IDs, event signatures, or second World are created here.
use super::*;

pub(super) struct Inputs<'a, I> {
    pub(super) tick: u64,
    // Historical replay retains its current-world context; ordinary adoption
    // uses the actual candidate tick to resolve height and parent.
    pub(super) context_tick: u64,
    pub(super) events: I,
    pub(super) scan_events: usize,
    pub(super) state_root: &'a str,
}
pub(super) struct PaidConsensus {
    value: TickConsensusRecord,
    fee: MemoryReservation,
}
impl PaidConsensus {
    pub(super) fn record(&self) -> &TickConsensusRecord {
        &self.value
    }
    // Only callers that have admitted both destination capacities may move it.
    pub(super) fn replace_at(
        self,
        values: &mut [TickConsensusRecord],
        fees: &mut [Option<MemoryReservation>],
        index: usize,
    ) {
        let old = std::mem::replace(&mut values[index], self.value);
        let old_fee = fees[index].replace(self.fee);
        drop(old);
        drop(old_fee);
    }
    pub(super) fn append_into(
        self,
        values: &mut Vec<TickConsensusRecord>,
        fees: &mut Vec<Option<MemoryReservation>>,
    ) {
        values.push(self.value);
        fees.push(Some(self.fee));
    }
}
/// Prepare the ordinary Tick record without installing it. Use the candidate
/// clock for consensus ancestry, not the still-unmodified World clock.
#[allow(dead_code)] // dark: #8600; private ordinary Tick candidate until tail wiring.
pub(in crate::world) fn prepare_ordinary_tick_prefix<'a, I, C>(
    world: &World,
    tick: u64,
    events: I,
    scan_events: usize,
    state_root: &'a str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<TickConsensusRecord>, StageError>
where
    I: Iterator<Item = &'a WorldEvent> + Clone,
    C: FnMut() -> bool,
{
    let memory = ctx.memory_budget().clone();
    let PaidConsensus { value, fee } = prepare(
        world,
        Inputs {
            tick,
            context_tick: tick,
            events,
            scan_events,
            state_root,
        },
        &memory,
        ctx,
    )?;
    Ok(fee.retain(value))
}

fn latch(first: &std::cell::RefCell<Option<StageError>>, error: StageError) -> WorldError {
    if first.borrow().is_none() {
        *first.borrow_mut() = Some(error);
    }
    WorldError::JournalMismatch
}
pub(super) fn prepare<'a, I, C>(
    world: &World,
    input: Inputs<'a, I>,
    memory: &MemoryBudget,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<PaidConsensus>
where
    I: Iterator<Item = &'a WorldEvent> + Clone,
    C: FnMut() -> bool,
{
    EffectEventStage::validate_profile(world)?;
    ctx.qualify_owned_control_allocations()?;
    if !memory.same_pool(ctx.memory_budget()) {
        return Err(StageError::Invalid("consensus context pool"));
    }
    let Inputs {
        tick,
        context_tick,
        events,
        scan_events,
        state_root,
    } = input;
    ctx.charge_work(scan_events as u64, 0)?;
    let count = events.clone().count();
    // Retained IDs, comparator set nodes, event-reference hash inputs and
    // both builder/validator temporary ID arrays coexist under this charge.
    let set = ctx.event_action_set_allocation_bytes(count)?;
    let signatures = ctx.event_signature_map_allocation_bytes(1)?;
    let bytes = sum(&[
        size_of::<TickConsensusRecord>(),
        mul(count, size_of::<[u64; 8]>() + 4 * size_of::<&WorldEvent>())?,
        mul(2, set)?,
        signatures,
        4096,
        mul(4, world.tick_consensus_authority_source.len())?,
        mul(4, state_root.len())?,
    ])?;
    let mut candidate_fee = memory.reserve(bytes, MemoryClass::Ordinary)?;
    // Select once from the immutable prefix. Feeding a filtering iterator to
    // the shared builder/validator would rescan unrelated ticks on every pass.
    // This one pointer vector fits the admitted four-reference scratch above.
    ctx.charge_work(scan_events as u64, 0)?;
    let mut selected = Vec::with_capacity(count);
    if selected.capacity() != count {
        return Err(StageError::Invalid("consensus reference capacity"));
    }
    for event in events {
        if selected.len() == count {
            return Err(StageError::Invalid("consensus event count changed"));
        }
        selected.push(event);
    }
    if selected.len() != count {
        return Err(StageError::Invalid("consensus event count changed"));
    }
    let events = selected.iter().copied();
    let failure = std::cell::RefCell::new(None);
    let mut charge = |visits, bytes| {
        if failure.borrow().is_some() {
            return Err(WorldError::JournalMismatch);
        }
        ctx.charge_work(visits, bytes)
            .map_err(|error| latch(&failure, StageError::Control(error)))
    };
    let candidate_result = (|| {
        world.charge_event_source_lookup(&world.tick_consensus_authority_source, &mut charge)?;
        let source = world
            .validate_tick_consensus_source_node(world.tick_consensus_authority_source.as_str())?;
        let extra_bytes = world.event_tick_text_allocation_bytes(&mut charge)?;
        let mut extra = memory
            .reserve(extra_bytes, MemoryClass::Ordinary)
            .map_err(|error| latch(&failure, StageError::Memory(error)))?;
        candidate_fee
            .merge(&mut extra)
            .map_err(|error| latch(&failure, StageError::Invalid(error)))?;
        let context = world.prepare_event_tick_context(context_tick, &mut charge)?;
        let candidate = world.build_tick_consensus_record_from_event_refs(
            crate::world::tick_consensus::EventTickBlockInputs {
                tick,
                source_node_id: &source,
                submission_role: crate::TickConsensusSubmissionRole::Authority,
                committed_context: None,
                state_root: {
                    charge(1, state_root.len() as u64)?;
                    state_root.to_owned()
                },
            },
            events.clone(),
            Some(&context),
            &mut charge,
        )?;
        world.validate_tick_consensus_candidate_for_event_refs(
            &candidate,
            events.clone(),
            &candidate.block.header.state_root,
            Some(&context),
            &mut charge,
        )?;
        Ok::<_, WorldError>(candidate)
    })();

    if let Some(error) = failure.into_inner() {
        drop(candidate_result);
        return Err(error);
    }
    match candidate_result {
        Ok(value) => Ok(PaidConsensus {
            value,
            fee: candidate_fee,
        }),
        Err(error) => Err(StageError::PaidWorld {
            error,
            _fee: candidate_fee,
        }),
    }
}

impl PaidConsensus {
    /// Adopt an existing baseline record by a fresh, fully admitted owned
    /// clone. The source's legacy spare capacity remains external input;
    /// qualified Vec/String clones allocate by len, not source capacity.
    pub(super) fn clone_existing<C: FnMut() -> bool>(
        record: &TickConsensusRecord,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        use oasis7_world_state::consensus::{
            TickBlock, TickBlockHeader, TickCertificate, TickExecutionDigest,
        };
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // TC array root=0, record=1, block/certificate=2, containers=3,
            // their String/scalar leaves=4. The complete schema is fixed.
            ctx.charge_work_at_depth(32, 0, 4)?;
            let TickConsensusRecord {
                block:
                    TickBlock {
                        header:
                            TickBlockHeader {
                                schema_version: _,
                                epoch: _,
                                tick: _,
                                parent_hash,
                                events_hash,
                                state_root,
                                executor_version,
                                randomness_seed,
                                chain_height: _,
                                chain_slot: _,
                                chain_epoch: _,
                                node_block_hash,
                                action_root,
                                committed_at_unix_ms: _,
                            },
                        ordered_action_ids,
                        ordered_event_ids,
                        event_count: _,
                        execution_digest:
                            TickExecutionDigest {
                                action_batch_hash,
                                domain_events_hash,
                                state_projection_hash,
                            },
                    },
                certificate:
                    TickCertificate {
                        block_hash,
                        consensus_height: _,
                        threshold: _,
                        authority_source,
                        submission_role: _,
                        signatures,
                    },
            } = record;
            let mut bytes = size_of::<TickConsensusRecord>();
            for text in [
                Some(parent_hash.as_str()),
                Some(events_hash.as_str()),
                Some(state_root.as_str()),
                Some(executor_version.as_str()),
                Some(randomness_seed.as_str()),
                node_block_hash.as_deref(),
                action_root.as_deref(),
                Some(action_batch_hash.as_str()),
                Some(domain_events_hash.as_str()),
                Some(state_projection_hash.as_str()),
                Some(block_hash.as_str()),
                Some(authority_source.as_str()),
            ]
            .into_iter()
            .flatten()
            {
                ctx.charge_work_at_depth(1, text.len() as u64, 4)?;
                bytes = add(bytes, text.len())?;
            }
            for ids in [ordered_action_ids, ordered_event_ids] {
                let size = mul(ids.len(), size_of::<u64>())?;
                ctx.charge_work_at_depth(ids.len() as u64, size as u64, 4)?;
                bytes = add(bytes, size)?;
            }
            bytes = add(
                bytes,
                ctx.event_signature_map_allocation_bytes(signatures.len())?,
            )?;
            ctx.charge_work(signatures.len() as u64, 0)?;
            for (key, value) in signatures {
                let size = add(key.len(), value.len())?;
                ctx.charge_work_at_depth(2, size as u64, 4)?;
                bytes = add(bytes, size)?;
            }
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            // Both Vecs and every key/value use the pinned Global clone-by-len
            // implementations. Empty BTree clone creates a fresh empty map;
            // nonempty nodes use the same qualified bound as the decoder.
            Ok(Self {
                value: record.clone(),
                fee,
            })
        })
    }
}
