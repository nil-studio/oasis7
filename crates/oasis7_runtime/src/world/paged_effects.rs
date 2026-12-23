//! One Effects contribution frame borrowing the existing sole World owner.
use super::*;
use crate::world::effect_event_stage::{
    EffectEventStage, IntentParts, ReadyEffectEventStage, StageError,
};
use crate::{EffectOrigin, PolicyDecision, PolicyDecisionRecord, WorldError, WorldEvent};
use serde::ser::{Serialize, SerializeSeq, Serializer};
use std::{fmt::Write as _, io::Write, mem::size_of};

#[path = "paged_effects_receipt.rs"]
mod receipt;
pub(in crate::world::paged_actions) use receipt::validate_binding as validate_replayed_receipt_binding;
pub(super) use receipt::{
    PreparedAuditBatch, PreparedAuditData, ReadyAuditBatch, ReceiptAllocations,
};
pub(super) use receipt::{ReadyMixedReceiptChanges, ReceiptFrameState};
use receipt::{ReadyReceiptFrame, ReceiptIo};
#[derive(Debug)]
pub struct PagedEffectFailure(StageError);
#[cfg(test)]
impl PagedEffectFailure {
    pub(in crate::world) fn world_error(&self) -> Option<&WorldError> {
        match &self.0 {
            StageError::World(error) | StageError::PaidWorld { error, .. } => Some(error),
            _ => None,
        }
    }
}
impl std::fmt::Display for PagedEffectFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&self.0, f)
    }
}
impl std::error::Error for PagedEffectFailure {}

pub(super) fn stage_error(error: StageError) -> PagedActionError {
    match error {
        StageError::Worker(error) => PagedActionError::Worker(error),
        error => PagedActionError::Effects(PagedEffectFailure(error)),
    }
}
impl From<StageError> for PagedActionError {
    fn from(error: StageError) -> Self {
        stage_error(error)
    }
}
pub enum PagedEffectRequest<'a> {
    Emit {
        kind: &'a str,
        params: &'a serde_json::Value,
        cap_ref: &'a str,
        origin: &'a EffectOrigin,
    },
    Handoff,
    Receipt(&'a crate::EffectReceipt),
}
#[derive(Debug)]
pub enum PagedEffectOutcome {
    Queued(String),
    PolicyDenied { intent_id: String, reason: String },
    Handoff(Option<Box<ReservedValue<crate::EffectIntent>>>),
    Receipt(u64),
}
pub struct PreparedPagedEffects<'a, R> {
    owner: &'a mut PagedActionWorld<R>,
    guard: PreparedGuard,
    metadata: EffectOwnerMetadata,
    stage: EffectEventStage,
    receipts: Option<ReceiptFrameState>,
    outcomes: Vec<PagedEffectOutcome>,
    fee: MemoryReservation,
}
pub struct ReadyPagedEffectInstall<'a, R> {
    owner: &'a mut PagedActionWorld<R>,
    metadata: EffectOwnerMetadata,
    outcomes: Vec<PagedEffectOutcome>,
    fee: MemoryReservation,
    roots: Arc<ReservedValue<RootSetV1>>,
    stage: Option<ReadyEffectEventStage>,
    receipts: Option<ReadyReceiptFrame>,
}
pub(super) fn paid_world_error<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    bytes: usize,
    make: impl FnOnce() -> WorldError,
) -> Result<PagedActionError, PagedActionError> {
    ctx.charge_work(1, bytes as u64)?;
    let fee = ctx.memory_budget().reserve(
        bytes
            .checked_add(size_of::<WorldError>())
            .ok_or(PagedActionError::Invalid("effect error size"))?,
        MemoryClass::Ordinary,
    )?;
    let error = make();
    Ok(stage_error(StageError::PaidWorld { error, _fee: fee }))
}
pub(super) fn copy_output<C: FnMut() -> bool>(
    value: &str,
    fee: &mut MemoryReservation,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<String, PagedActionError> {
    ctx.charge_work(1, value.len() as u64)?;
    let mut child = ctx
        .memory_budget()
        .reserve(value.len(), MemoryClass::Ordinary)?;
    fee.merge(&mut child).map_err(PagedActionError::Invalid)?;
    Ok(value.to_owned())
}
pub(super) fn policy<C: FnMut() -> bool>(
    world: &World,
    intent: &crate::EffectIntent,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<PolicyDecisionRecord>, PagedActionError> {
    let mut selected = None;
    for rule in &world.policies.rules {
        let bytes = rule
            .when
            .effect_kind
            .as_ref()
            .map_or(0, String::len)
            .checked_add(rule.when.cap_name.as_ref().map_or(0, String::len))
            .and_then(|n| n.checked_add(intent.kind.len()))
            .and_then(|n| n.checked_add(intent.cap_ref.len()))
            .ok_or(PagedActionError::Invalid("policy work size"))?;
        ctx.charge_work(1, bytes as u64)?;
        if rule.when.matches(intent) {
            selected = Some(&rule.decision);
            break;
        }
    }
    let reason = match selected {
        Some(PolicyDecision::Allow) => None,
        Some(PolicyDecision::Deny { reason }) => Some(reason.as_str()),
        None => Some("default_deny"),
    };
    let clone_bytes = intent
        .intent_id
        .len()
        .checked_add(intent.kind.len())
        .and_then(|n| n.checked_add(intent.cap_ref.len()))
        .and_then(|n| n.checked_add(reason.map_or(0, str::len)))
        .ok_or(PagedActionError::Invalid("policy clone size"))?;
    ctx.charge_work_at_depth(4, clone_bytes as u64, if reason.is_some() { 3 } else { 2 })?;
    let bytes = clone_bytes
        .checked_add(size_of::<PolicyDecisionRecord>())
        .ok_or(PagedActionError::Invalid("policy clone size"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let decision = reason.map_or(PolicyDecision::Allow, |reason| PolicyDecision::Deny {
        reason: reason.to_owned(),
    });
    let record = PolicyDecisionRecord::from_intent(intent, decision);
    Ok(fee.retain(record))
}
struct EventRefs<'a>(Option<&'a EffectEventStage>);
impl Serialize for EventRefs<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(
            self.0.into_iter().flat_map(|stage| stage.events()).count(),
        ))?;
        for event in self.0.into_iter().flat_map(|stage| stage.events()) {
            seq.serialize_element(event)?;
        }
        seq.end()
    }
}
struct EventHash<'a, 'io, C> {
    hash: blake3::Hasher,
    ctx: &'a mut ControlPageContext<'io, C>,
    error: Option<ControlPageError>,
}
impl<C: FnMut() -> bool> Write for EventHash<'_, '_, C> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if let Err(error) = self.ctx.charge_work(1, bytes.len() as u64) {
            if self.error.is_none() {
                self.error = Some(error);
            }
            return Err(std::io::Error::other("effect event work failed"));
        }
        self.hash.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
// Inspect the already-admitted prefix without extending its read set. Every
// entry (including unchanged registered reads) consumes the original work.
pub(super) fn reject_owned_prewrite<R: MerkleNodeReader, C: FnMut() -> bool>(
    tx: &ExecutionTransaction<'_, R>,
    namespace: oasis7_formal_protocol::incremental_state::StateNamespaceV1,
    ctx: &mut ControlPageContext<'_, C>,
    owned: impl Fn(&[u8]) -> bool,
) -> Result<(), PagedActionError> {
    let mut remaining = oasis7_formal_protocol::incremental_execution::EXECUTION_MAX_READS;
    let context = std::cell::RefCell::new(ctx);
    tx.visit_pending_writes(
        namespace,
        &mut remaining,
        || {
            context.borrow_mut().charge_work(1, 0)?;
            Ok::<_, PagedActionError>(())
        },
        |key, _, _| {
            context.borrow_mut().charge_work(1, key.len() as u64)?;
            if owned(key) {
                return Err(PagedActionError::Invalid("unvalidated owned DATA prefix"));
            }
            Ok(())
        },
    )
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    pub fn prepare_effects<'a, 'input, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        requests: impl IntoIterator<Item = PagedEffectRequest<'input>>,
        max_original_output: usize,
    ) -> Result<PreparedPagedEffects<'a, R>, PagedActionError> {
        let (metadata, stage, receipts, outcomes, fee) = tx.contribute(|tx| ctx.contribute(|ctx| {
            // This entire frame owns the one World event prefix, including an
            // empty/handoff-only batch; a second public prepare cannot reuse it.
            tx.claim_world_event_counter()?;
            let expected = self.state().effects.ok_or(PagedActionError::Invalid("Effects profile not bootstrapped"))?;
            ctx.qualify_owned_control_allocations()?;
            self.reject_unvalidated_control_prefix(tx, ctx)?;
            if !tx.uses_budget(ctx.memory_budget()) || !self.state().memory.same_pool(ctx.memory_budget())
                || tx.parent_fence().parent_roots != ctx.root_digest(&self.state().roots)? {
                return Err(PagedActionError::Invalid("Effects parent/pool"));
            }
            let mut metadata = read_effect_owner_metadata(tx, &*self.state().source, ctx)?;
            if metadata != expected || metadata.next_event_id != self.state().world.next_event_id
                || metadata.next_event_era != self.state().world.next_event_id_era {
                return Err(PagedActionError::Invalid("Effects allocator/cache"));
            }
            let mut fee = ctx.memory_budget().reserve(64 * (size_of::<PagedEffectOutcome>()
                + size_of::<ReservedValue<crate::EffectIntent>>()) + 8192, MemoryClass::Ordinary)?;
            let mut stage = EffectEventStage::new(&self.state().world, ctx, 256).map_err(stage_error)?;
            let mut outcomes = Vec::with_capacity(64);
            let mut receipts: Option<ReceiptFrameState> = None;
            for request in requests {
                if outcomes.len() == 64 { return Err(PagedActionError::Invalid("Effects batch hard cap")); }
                ctx.charge_work(1, 0)?;
                match request {
                    PagedEffectRequest::Receipt(receipt) => {
                        if receipts.is_none() {
                            receipts = Some(ReceiptFrameState::new(&self.state().world, &self.state().receipt_allocations, ctx, 64)?);
                        }
                        let mut io = ReceiptIo { tx, source: &*self.state().source, sink, ctx, maximum: max_original_output };
                        let id = receipts.as_mut().expect("initialized receipt frame").push(
                            &self.state().world, &mut io, &mut stage, receipt)?;
                        outcomes.push(PagedEffectOutcome::Receipt(id));
                    }
                    PagedEffectRequest::Handoff => {
                        let value = dispatch_indexed_effect_front(tx, &*self.state().source, sink, ctx,
                            self.state().world.runtime_memory_limits.max_inflight_effects, max_original_output)?;
                        if value.capacity_blocked() { metadata.dispatch_blocked = metadata.dispatch_blocked.saturating_add(1); }
                        outcomes.push(PagedEffectOutcome::Handoff(value.into_effect().map(Box::new)));
                    }
                    PagedEffectRequest::Emit { kind, params, cap_ref, origin } => {
                        let levels = usize::BITS - self.state().world.capabilities.len().leading_zeros();
                        let comparisons = usize::try_from(levels).unwrap_or(usize::MAX)
                            .checked_add(1).and_then(|n| n.checked_mul(12))
                            .ok_or(PagedActionError::Invalid("capability lookup work"))?;
                        let lookup_bytes = cap_ref.len().checked_mul(2)
                            .and_then(|n| n.checked_mul(comparisons))
                            .ok_or(PagedActionError::Invalid("capability lookup bytes"))?;
                        ctx.charge_work(comparisons as u64, lookup_bytes as u64)?;
                        let Some(grant) = self.state().world.capabilities.get(cap_ref) else {
                            return Err(paid_world_error(ctx, cap_ref.len(), || WorldError::CapabilityMissing { cap_ref: cap_ref.to_owned() })?);
                        };
                        if grant.is_expired(self.state().world.state.time) {
                            return Err(paid_world_error(ctx, cap_ref.len(), || WorldError::CapabilityExpired { cap_ref: cap_ref.to_owned() })?);
                        }
                        for allowed in &grant.effect_kinds { ctx.charge_work(1,
                            allowed.len().checked_add(kind.len()).ok_or(PagedActionError::Invalid("capability work size"))? as u64)?; }
                        if !grant.allows(kind) {
                            return Err(paid_world_error(ctx, cap_ref.len().checked_add(kind.len()).ok_or(PagedActionError::Invalid("capability error size"))?,
                                || WorldError::CapabilityNotAllowed { cap_ref: cap_ref.to_owned(), kind: kind.to_owned() })?);
                        }
                        let (allocated, next, era) = World::preview_next_intent_seq(metadata.next_id, metadata.era);
                        let _id_fee = ctx.memory_budget().reserve(32, MemoryClass::Ordinary)?;
                        let mut id = String::with_capacity(32);
                        write!(&mut id, "intent-{allocated}").map_err(|_| PagedActionError::Invalid("intent ID format"))?;
                        let intent = EffectEventStage::clone_intent_parts(IntentParts {
                            birth_era: self.state().world.effect_birth_era_for(metadata.era), intent_id: &id,
                            kind, params, cap_ref, origin }, ctx).map_err(stage_error)?;
                        let record = policy(&self.state().world, &intent, ctx)?;
                        stage.push_policy(&self.state().world, &record, ctx).map_err(stage_error)?;
                        if let PolicyDecision::Deny { reason } = &record.decision {
                            outcomes.push(PagedEffectOutcome::PolicyDenied {
                                intent_id: copy_output(&id, &mut fee, ctx)?, reason: copy_output(reason, &mut fee, ctx)? });
                        } else {
                            match append_indexed_effect(tx, &*self.state().source, sink, ctx, &intent,
                                self.state().world.runtime_memory_limits.max_pending_effects, max_original_output)? {
                                EffectAppendResult::ProtectedFull => return Err(paid_world_error(ctx, 64,
                                    || WorldError::CapabilityAuthorizationDenied { reason: "effect queue is full of authorization-linked intents".into() })?),
                                EffectAppendResult::Appended { evicted } => metadata.pending_evicted = metadata.pending_evicted.saturating_add(evicted),
                            }
                            stage.push_queued(&self.state().world, &intent, ctx).map_err(stage_error)?;
                            outcomes.push(PagedEffectOutcome::Queued(copy_output(&id, &mut fee, ctx)?));
                        }
                        metadata.next_id = next; metadata.era = era;
                    }
                }
            }
            metadata = bind_event_metadata(&self.state().world, &stage, metadata, ctx)?;
            write_effect_owner_metadata(tx, &*self.state().source, sink, ctx, metadata)?;
            Ok((metadata, stage, receipts, outcomes, fee))
        }))?;
        Ok(PreparedPagedEffects {
            owner: self,
            guard: tx.guard(),
            metadata,
            stage,
            receipts,
            outcomes,
            fee,
        })
    }
}
impl<'a, R> PreparedPagedEffects<'a, R> {
    pub fn outcomes(&self) -> &[PagedEffectOutcome] {
        &self.outcomes
    }
    pub fn events(&self) -> impl Iterator<Item = &WorldEvent> + Clone {
        self.stage.events()
    }
    pub fn qualify<C: FnMut() -> bool>(
        self,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyPagedEffectInstall<'a, R>, PagedActionError> {
        ctx.contribute(|ctx| {
            binding.validate_source_guard(&self.guard, &self.owner.state().memory)?;
            binding.validate_after_roots(after, &self.owner.state().memory)?;
            if !self.owner.state().memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("Effects qualify pool"));
            }
            let fee = ctx
                .memory_budget()
                .reserve(8192 + after.world_id.len(), MemoryClass::Ordinary)?;
            let roots = Arc::new(fee.retain(after.clone()));
            let Self {
                owner,
                metadata,
                stage,
                receipts,
                outcomes,
                fee,
                ..
            } = self;
            let receipts = receipts
                .map(|state| {
                    state.finish(
                        &owner.state().world,
                        &owner.state().receipt_allocations,
                        ctx,
                    )
                })
                .transpose()?;
            let ready = if stage.events().next().is_some() {
                let state_root =
                    commands::plain_state_root(&owner.state().world, ctx).map_err(stage_error)?;
                ctx.charge_work(1, state_root.len() as u64)?;
                let _temporary = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
                Some(
                    stage
                        .finish(
                            &owner.state().world,
                            &owner.state().event_allocations,
                            state_root.to_string(),
                            ctx,
                        )
                        .map_err(stage_error)?,
                )
            } else {
                None
            };
            Ok(ReadyPagedEffectInstall {
                owner,
                metadata,
                outcomes,
                fee,
                roots,
                stage: ready,
                receipts,
            })
        })
    }
}
impl<R> ReadyPagedEffectInstall<'_, R> {
    /// Exact prepared originals for a durable consumer; this grants no ACK.
    pub fn events(&self) -> impl Iterator<Item = &WorldEvent> + Clone {
        self.stage
            .as_ref()
            .into_iter()
            .flat_map(|stage| stage.events())
    }
    /// The durable caller invokes this only after its own commit. Every fallible
    /// validation/allocation was completed before creating this move-only value.
    pub fn install(self) -> ReservedValue<Vec<PagedEffectOutcome>> {
        let Self {
            owner,
            metadata,
            outcomes,
            fee,
            roots,
            stage,
            receipts,
        } = self;
        let state = owner.state_mut();
        if let Some(stage) = stage {
            stage.install(&mut state.world, &mut state.event_allocations);
        }
        if let Some(receipts) = receipts {
            receipts.install(&mut state.world, &mut state.receipt_allocations);
        }
        state.world.next_intent_id = metadata.next_id;
        state.world.next_intent_id_era = metadata.era;
        state
            .world
            .runtime_backpressure_stats
            .pending_effects_evicted = metadata.pending_evicted;
        state
            .world
            .runtime_backpressure_stats
            .inflight_effects_evicted = metadata.inflight_evicted;
        state
            .world
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = metadata.dispatch_blocked;
        state.effects = Some(metadata);
        state.roots = roots;
        fee.retain(outcomes)
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_effects_tests.rs"]
mod tests;

pub(super) fn bind_event_metadata<C: FnMut() -> bool>(
    world: &World,
    stage: &EffectEventStage,
    metadata: EffectOwnerMetadata,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectOwnerMetadata, PagedActionError> {
    bind_mixed_event_metadata(world, Some(stage), metadata, ctx)
}
pub(super) fn bind_mixed_event_metadata<C: FnMut() -> bool>(
    world: &World,
    stage: Option<&EffectEventStage>,
    mut metadata: EffectOwnerMetadata,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<EffectOwnerMetadata, PagedActionError> {
    let (mut next, mut era) = (world.next_event_id, world.next_event_id_era);
    let mut count = 0u64;
    for event in stage.into_iter().flat_map(|stage| stage.events()) {
        ctx.charge_work(1, 0)?;
        let (id, new_next, new_era) = World::preview_next_event_id(next, era);
        if event.id != id || event.time != world.state.time {
            return Err(PagedActionError::Invalid("Effects event prefix"));
        }
        next = new_next;
        era = new_era;
        count += 1;
    }
    ctx.charge_work(count, 0)?;
    metadata.event_batch_hash = event_batch_hash(&EventRefs(stage), ctx)?;
    metadata.next_event_id = next;
    metadata.next_event_era = era;
    metadata.event_batch_count = count;
    Ok(metadata)
}

pub(in crate::world) fn event_batch_hash<C: FnMut() -> bool>(
    events: &impl Serialize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<[u8; 32], PagedActionError> {
    let mut hash = EventHash {
        hash: blake3::Hasher::new(),
        ctx,
        error: None,
    };
    let encoded = serde_cbor::to_writer(&mut hash, events);
    if let Some(error) = hash.error {
        return Err(error.into());
    }
    encoded.map_err(ControlPageError::Decode)?;
    Ok(*hash.hash.finalize().as_bytes())
}
