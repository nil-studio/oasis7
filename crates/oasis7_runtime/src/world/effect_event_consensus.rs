//! Shared paid preparation of the existing per-tick consensus record.
//! No event IDs, event signatures, or second World are created here.
use super::*;

pub(super) struct Inputs<'a, I> {
    pub(super) tick: u64,
    pub(super) events: I,
    pub(super) scan_events: usize,
    pub(super) state_root: &'a str,
}
pub(super) struct PaidConsensus {
    value: TickConsensusRecord,
    fee: MemoryReservation,
}
impl PaidConsensus {
    // Only callers that have admitted both destination capacities may move it.
    pub(super) fn replace_at(
        self,
        values: &mut [TickConsensusRecord],
        fees: &mut [Option<MemoryReservation>],
        index: usize,
    ) {
        let old = std::mem::replace(&mut values[index], self.value);
        let old_fee = std::mem::replace(&mut fees[index], Some(self.fee));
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
        let context = world.prepare_event_tick_context(&mut charge)?;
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
