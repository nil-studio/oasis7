//! One provisional effect event prefix; no World or durable permission escapes.
use super::World;
use crate::{CausedBy, TickConsensusRecord, WorldError, WorldEvent, WorldEventBody};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

#[path = "effect_event_stage_memory.rs"]
mod memory;

#[derive(Debug)]
pub(super) enum StageError {
    Invalid(&'static str),
    Memory(MemoryLimitExceeded),
    Control(ControlPageError),
    World(WorldError),
    PaidWorld {
        error: WorldError,
        _fee: MemoryReservation,
    },
    Signer(crate::signer::ReceiptAdmissionError),
}
impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Memory(error) => std::fmt::Display::fmt(error, f),
            Self::Control(error) => std::fmt::Display::fmt(error, f),
            Self::World(error) | Self::PaidWorld { error, .. } => write!(f, "{error:?}"),
            Self::Signer(error) => std::fmt::Display::fmt(error, f),
        }
    }
}
impl From<MemoryLimitExceeded> for StageError {
    fn from(e: MemoryLimitExceeded) -> Self {
        Self::Memory(e)
    }
}
impl From<ControlPageError> for StageError {
    fn from(e: ControlPageError) -> Self {
        Self::Control(e)
    }
}
impl From<WorldError> for StageError {
    fn from(e: WorldError) -> Self {
        Self::World(e)
    }
}
impl From<crate::signer::ReceiptAdmissionError> for StageError {
    fn from(e: crate::signer::ReceiptAdmissionError) -> Self {
        Self::Signer(e)
    }
}
type StageResult<T> = Result<T, StageError>;
fn add(a: usize, b: usize) -> StageResult<usize> {
    a.checked_add(b)
        .ok_or(StageError::Invalid("stage size overflow"))
}
fn mul(a: usize, b: usize) -> StageResult<usize> {
    a.checked_mul(b)
        .ok_or(StageError::Invalid("stage size overflow"))
}
fn sum(values: &[usize]) -> StageResult<usize> {
    values.iter().try_fold(0, |a, b| add(a, *b))
}
struct Admission<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
}
impl<C: FnMut() -> bool> Admission<'_, '_, C> {
    fn charge_depth(&mut self, visits: u64, bytes: u64, depth: usize) -> StageResult<()> {
        Ok(self.ctx.charge_work_at_depth(visits, bytes, depth)?)
    }
    fn charge(&mut self, visits: u64, bytes: u64) -> StageResult<()> {
        Ok(self.ctx.charge_work(visits, bytes)?)
    }
}
struct PaidEvent {
    value: Option<WorldEvent>,
    fee: Option<MemoryReservation>,
}
impl PaidEvent {
    fn value(&self) -> &WorldEvent {
        self.value.as_ref().expect("stage event")
    }
}

/// Stored next to the sole World, which must be dropped before this ledger.
/// Empty slots denote existing Hot allocations, not new uncharged Cold data.
#[derive(Default)]
pub(super) struct EventStageAllocations {
    journal: Vec<Option<MemoryReservation>>,
    consensus: Vec<Option<MemoryReservation>>,
    journal_capacity: Option<MemoryReservation>,
    consensus_capacity: Option<MemoryReservation>,
    tracking_capacity: Option<MemoryReservation>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct Base {
    identity: usize,
    tick: u64,
    next: u64,
    era: u64,
    journal: usize,
    last: Option<u64>,
    consensus: usize,
    maximum: usize,
}
impl Base {
    fn of(world: &World) -> Self {
        Self {
            identity: std::ptr::from_ref(world) as usize,
            tick: world.state.time,
            next: world.next_event_id,
            era: world.next_event_id_era,
            journal: world.journal.events.len(),
            last: world.journal.events.last().map(|e| e.id),
            consensus: world.tick_consensus_records.len(),
            maximum: world.runtime_memory_limits.max_journal_events.max(1),
        }
    }
}
pub(super) struct IntentParts<'a> {
    pub(super) birth_era: Option<u64>,
    pub(super) intent_id: &'a str,
    pub(super) kind: &'a str,
    pub(super) params: &'a serde_json::Value,
    pub(super) cap_ref: &'a str,
    pub(super) origin: &'a crate::EffectOrigin,
}
enum BorrowedBody<'a> {
    Existing(&'a WorldEventBody),
    Queued(&'a crate::EffectIntent),
    Policy(&'a crate::PolicyDecisionRecord),
}
impl BorrowedBody<'_> {
    fn allocation<C: FnMut() -> bool>(
        &self,
        cause: &Option<CausedBy>,
        work: &mut Admission<'_, '_, C>,
    ) -> StageResult<usize> {
        match self {
            Self::Existing(body) => memory::event(body, cause, work),
            Self::Queued(intent) => memory::queued(intent, work),
            Self::Policy(record) => memory::policy(record, work),
        }
    }
    fn clone_body(&self) -> WorldEventBody {
        match self {
            Self::Existing(body) => (*body).clone(),
            Self::Queued(intent) => WorldEventBody::EffectQueued((*intent).clone()),
            Self::Policy(record) => WorldEventBody::PolicyDecisionRecorded((*record).clone()),
        }
    }
}
pub(super) struct EffectEventStage {
    events: Vec<PaidEvent>,
    base: Base,
    next: u64,
    era: u64,
    maximum_events: usize,
    failed: bool,
    memory: MemoryBudget,
    _capacity: MemoryReservation,
}
pub(super) struct ReadyEffectEventStage {
    stage: EffectEventStage,
    candidate: TickConsensusRecord,
    candidate_fee: MemoryReservation,
    journal: Vec<WorldEvent>,
    journal_fees: Vec<Option<MemoryReservation>>,
    consensus: Vec<TickConsensusRecord>,
    consensus_fees: Vec<Option<MemoryReservation>>,
    journal_capacity: MemoryReservation,
    consensus_capacity: MemoryReservation,
    tracking_capacity: MemoryReservation,
    replace_consensus: Option<usize>,
    journal_len: usize,
}
impl EffectEventStage {
    /// Concrete event children share the pinned JSON clone model and work.
    /// `depth` is the actual field position in that typed event schema.
    pub(in crate::world) fn json_clone_allocation<C: FnMut() -> bool>(
        value: &serde_json::Value,
        depth: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<usize> {
        ctx.qualify_owned_control_allocations()?;
        memory::json(value, depth, &mut Admission { ctx })
    }
    pub(super) fn clone_intent_parts<C: FnMut() -> bool>(
        parts: IntentParts<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<ReservedValue<crate::EffectIntent>> {
        ctx.qualify_owned_control_allocations()?;
        let children = memory::intent_parts(&parts, 1, &mut Admission { ctx })?;
        let fee = ctx.memory_budget().reserve(
            add(children, size_of::<crate::EffectIntent>())?,
            MemoryClass::Ordinary,
        )?;
        let value = crate::EffectIntent {
            birth_era: parts.birth_era,
            intent_id: parts.intent_id.to_owned(),
            kind: parts.kind.to_owned(),
            params: parts.params.clone(),
            cap_ref: parts.cap_ref.to_owned(),
            origin: parts.origin.clone(),
        };
        Ok(fee.retain(value))
    }
    pub(super) fn validate_profile(world: &World) -> StageResult<()> {
        if world.formal_history_reader.is_some()
            || world.formal_archived_tick_consensus_count != 0
            || world.bft_governance_parent.is_some()
            || world.formal_execution_tick.is_some()
        {
            return Err(StageError::Invalid(
                "legacy Formal/BFT profile requires its Hot interface",
            ));
        }
        Ok(())
    }
    pub(super) fn new<C: FnMut() -> bool>(
        world: &World,
        ctx: &mut ControlPageContext<'_, C>,
        maximum_events: usize,
    ) -> StageResult<Self> {
        if maximum_events > 256 {
            Self::validate_profile(world)?;
            ctx.qualify_owned_control_allocations()?;
            return Err(StageError::Invalid("effect event batch bound"));
        }
        Self::new_command(world, ctx, maximum_events)
    }
    /// A whole command reserves for its actual checked output count, never
    /// the manifest's possibly unbounded declared maximum. The separate
    /// bounded request API above retains its existing 256-event contract.
    pub(in crate::world) fn new_command<C: FnMut() -> bool>(
        world: &World,
        ctx: &mut ControlPageContext<'_, C>,
        maximum_events: usize,
    ) -> StageResult<Self> {
        Self::validate_profile(world)?;
        ctx.qualify_owned_control_allocations()?;
        if maximum_events == 0 {
            return Err(StageError::Invalid("effect event batch bound"));
        }
        ctx.charge_work(1, 0)?;
        let fee = ctx.memory_budget().reserve(
            mul(maximum_events, size_of::<PaidEvent>())?,
            MemoryClass::Ordinary,
        )?;
        let base = Base::of(world);
        Ok(Self {
            events: Vec::with_capacity(maximum_events),
            next: base.next,
            era: base.era,
            maximum_events,
            failed: false,
            base,
            memory: ctx.memory_budget().clone(),
            _capacity: fee,
        })
    }
    fn check(&self, world: &World, memory: &MemoryBudget) -> StageResult<()> {
        if self.failed {
            return Err(StageError::Invalid("failed effect event stage"));
        }
        if self.base != Base::of(world) || !self.memory.same_pool(memory) {
            return Err(StageError::Invalid("effect event stage base/pool"));
        }
        Ok(())
    }
    pub(super) fn events(&self) -> impl Iterator<Item = &WorldEvent> + Clone {
        self.events.iter().map(PaidEvent::value)
    }
    /// The journal is trimmed after every append, including before receipt
    /// signing. Borrowing the final suffix is exactly that sequential rule.
    fn prefix<'a>(&'a self, world: &'a World) -> impl Iterator<Item = &'a WorldEvent> + Clone {
        let overflow = self
            .base
            .journal
            .saturating_add(self.events.len())
            .saturating_sub(self.base.maximum);
        world
            .journal
            .events
            .iter()
            .chain(self.events())
            .skip(overflow)
    }
    pub(super) fn push<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        body: &WorldEventBody,
        cause: &Option<CausedBy>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<u64> {
        self.push_borrowed(world, BorrowedBody::Existing(body), cause, ctx)
    }
    pub(super) fn push_queued<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        intent: &crate::EffectIntent,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<u64> {
        self.push_borrowed(world, BorrowedBody::Queued(intent), &None, ctx)
    }
    pub(super) fn push_policy<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        record: &crate::PolicyDecisionRecord,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<u64> {
        self.push_borrowed(world, BorrowedBody::Policy(record), &None, ctx)
    }
    fn push_borrowed<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        body: BorrowedBody<'_>,
        cause: &Option<CausedBy>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<u64> {
        let checked = self.check(world, ctx.memory_budget());
        self.failed = true;
        checked?;
        if self.events.len() == self.maximum_events {
            return Err(StageError::Invalid("effect event batch full"));
        }
        if matches!(
            body,
            BorrowedBody::Existing(WorldEventBody::ReceiptAppended(_))
        ) {
            return Err(StageError::Invalid(
                "receipt requires the exact signed prefix",
            ));
        }
        let bytes = body.allocation(cause, &mut Admission { ctx })?;
        let fee = self.memory.reserve(bytes, MemoryClass::Ordinary)?;
        let (id, next, era) = World::preview_next_event_id(self.next, self.era);
        let event = WorldEvent {
            id,
            time: self.base.tick,
            caused_by: cause.clone(),
            body: body.clone_body(),
        };
        self.events.push(PaidEvent {
            value: Some(event),
            fee: Some(fee),
        });
        self.next = next;
        self.era = era;
        self.failed = false;
        Ok(id)
    }
    pub(super) fn push_receipt<C: FnMut() -> bool>(
        &mut self,
        world: &World,
        receipt: &crate::EffectReceipt,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<u64> {
        let checked = self.check(world, ctx.memory_budget());
        self.failed = true;
        checked?;
        if self.events.len() == self.maximum_events {
            return Err(StageError::Invalid("effect event batch full"));
        }
        let children = memory::receipt(receipt, &mut Admission { ctx })?;
        ctx.charge_work(1, children as u64)?;
        let identity_len = add(
            receipt.intent_id.len(),
            receipt.birth_era.map_or(0, |era| {
                "effect:v2:".len() + 1 + era.checked_ilog10().map_or(1, |v| v as usize + 1)
            }),
        )?;
        let mut fee = self.memory.reserve(
            sum(&[size_of::<WorldEvent>(), children, identity_len])?,
            MemoryClass::Ordinary,
        )?;
        let mut receipt = receipt.clone();
        let _prefix = self.memory.reserve(4 * 64, MemoryClass::Ordinary)?;
        let total = add(self.base.journal, self.events.len())?;
        ctx.charge_work(total as u64, 0)?;
        let height = (self.prefix(world).count() as u64)
            .checked_add(1)
            .ok_or(StageError::Invalid("receipt height overflow"))?;
        let root = match world.compute_next_receipts_root_for_event_refs(
            &receipt,
            height,
            self.prefix(world),
            &mut |v, b| {
                ctx.charge_work(v, b)
                    .map_err(|e| WorldError::ResourceBalanceInvalid {
                        reason: e.to_string(),
                    })
            },
        ) {
            Ok(root) => root,
            Err(error) => return Err(StageError::PaidWorld { error, _fee: fee }),
        };
        if let Some(signer) = &world.receipt_signer {
            let mut signature_fee = signer.admit_receipt_operation(
                &receipt,
                height,
                &root,
                &world.state.node_identity_bindings,
                ctx,
            )?;
            fee.merge(&mut signature_fee).map_err(StageError::Invalid)?;
            if let Some(signature) = &receipt.signature {
                if let Err(error) = signer.verify_with_work(
                    &receipt,
                    signature,
                    &world.state.node_identity_bindings,
                    height,
                    &root,
                    &mut |v, b| {
                        ctx.charge_work(v, b)
                            .map_err(|e| WorldError::ResourceBalanceInvalid {
                                reason: e.to_string(),
                            })
                    },
                ) {
                    return Err(StageError::PaidWorld { error, _fee: fee });
                }
            } else {
                receipt.signature = Some(
                    match signer.sign_with_work(&receipt, height, &root, &mut |v, b| {
                        ctx.charge_work(v, b)
                            .map_err(|e| WorldError::ResourceBalanceInvalid {
                                reason: e.to_string(),
                            })
                    }) {
                        Ok(value) => value,
                        Err(error) => return Err(StageError::PaidWorld { error, _fee: fee }),
                    },
                );
            }
        }
        let (id, next, era) = World::preview_next_event_id(self.next, self.era);
        let cause = Some(CausedBy::Effect {
            intent_id: receipt.identity_key(),
        });
        self.events.push(PaidEvent {
            value: Some(WorldEvent {
                id,
                time: self.base.tick,
                caused_by: cause,
                body: WorldEventBody::ReceiptAppended(receipt),
            }),
            fee: Some(fee),
        });
        self.next = next;
        self.era = era;
        self.failed = false;
        Ok(id)
    }
    pub(super) fn finish<C: FnMut() -> bool>(
        self,
        world: &World,
        previous: &EventStageAllocations,
        state_root: String,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<ReadyEffectEventStage> {
        self.check(world, ctx.memory_budget())?;
        if self.events.is_empty() {
            return Err(StageError::Invalid("empty event stage"));
        }
        if (!previous.journal.is_empty() && previous.journal.len() != self.base.journal)
            || (!previous.consensus.is_empty() && previous.consensus.len() != self.base.consensus)
        {
            return Err(StageError::Invalid("effect event allocation ledger"));
        }
        let total = add(self.base.journal, self.events.len())?;
        ctx.charge_work(total as u64, 0)?;
        let count = self
            .prefix(world)
            .filter(|e| e.time == self.base.tick)
            .count();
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
        let mut candidate_fee = self.memory.reserve(bytes, MemoryClass::Ordinary)?;
        let candidate_result = (|| {
            world.charge_event_source_lookup(
                &world.tick_consensus_authority_source,
                &mut |v, b| {
                    ctx.charge_work(v, b)
                        .map_err(|e| WorldError::ResourceBalanceInvalid {
                            reason: e.to_string(),
                        })
                },
            )?;
            let source = world.validate_tick_consensus_source_node(
                world.tick_consensus_authority_source.as_str(),
            )?;
            let extra_bytes = world.event_tick_text_allocation_bytes(&mut |v, b| {
                ctx.charge_work(v, b)
                    .map_err(|e| WorldError::ResourceBalanceInvalid {
                        reason: e.to_string(),
                    })
            })?;
            let mut extra = self
                .memory
                .reserve(extra_bytes, MemoryClass::Ordinary)
                .map_err(|e| WorldError::ResourceBalanceInvalid {
                    reason: e.to_string(),
                })?;
            candidate_fee
                .merge(&mut extra)
                .map_err(|_| WorldError::SignatureKeyInvalid)?;
            let context = world.prepare_event_tick_context(&mut |v, b| {
                ctx.charge_work(v, b)
                    .map_err(|e| WorldError::ResourceBalanceInvalid {
                        reason: e.to_string(),
                    })
            })?;
            let candidate = world.build_tick_consensus_record_from_event_refs(
                super::tick_consensus::EventTickBlockInputs {
                    tick: self.base.tick,
                    source_node_id: &source,
                    submission_role: crate::TickConsensusSubmissionRole::Authority,
                    committed_context: None,
                    state_root,
                },
                self.prefix(world).filter(|e| e.time == self.base.tick),
                Some(&context),
                &mut |v, b| {
                    ctx.charge_work(v, b)
                        .map_err(|e| WorldError::ResourceBalanceInvalid {
                            reason: e.to_string(),
                        })
                },
            )?;
            world.validate_tick_consensus_candidate_for_event_refs(
                &candidate,
                self.prefix(world).filter(|e| e.time == self.base.tick),
                &candidate.block.header.state_root,
                Some(&context),
                &mut |v, b| {
                    ctx.charge_work(v, b)
                        .map_err(|e| WorldError::ResourceBalanceInvalid {
                            reason: e.to_string(),
                        })
                },
            )?;
            Ok::<_, WorldError>(candidate)
        })();
        let candidate = match candidate_result {
            Ok(candidate) => candidate,
            Err(error) => {
                return Err(StageError::PaidWorld {
                    error,
                    _fee: candidate_fee,
                });
            }
        };
        let journal_len = self
            .base
            .journal
            .saturating_add(self.events.len())
            .min(self.base.maximum);
        ctx.charge_work(self.base.consensus as u64, 0)?;
        let replace = world
            .tick_consensus_records
            .iter()
            .position(|r| r.block.header.tick == self.base.tick);
        let consensus_len = add(self.base.consensus, usize::from(replace.is_none()))?;
        let journal_capacity = self.memory.reserve(
            mul(journal_len, size_of::<WorldEvent>())?,
            MemoryClass::Ordinary,
        )?;
        let consensus_capacity = self.memory.reserve(
            mul(consensus_len, size_of::<TickConsensusRecord>())?,
            MemoryClass::Ordinary,
        )?;
        let tracking_capacity = self.memory.reserve(
            mul(
                add(journal_len, consensus_len)?,
                size_of::<Option<MemoryReservation>>(),
            )?,
            MemoryClass::Ordinary,
        )?;
        Ok(ReadyEffectEventStage {
            stage: self,
            candidate,
            candidate_fee,
            journal: Vec::with_capacity(journal_len),
            journal_fees: Vec::with_capacity(journal_len),
            consensus: Vec::with_capacity(consensus_len),
            consensus_fees: Vec::with_capacity(consensus_len),
            journal_capacity,
            consensus_capacity,
            tracking_capacity,
            replace_consensus: replace,
            journal_len,
        })
    }
}
impl ReadyEffectEventStage {
    pub(super) fn events(&self) -> impl Iterator<Item = &WorldEvent> + Clone {
        self.stage.events()
    }
    /// Called only by the exclusive owner after its exact source guard and real
    /// durable commit. All destination capacities were allocated in finish.
    pub(super) fn install(mut self, world: &mut World, fees: &mut EventStageAllocations) {
        let overflow = self.stage.base.journal + self.stage.events.len() - self.journal_len;
        let mut old_fees = std::mem::take(&mut fees.journal).into_iter();
        for (i, value) in std::mem::take(&mut world.journal.events)
            .into_iter()
            .enumerate()
        {
            let fee = old_fees.next().flatten();
            if i < overflow {
                drop(value);
                drop(fee);
            } else {
                self.journal.push(value);
                self.journal_fees.push(fee);
            }
        }
        for (i, mut value) in self.stage.events.drain(..).enumerate() {
            if self.stage.base.journal + i < overflow {
                drop(value);
            } else {
                self.journal.push(value.value.take().expect("stage event"));
                self.journal_fees.push(value.fee.take());
            }
        }
        drop(old_fees);
        world.journal.events = self.journal;
        world.next_event_id = self.stage.next;
        world.next_event_id_era = self.stage.era;
        world.runtime_backpressure_stats.journal_events_evicted = world
            .runtime_backpressure_stats
            .journal_events_evicted
            .saturating_add(overflow as u64);
        let mut previous = std::mem::take(&mut fees.consensus).into_iter();
        let mut candidate = Some((self.candidate, self.candidate_fee));
        for (i, value) in std::mem::take(&mut world.tick_consensus_records)
            .into_iter()
            .enumerate()
        {
            let fee = previous.next().flatten();
            if self.replace_consensus == Some(i) {
                drop(value);
                drop(fee);
                let (value, fee) = candidate.take().expect("prepared TC");
                self.consensus.push(value);
                self.consensus_fees.push(Some(fee));
            } else {
                self.consensus.push(value);
                self.consensus_fees.push(fee);
            }
        }
        if let Some((value, fee)) = candidate {
            self.consensus.push(value);
            self.consensus_fees.push(Some(fee));
        }
        drop(previous);
        world.tick_consensus_records = self.consensus;
        fees.journal = self.journal_fees;
        fees.consensus = self.consensus_fees;
        fees.journal_capacity = Some(self.journal_capacity);
        fees.consensus_capacity = Some(self.consensus_capacity);
        fees.tracking_capacity = Some(self.tracking_capacity);
    }
}

#[cfg(test)]
#[path = "effect_event_stage_tests.rs"]
mod tests;
