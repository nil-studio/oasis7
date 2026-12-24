//! One provisional effect event prefix; no World or durable permission escapes.
use super::World;
use crate::{CausedBy, TickConsensusRecord, WorldError, WorldEvent, WorldEventBody};
use oasis7_proto::memory_budget::{
    MemoryBudget, MemoryClass, MemoryLimitExceeded, MemoryReservation, ReservedValue,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::mem::size_of;

#[path = "effect_event_consensus.rs"]
mod consensus;
pub(in crate::world) use consensus::prepare_ordinary_tick_prefix;
#[path = "effect_event_stage_owned.rs"]
mod owned;
pub(in crate::world) use owned::StageOwnedEvents;
#[path = "effect_event_stage_memory.rs"]
mod memory;
#[path = "effect_event_replay.rs"]
pub(super) mod replay;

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
    Worker(crate::world::capability_authorization_command_stage::PaidCommandWorkerFailure),
}
impl std::fmt::Display for StageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Memory(error) => std::fmt::Display::fmt(error, f),
            Self::Control(error) => std::fmt::Display::fmt(error, f),
            Self::World(error) | Self::PaidWorld { error, .. } => write!(f, "{error:?}"),
            Self::Signer(error) => std::fmt::Display::fmt(error, f),
            Self::Worker(error) => write!(f, "{error:?}"),
        }
    }
}

pub(crate) fn paid_world_error(
    error: WorldError,
    fee: MemoryReservation,
) -> super::paged_actions::PagedActionError {
    StageError::PaidWorld { error, _fee: fee }.into()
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
/// A signed receipt and its cause stay attached to their actual payer until
/// one of the two real event stages takes both values and the reservation.
pub(super) struct PaidSignedReceipt {
    receipt: Option<crate::EffectReceipt>,
    cause: Option<CausedBy>,
    fee: Option<MemoryReservation>,
}
impl PaidSignedReceipt {
    fn into_event(mut self, id: u64, tick: u64) -> PaidEvent {
        PaidEvent {
            value: Some(WorldEvent {
                id,
                time: tick,
                caused_by: self.cause.take(),
                body: WorldEventBody::ReceiptAppended(
                    self.receipt.take().expect("paid signed receipt"),
                ),
            }),
            fee: self.fee.take(),
        }
    }
    pub(super) fn append_into(
        mut self,
        stage: &mut super::capability_authorization_command_stage::TrustedCommandStage<'_>,
    ) -> Result<u64, WorldError> {
        stage
            .merge_indexed_authorization_fee(self.fee.as_mut().expect("paid signed receipt fee"))?;
        stage.append_event_with_cause(
            WorldEventBody::ReceiptAppended(self.receipt.take().expect("paid signed receipt")),
            self.cause.take(),
        )
    }
}

/// The iterator is the caller's actual retained journal prefix after each
/// append's trim. The original signer kernel is reused without a second stage
/// or an independent event allocator.
pub(super) fn prepare_receipt_for_prefix<'a, C, I>(
    world: &World,
    receipt: &crate::EffectReceipt,
    prefix: I,
    scan_length: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<PaidSignedReceipt>
where
    C: FnMut() -> bool,
    I: Iterator<Item = &'a WorldEvent> + Clone,
{
    let memory = ctx.memory_budget().clone();
    let children = memory::receipt(receipt, &mut Admission { ctx })?;
    ctx.charge_work(1, children as u64)?;
    let identity_len = add(
        receipt.intent_id.len(),
        receipt.birth_era.map_or(0, |era| {
            "effect:v2:".len() + 1 + era.checked_ilog10().map_or(1, |v| v as usize + 1)
        }),
    )?;
    let mut fee = memory.reserve(
        sum(&[size_of::<WorldEvent>(), children, identity_len])?,
        MemoryClass::Ordinary,
    )?;
    let mut receipt = receipt.clone();
    let _prefix = memory.reserve(4 * 64, MemoryClass::Ordinary)?;
    ctx.charge_work(scan_length as u64, 0)?;
    let height = (prefix.clone().count() as u64)
        .checked_add(1)
        .ok_or(StageError::Invalid("receipt height overflow"))?;
    let root = match receipt_work(ctx, |work| {
        world.compute_next_receipts_root_for_event_refs(&receipt, height, prefix.clone(), work)
    })? {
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
            if let Err(error) = receipt_work(ctx, |work| {
                signer.verify_with_work(
                    &receipt,
                    signature,
                    &world.state.node_identity_bindings,
                    height,
                    &root,
                    work,
                )
            })? {
                return Err(StageError::PaidWorld { error, _fee: fee });
            }
        } else {
            receipt.signature = Some(
                match receipt_work(ctx, |work| {
                    signer.sign_with_work(&receipt, height, &root, work)
                })? {
                    Ok(value) => value,
                    Err(error) => return Err(StageError::PaidWorld { error, _fee: fee }),
                },
            );
        }
    }
    let cause = Some(CausedBy::Effect {
        intent_id: receipt.identity_key(),
    });
    Ok(PaidSignedReceipt {
        receipt: Some(receipt),
        cause,
        fee: Some(fee),
    })
}

// A work/cancellation failure is an internal stop, not a business denial.
// The old kernel still returns its original business Result when work succeeds.
fn receipt_work<C: FnMut() -> bool, T>(
    ctx: &mut ControlPageContext<'_, C>,
    call: impl FnOnce(&mut dyn FnMut(u64, u64) -> Result<(), WorldError>) -> Result<T, WorldError>,
) -> Result<Result<T, WorldError>, ControlPageError> {
    let mut failure = None;
    let result = call(&mut |visits, bytes| {
        if failure.is_some() {
            return Err(WorldError::JournalMismatch);
        }
        match ctx.charge_work(visits, bytes) {
            Ok(()) => Ok(()),
            Err(error) => {
                failure = Some(error);
                Err(WorldError::JournalMismatch)
            }
        }
    });
    match failure {
        Some(error) => Err(error),
        None => Ok(result),
    }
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
pub(in crate::world) struct EffectEventParent {
    identity: usize,
    tick: u64,
    next: u64,
    era: u64,
    journal: usize,
    last: Option<u64>,
    consensus: usize,
    maximum: usize,
}
impl EffectEventParent {
    pub(in crate::world) fn of(world: &World) -> Self {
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
pub(super) struct PaidStageBody {
    body: Option<WorldEventBody>,
    cause: Option<CausedBy>,
    fee: Option<MemoryReservation>,
}
impl PaidStageBody {
    fn into_event(mut self, id: u64, tick: u64) -> PaidEvent {
        PaidEvent {
            value: Some(WorldEvent {
                id,
                time: tick,
                caused_by: self.cause.take(),
                body: self.body.take().expect("paid stage body"),
            }),
            fee: self.fee.take(),
        }
    }
    pub(super) fn append_into(
        mut self,
        stage: &mut super::capability_authorization_command_stage::TrustedCommandStage<'_>,
    ) -> Result<u64, WorldError> {
        stage.merge_indexed_authorization_fee(self.fee.as_mut().expect("paid stage body fee"))?;
        stage.append_event_with_cause(
            self.body.take().expect("paid stage body"),
            self.cause.take(),
        )
    }
}
impl BorrowedBody<'_> {
    fn paid<C: FnMut() -> bool>(
        self,
        cause: &Option<CausedBy>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<PaidStageBody> {
        let bytes = self.allocation(cause, &mut Admission { ctx })?;
        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
        Ok(PaidStageBody {
            body: Some(self.clone_body()),
            cause: cause.clone(),
            fee: Some(fee),
        })
    }
}
pub(super) fn prepare_policy_body<C: FnMut() -> bool>(
    record: &crate::PolicyDecisionRecord,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<PaidStageBody> {
    BorrowedBody::Policy(record).paid(&None, ctx)
}
pub(super) fn prepare_queued_body<C: FnMut() -> bool>(
    intent: &crate::EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<PaidStageBody> {
    BorrowedBody::Queued(intent).paid(&None, ctx)
}
pub(super) fn prepare_closure_body<C: FnMut() -> bool>(
    intent_id: &str,
    audit_id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<PaidStageBody> {
    let bytes = add(mul(intent_id.len(), 3)?, audit_id.len())?;
    ctx.charge_work(4, bytes as u64)?;
    let fee = ctx
        .memory_budget()
        .reserve(add(size_of::<WorldEvent>(), bytes)?, MemoryClass::Ordinary)?;
    Ok(PaidStageBody {
        body: Some(WorldEventBody::CapabilityAuthorization(
            crate::CapabilityAuthorizationEvent::EffectReceiptCommitted {
                intent_id: intent_id.to_owned(),
                authorization_receipt_id: audit_id.to_owned(),
                effect_receipt_id: intent_id.to_owned(),
            },
        )),
        cause: Some(CausedBy::Effect {
            intent_id: intent_id.to_owned(),
        }),
        fee: Some(fee),
    })
}
pub(super) struct EffectEventStage {
    events: Vec<PaidEvent>,
    base: EffectEventParent,
    event_time: u64,
    next: u64,
    era: u64,
    maximum_events: usize,
    failed: bool,
    memory: MemoryBudget,
    _capacity: MemoryReservation,
}
pub(super) struct ReadyEffectEventStage {
    stage: EffectEventStage,
    candidate: consensus::PaidConsensus,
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
fn authorization_event_allocation<C: FnMut() -> bool>(
    event: &crate::CapabilityAuthorizationEvent,
    ctx: &mut ControlPageContext<'_, C>,
) -> StageResult<usize> {
    crate::world::paged_actions::commands::authorization::command_event_allocation(event, ctx)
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
    pub(in crate::world) fn json_retained_allocation<C: FnMut() -> bool>(
        value: &serde_json::Value,
        depth: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> StageResult<usize> {
        ctx.qualify_owned_control_allocations()?;
        memory::json_with_capacity::<true, _>(value, depth, &mut Admission { ctx })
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
        Self::new_command_at(world, world.state.time, ctx, maximum_events)
    }
    fn new_command_at<C: FnMut() -> bool>(
        world: &World,
        event_time: u64,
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
        let base = EffectEventParent::of(world);
        Ok(Self {
            events: Vec::with_capacity(maximum_events),
            next: base.next,
            era: base.era,
            maximum_events,
            failed: false,
            base,
            event_time,
            memory: ctx.memory_budget().clone(),
            _capacity: fee,
        })
    }
    fn check(&self, world: &World, memory: &MemoryBudget) -> StageResult<()> {
        if self.failed {
            return Err(StageError::Invalid("failed effect event stage"));
        }
        if self.base != EffectEventParent::of(world) || !self.memory.same_pool(memory) {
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
        let prepared = body.paid(cause, ctx)?;
        let (id, next, era) = World::preview_next_event_id(self.next, self.era);
        self.events.push(prepared.into_event(id, self.event_time));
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
        let prepared = prepare_receipt_for_prefix(
            world,
            receipt,
            self.prefix(world),
            add(self.base.journal, self.events.len())?,
            ctx,
        )?;
        let (id, next, era) = World::preview_next_event_id(self.next, self.era);
        self.events.push(prepared.into_event(id, self.event_time));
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
        let candidate = consensus::prepare(
            world,
            consensus::Inputs {
                tick: self.event_time,
                context_tick: self.event_time,
                events: self
                    .prefix(world)
                    .filter(|event| event.time == self.event_time),
                scan_events: total,
                state_root: &state_root,
            },
            &self.memory,
            ctx,
        )?;
        let journal_len = self
            .base
            .journal
            .saturating_add(self.events.len())
            .min(self.base.maximum);
        ctx.charge_work(self.base.consensus as u64, 0)?;
        let replace = world
            .tick_consensus_records
            .iter()
            .position(|r| r.block.header.tick == self.event_time);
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
    pub(in crate::world) fn consensus_record(&self) -> &crate::TickConsensusRecord {
        self.candidate.record()
    }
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
        let mut candidate = Some(self.candidate);
        for (i, value) in std::mem::take(&mut world.tick_consensus_records)
            .into_iter()
            .enumerate()
        {
            let fee = previous.next().flatten();
            if self.replace_consensus == Some(i) {
                drop(value);
                drop(fee);
                candidate
                    .take()
                    .expect("prepared TC")
                    .append_into(&mut self.consensus, &mut self.consensus_fees);
            } else {
                self.consensus.push(value);
                self.consensus_fees.push(fee);
            }
        }
        if let Some(candidate) = candidate {
            candidate.append_into(&mut self.consensus, &mut self.consensus_fees);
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

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effect_event_stage_tests.rs"]
mod tests;
