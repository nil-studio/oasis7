//! Journal/TC allocation adoption for the consuming private recovery candidate.
//! This does not validate a tail, install a RootSet, or authorize serving it.
use super::*;
use oasis7_world_state::control_page_cbor::OwnedWorldEvent;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effect_event_replay_tests.rs"]
mod tests;

pub(in crate::world) struct ReplayJournal {
    identity: usize,
    total: usize,
    memory: MemoryBudget,
}
#[derive(Clone, Copy)]
pub(in crate::world) struct OriginalLimits {
    pub(in crate::world) encoded: usize,
    pub(in crate::world) owned: usize,
}
struct AdoptedEvent {
    value: OwnedWorldEvent,
    row: MemoryReservation,
}
struct Adoptions {
    journal: Vec<Option<AdoptedEvent>>,
    consensus: Vec<Option<consensus::PaidConsensus>>,
    _fee: MemoryReservation,
}
impl Adoptions {
    fn prepare<C: FnMut() -> bool>(
        world: &World,
        ledger: &EventStageAllocations,
        limits: OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        ctx.qualify_owned_control_allocations()?;
        let bytes = add(
            mul(
                world.journal.events.len(),
                size_of::<Option<AdoptedEvent>>(),
            )?,
            mul(
                world.tick_consensus_records.len(),
                size_of::<Option<consensus::PaidConsensus>>(),
            )?,
        )?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        let mut result = Self {
            journal: Vec::with_capacity(world.journal.events.len()),
            consensus: Vec::with_capacity(world.tick_consensus_records.len()),
            _fee: fee,
        };
        if result.journal.capacity() != world.journal.events.len()
            || result.consensus.capacity() != world.tick_consensus_records.len()
        {
            return Err(StageError::Invalid("replay adoption capacity"));
        }
        for (index, value) in world.journal.events.iter().enumerate() {
            ctx.charge_work(1, 0)?;
            let paid = if ledger.journal.get(index).is_some_and(Option::is_some) {
                None
            } else {
                let encoded = ctx.canonical_bytes(value, limits.encoded)?;
                let value = ctx.decode_world_event_original_at_depth(&encoded, limits.owned, 1)?;
                let row = ctx.memory_budget().reserve(0, MemoryClass::Ordinary)?;
                Some(AdoptedEvent { value, row })
            };
            result.journal.push(paid);
        }
        for (index, value) in world.tick_consensus_records.iter().enumerate() {
            ctx.charge_work(1, 0)?;
            let paid = if ledger.consensus.get(index).is_some_and(Option::is_some) {
                None
            } else {
                Some(consensus::PaidConsensus::clone_existing(value, ctx)?)
            };
            result.consensus.push(paid);
        }
        Ok(result)
    }
}
struct Destinations {
    journal: Vec<WorldEvent>,
    journal_fees: Vec<Option<MemoryReservation>>,
    consensus: Vec<TickConsensusRecord>,
    consensus_fees: Vec<Option<MemoryReservation>>,
    journal_capacity: MemoryReservation,
    consensus_capacity: MemoryReservation,
    tracking_capacity: MemoryReservation,
}
impl Destinations {
    fn new<C: FnMut() -> bool>(
        journal: usize,
        consensus: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        ctx.qualify_owned_control_allocations()?;
        let memory = ctx.memory_budget();
        let journal_capacity = memory.reserve(
            mul(journal, size_of::<WorldEvent>())?,
            MemoryClass::Ordinary,
        )?;
        let consensus_capacity = memory.reserve(
            mul(consensus, size_of::<TickConsensusRecord>())?,
            MemoryClass::Ordinary,
        )?;
        let tracking_capacity = memory.reserve(
            mul(
                add(journal, consensus)?,
                size_of::<Option<MemoryReservation>>(),
            )?,
            MemoryClass::Ordinary,
        )?;
        let result = Self {
            journal: Vec::with_capacity(journal),
            journal_fees: Vec::with_capacity(journal),
            consensus: Vec::with_capacity(consensus),
            consensus_fees: Vec::with_capacity(consensus),
            journal_capacity,
            consensus_capacity,
            tracking_capacity,
        };
        if result.journal.capacity() != journal
            || result.journal_fees.capacity() != journal
            || result.consensus.capacity() != consensus
            || result.consensus_fees.capacity() != consensus
        {
            return Err(StageError::Invalid("replay destination capacity"));
        }
        Ok(result)
    }
    /// All fallible work/admission precedes the first move. Every old buffer
    /// and removed value dies before the corresponding old reservation.
    fn install(
        self,
        world: &mut World,
        ledger: &mut EventStageAllocations,
        skip: usize,
        adoptions: Option<Adoptions>,
    ) {
        let mut target = self;
        let (mut journal_adoptions, mut consensus_adoptions, plan_fee) = match adoptions {
            Some(Adoptions {
                journal,
                consensus,
                _fee,
            }) => (journal.into_iter(), consensus.into_iter(), Some(_fee)),
            None => (Vec::new().into_iter(), Vec::new().into_iter(), None),
        };
        let mut row_fees = std::mem::take(&mut ledger.journal).into_iter();
        for (index, value) in std::mem::take(&mut world.journal.events)
            .into_iter()
            .enumerate()
        {
            let fee = row_fees.next().flatten();
            if index < skip {
                drop(value);
                drop(fee);
            } else if let Some(AdoptedEvent {
                value: paid,
                mut row,
            }) = journal_adoptions.next().flatten()
            {
                // Every destination slot and the zero same-pool row holder
                // were admitted before the first old value was moved.
                paid.append_into(&mut target.journal, &mut row)
                    .expect("admitted replay row capacity and pool");
                target.journal_fees.push(Some(row));
                drop(value);
                drop(fee);
            } else {
                target.journal.push(value);
                target.journal_fees.push(fee);
            }
        }
        drop(row_fees);
        let mut row_fees = std::mem::take(&mut ledger.consensus).into_iter();
        for value in std::mem::take(&mut world.tick_consensus_records) {
            let fee = row_fees.next().flatten();
            if let Some(paid) = consensus_adoptions.next().flatten() {
                paid.append_into(&mut target.consensus, &mut target.consensus_fees);
                drop(value);
                drop(fee);
            } else {
                target.consensus.push(value);
                target.consensus_fees.push(fee);
            }
        }
        drop(row_fees);
        drop(journal_adoptions);
        drop(consensus_adoptions);
        drop(plan_fee);
        world.journal.events = target.journal;
        world.tick_consensus_records = target.consensus;
        ledger.journal = target.journal_fees;
        ledger.consensus = target.consensus_fees;
        ledger.journal_capacity = Some(target.journal_capacity);
        ledger.consensus_capacity = Some(target.consensus_capacity);
        ledger.tracking_capacity = Some(target.tracking_capacity);
    }
}
fn check_ledger<C: FnMut() -> bool>(
    world: &World,
    ledger: &EventStageAllocations,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<()> {
    ctx.charge_work(add(ledger.journal.len(), ledger.consensus.len())? as u64, 0)?;
    if (!ledger.journal.is_empty() && ledger.journal.len() != world.journal.events.len())
        || (!ledger.consensus.is_empty()
            && ledger.consensus.len() != world.tick_consensus_records.len())
    {
        return Err(StageError::Invalid("replay row ledger"));
    }
    for fee in ledger
        .journal
        .iter()
        .chain(&ledger.consensus)
        .flatten()
        .chain(ledger.journal_capacity.iter())
        .chain(ledger.consensus_capacity.iter())
        .chain(ledger.tracking_capacity.iter())
    {
        if !fee.uses_budget(ctx.memory_budget()) {
            return Err(StageError::Invalid("replay ledger pool"));
        }
    }
    Ok(())
}
impl ReplayJournal {
    /// The caller has already checked its retained prefix. Only the candidate
    /// is mutated; on later failure the sole candidate is destroyed, not returned.
    pub(in crate::world) fn begin<C: FnMut() -> bool>(
        world: &mut World,
        ledger: &mut EventStageAllocations,
        memory: &MemoryBudget,
        total: usize,
        limits: OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<Self> {
        ctx.contribute(|ctx| {
            EffectEventStage::validate_profile(world)?;
            if !memory.same_pool(ctx.memory_budget()) {
                return Err(StageError::Invalid("replay context pool"));
            }
            check_ledger(world, ledger, ctx)?;
            let tail = total
                .checked_sub(world.journal.events.len())
                .ok_or(StageError::Invalid("replay prefix length"))?;
            let consensus = add(world.tick_consensus_records.len(), tail)?;
            let adoptions = Adoptions::prepare(world, ledger, limits, ctx)?;
            let destinations = Destinations::new(total, consensus, ctx)?;
            ctx.charge_work(
                add(
                    world.journal.events.len(),
                    world.tick_consensus_records.len(),
                )? as u64,
                0,
            )?;
            destinations.install(world, ledger, 0, Some(adoptions));
            Ok(Self {
                identity: std::ptr::from_ref(world) as usize,
                total,
                memory: memory.clone(),
            })
        })
    }
    fn check<C: FnMut() -> bool>(
        &self,
        world: &World,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<()> {
        ctx.charge_work(1, 0)?;
        if self.identity != std::ptr::from_ref(world) as usize
            || !self.memory.same_pool(ctx.memory_budget())
        {
            return Err(StageError::Invalid("replay candidate identity"));
        }
        Ok(())
    }
    pub(in crate::world) fn append<C: FnMut() -> bool>(
        &self,
        world: &mut World,
        ledger: &mut EventStageAllocations,
        event: OwnedWorldEvent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<()> {
        ctx.contribute(|ctx| {
            self.check(world, ctx)?;
            if world.journal.events.len() >= self.total
                || ledger.journal.len() != world.journal.events.len()
                || ledger.journal.len() == ledger.journal.capacity()
            {
                return Err(StageError::Invalid("replay journal admission"));
            }
            let mut row = self.memory.reserve(0, MemoryClass::Ordinary)?;
            event.append_into(&mut world.journal.events, &mut row)?;
            ledger.journal.push(Some(row));
            Ok(())
        })
    }
    pub(in crate::world) fn record_tick<C: FnMut() -> bool>(
        &self,
        world: &mut World,
        ledger: &mut EventStageAllocations,
        tick: u64,
        state_root: &str,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<()> {
        ctx.contribute(|ctx| {
            self.check(world, ctx)?;
            if ledger.consensus.len() != world.tick_consensus_records.len() {
                return Err(StageError::Invalid("replay consensus ledger"));
            }
            ctx.charge_work(world.tick_consensus_records.len() as u64, 0)?;
            let replace = world
                .tick_consensus_records
                .iter()
                .position(|r| r.block.header.tick == tick);
            if replace.is_none()
                && (world.tick_consensus_records.len() == world.tick_consensus_records.capacity()
                    || ledger.consensus.len() == ledger.consensus.capacity())
            {
                return Err(StageError::Invalid("replay consensus admission"));
            }
            let candidate = super::consensus::prepare(
                world,
                super::consensus::Inputs {
                    tick,
                    context_tick: world.state.time,
                    events: world
                        .journal
                        .events
                        .iter()
                        .filter(|event| event.time == tick),
                    scan_events: world.journal.events.len(),
                    state_root,
                },
                &self.memory,
                ctx,
            )?;
            if let Some(index) = replace {
                candidate.replace_at(
                    &mut world.tick_consensus_records,
                    &mut ledger.consensus,
                    index,
                );
            } else {
                candidate.append_into(&mut world.tick_consensus_records, &mut ledger.consensus);
            }
            Ok(())
        })
    }

    /// The old Hot limit trims only after the complete tail/history checks.
    /// Compact both fixed vectors here, avoiding a retained full-tail backing.
    pub(in crate::world) fn finish<C: FnMut() -> bool>(
        self,
        world: &mut World,
        ledger: &mut EventStageAllocations,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<()> {
        ctx.contribute(|ctx| {
            self.check(world, ctx)?;
            if world.journal.events.len() != self.total {
                return Err(StageError::Invalid("incomplete replay journal"));
            }
            check_ledger(world, ledger, ctx)?;
            let keep = self
                .total
                .min(world.runtime_memory_limits.max_journal_events.max(1));
            let skip = self.total - keep;
            let destinations = Destinations::new(keep, world.tick_consensus_records.len(), ctx)?;
            ctx.charge_work(
                add(self.total, world.tick_consensus_records.len())? as u64,
                0,
            )?;
            destinations.install(world, ledger, skip, None);
            world.runtime_backpressure_stats.journal_events_evicted = world
                .runtime_backpressure_stats
                .journal_events_evicted
                .saturating_add(skip as u64);
            Ok(())
        })
    }
}
