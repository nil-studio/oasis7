//! Consuming original-event recovery on the one private cold candidate.
//! This does not accept a raw Snapshot or grant a Host serving/durable floor.
use super::*;
use crate::world::{
    capability_authorization_command_stage::{CommandEffectBackend, IndexedCommandControl},
    effect_event_stage::{
        EffectEventStage, EventStageAllocations, StageError,
        replay::{OriginalLimits, ReplayJournal},
    },
    event_processing::{ReplayEventControl, ReplayGrant},
};
use crate::{
    CapabilityAuthorizationEvent as AuthEvent, Journal, WorldError, WorldEvent, WorldEventBody,
};
use commands::{
    authorization::{
        self, CommandAllocations, CommandAuthorizationValues, PreparedCommandAuthorization,
    },
    fields::CommandFieldAllocations,
};
use effects::ReceiptAllocations;
use oasis7_formal_protocol::incremental_execution::{ExecutionFence, SealedExecutionTransitionV1};
use oasis7_world_state::control_page_cbor::StageS1OriginalRecord;

#[derive(Clone, Copy)]
pub struct PagedReplayLimits {
    pub maximum_event_encoded_bytes: usize,
    pub maximum_event_owned_bytes: usize,
    pub command: PagedCommandLimits,
}
pub struct PreparedPagedReplay<R> {
    candidate: PagedActionWorld<R>,
    guard: PreparedGuard,
    original_next_root: Option<[u8; 32]>,
}
pub struct ReadyPagedReplay<R> {
    candidate: PagedActionWorld<R>,
    roots: Arc<ReservedValue<RootSetV1>>,
}
#[derive(Clone, Copy)]
enum OriginalReplayInput<'a> {
    CompleteJournal(&'a Journal),
    StageS1(&'a StageS1OriginalRecord),
    StageS1Authority {
        original: &'a StageS1OriginalRecord,
        maximum_authority_bytes: usize,
    },
}

impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    /// Consume this existing opaque baseline. Any failure destroys the sole
    /// candidate; no partially restored World or replacement IDs can escape.
    pub fn prepare_replay<W: ValueNodeWriter, C: FnMut() -> bool>(
        self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        journal: &Journal,
        limits: PagedReplayLimits,
    ) -> Result<PreparedPagedReplay<R>, PagedActionError> {
        self.prepare_original_replay(
            tx,
            sink,
            ctx,
            OriginalReplayInput::CompleteJournal(journal),
            limits,
        )
    }

    /// Replay a paid enqueue-only WAL event suffix on a private Runtime owner.
    /// Other Stage S1 event and operation kinds require their paid replay owners.
    // dark: #8601
    pub fn prepare_stage_s1_original_replay<W: ValueNodeWriter, C: FnMut() -> bool>(
        self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        original: &StageS1OriginalRecord,
        limits: PagedReplayLimits,
    ) -> Result<PreparedPagedReplay<R>, PagedActionError> {
        self.prepare_original_replay(
            tx,
            sink,
            ctx,
            OriginalReplayInput::StageS1(original),
            limits,
        )
    }

    /// Rebuild a retained authority-only original from its signed operations.
    /// Only the consumed cold candidate may install the prepared registry, and
    /// only its exact original authorization and after roots can qualify.
    // dark: #8601
    pub fn prepare_stage_s1_authority_original_replay<W: ValueNodeWriter, C: FnMut() -> bool>(
        self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        original: &StageS1OriginalRecord,
        limits: PagedReplayLimits,
        maximum_authority_bytes: usize,
    ) -> Result<PreparedPagedReplay<R>, PagedActionError> {
        self.prepare_original_replay(
            tx,
            sink,
            ctx,
            OriginalReplayInput::StageS1Authority {
                original,
                maximum_authority_bytes,
            },
            limits,
        )
    }

    fn prepare_original_replay<W: ValueNodeWriter, C: FnMut() -> bool>(
        mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        input: OriginalReplayInput<'_>,
        limits: PagedReplayLimits,
    ) -> Result<PreparedPagedReplay<R>, PagedActionError> {
        let original_next_root = tx.contribute(|tx| {
            ctx.contribute(|ctx| {
                EffectEventStage::validate_profile(&self.state().world)?;
                tx.claim_world_event_counter()?;
                ctx.qualify_owned_control_allocations()?;
                self.reject_unvalidated_control_prefix(tx, ctx)?;
                if !tx.uses_budget(ctx.memory_budget())
                    || !self.state().memory.same_pool(ctx.memory_budget())
                    || tx.parent_fence().parent_roots != ctx.root_digest(&self.state().roots)?
                {
                    return Err(PagedActionError::Invalid("replay parent/pool"));
                }
                let expected = self.state().effects.ok_or(PagedActionError::Invalid(
                    "Effects profile not bootstrapped",
                ))?;
                let actual = read_effect_owner_metadata(tx, &*self.state().source, ctx)?;
                let actions = read_action_owner_metadata(tx, &*self.state().source, ctx)?;
                if actual != expected
                    || actual.next_event_id != self.state().world.next_event_id
                    || actual.next_event_era != self.state().world.next_event_id_era
                    || actions.next_id != self.state().world.next_action_id
                    || actions.era != self.state().world.next_action_id_era
                {
                    return Err(PagedActionError::Invalid("replay allocator/cache"));
                }
                let (tail, original_next_root) = replay_suffix(
                    &self.state().world,
                    tx.parent_fence().parent_roots,
                    input,
                    ctx,
                )?;
                let total = self
                    .state()
                    .world
                    .journal
                    .events
                    .len()
                    .checked_add(tail.len())
                    .ok_or(PagedActionError::Invalid("original replay journal extent"))?;
                let authorization_root = if let OriginalReplayInput::StageS1Authority {
                    original,
                    maximum_authority_bytes,
                } = input
                {
                    let prepared = self.prepare_recovered_stage_s1_authority(
                        original,
                        maximum_authority_bytes,
                        ctx,
                    )?;
                    self.bind_stage_s1_session_write(prepared, ctx)?.install();
                    Some(original.metadata().authorization_root)
                } else {
                    None
                };
                let source = self.state().source.clone();
                let state = self.state_mut();
                let adopter = ReplayJournal::begin(
                    &mut state.world,
                    &mut state.event_allocations,
                    &state.memory,
                    total,
                    OriginalLimits {
                        encoded: limits.maximum_event_encoded_bytes,
                        owned: limits.maximum_event_owned_bytes,
                    },
                    ctx,
                )?;
                for original in tail {
                    ctx.charge_work(1, 0)?;
                    let encoded =
                        ctx.canonical_bytes(original, limits.maximum_event_encoded_bytes)?;
                    let paid = ctx.decode_world_event_original_at_depth(
                        &encoded,
                        limits.maximum_event_owned_bytes,
                        1,
                    )?;
                    adopter.append(&mut state.world, &mut state.event_allocations, paid, ctx)?;
                }
                let backend = IndexedCommandControl::new(
                    tx,
                    &*source,
                    sink,
                    ctx,
                    state.world.runtime_memory_limits.max_pending_effects,
                    limits.command.maximum_effect_original_bytes,
                )?;
                {
                    let mut control = ColdReplay {
                        backend: &backend,
                        adopter: &adopter,
                        events: &mut state.event_allocations,
                        receipts: &mut state.receipt_allocations,
                        commands: &mut state.command_allocations,
                        fields: &mut state.command_fields,
                        limits,
                        actions,
                        signed_authority_only: authorization_root.is_some(),
                        failure: None,
                    };
                    if let Some(expected_root) = authorization_root {
                        control.refresh_root(&mut state.world)?;
                        backend.with_io(|_, _, _, ctx| {
                            ctx.charge_work(2, (expected_root.len() + 64) as u64)
                        })?;
                        if state.world.capability_authorization_root != expected_root {
                            return Err(PagedActionError::Invalid(
                                "original replay authorization root",
                            ));
                        }
                    }
                    let result = state.world.replay_original_events(tail, &mut control);
                    if let Some(error) = control.failure.take() {
                        return Err(error);
                    }
                    if let Some((error, _fee)) = backend.take_owned_failure() {
                        return Err(StageError::PaidWorld { error, _fee }.into());
                    }
                    if let Some(error) = backend.take_failure() {
                        return Err(error.into());
                    }
                    result?;
                    if !tail.is_empty() {
                        control.history(&state.world)?;
                    }
                }
                // Preserve the original recovery boundary: history first,
                // then journal retention, then rotation and final TC checks.
                backend.with_io(|_, _, _, ctx| {
                    adopter.finish(&mut state.world, &mut state.event_allocations, ctx)
                })?;
                if !state
                    .world
                    .state
                    .governance_finality_key_rotations
                    .is_empty()
                    || !state
                        .world
                        .state
                        .governance_bootstrap_finality_key_rotations
                        .is_empty()
                {
                    backend.with_io(|_, _, _, ctx| {
                        ctx.contribute(|ctx| {
                            let mut work = crate::world::governance::FinalityAdmission::paid(ctx)?;
                            let result = state
                                .world
                                .resolve_finality_registry_with_admission(
                                    &state.world.state.governance_validator_admissions,
                                    state.world.current_governance_epoch(),
                                    &mut work,
                                )
                                .map(drop);
                            work.finish(result).map_err(PagedActionError::from)
                        })
                    })?;
                }
                state.world.verify_indexed_tick_consensus_chain(&backend)?;
                let mut metadata =
                    backend.finish(state.world.next_intent_id, state.world.next_intent_id_era)?;
                metadata.next_event_id = state.world.next_event_id;
                metadata.next_event_era = state.world.next_event_id_era;
                state
                    .world
                    .runtime_backpressure_stats
                    .pending_effects_evicted = metadata.pending_evicted;
                let actions = ActionOwnerMetadata {
                    next_id: state.world.next_action_id,
                    era: state.world.next_action_id_era,
                    evicted: state
                        .world
                        .runtime_backpressure_stats
                        .pending_actions_evicted,
                };
                write_action_owner_metadata(tx, &*source, sink, ctx, actions)?;
                write_effect_owner_metadata(tx, &*source, sink, ctx, metadata)?;
                state.effects = Some(metadata);
                Ok(original_next_root)
            })
        })?;
        Ok(PreparedPagedReplay {
            candidate: self,
            guard: tx.guard(),
            original_next_root,
        })
    }
}
impl<R> PreparedPagedReplay<R> {
    /// The replayed logical WorldTime, independent of the external commit height.
    pub fn simulation_tick(&self) -> u64 {
        self.candidate.state().world.state.time
    }

    /// Seal one original and keep its transition with the qualified private owner.
    // dark: #8601
    pub fn seal_stage_s1_original<C: FnMut() -> bool>(
        self,
        transaction: ExecutionTransaction<'_, R>,
        live: &ExecutionFence,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(ReadyPagedReplay<R>, SealedExecutionTransitionV1), PagedActionError>
    where
        R: MerkleNodeReader,
    {
        ctx.contribute(|ctx| {
            if self.original_next_root.is_none() {
                return Err(PagedActionError::Invalid("Stage S1 original replay seal"));
            }
            if !transaction.uses_budget(ctx.memory_budget())
                || !self.candidate.state().memory.same_pool(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("replay seal pool"));
            }
            let guard = transaction.guard();
            ctx.charge_work(1, 0)?;
            if !self.guard.same_cut(&guard) {
                return Err(ExecutionError::StaleGuard.into());
            }
            let mut stopped = None;
            let sealed = transaction.seal_with_binding_with_work(
                &guard,
                live,
                self.simulation_tick(),
                &mut |visits, bytes| {
                    ctx.charge_work(visits, bytes).map_err(|error| {
                        stopped = Some(error);
                        ExecutionError::Aborted
                    })
                },
            );
            if let Some(error) = stopped {
                return Err(error.into());
            }
            let sealed = sealed?;
            let ready = self.qualify(sealed.binding(), &sealed.transition().record.after, ctx)?;
            ctx.charge_work(1, 0)?;
            Ok((ready, sealed))
        })
    }

    pub fn qualify<C: FnMut() -> bool>(
        self,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyPagedReplay<R>, PagedActionError> {
        ctx.contribute(|ctx| {
            binding.validate_source_guard(&self.guard, &self.candidate.state().memory)?;
            if !self.candidate.state().memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("replay qualify pool"));
            }
            ctx.charge_work(1, 2 * std::mem::size_of::<u64>() as u64)?;
            if after.simulation_tick != self.simulation_tick() {
                return Err(PagedActionError::Invalid("replay simulation tick"));
            }
            if let Some(expected) = self.original_next_root {
                ctx.charge_work(2, 128)?;
                let actual = ctx.root_digest(after)?;
                if actual != binding.after_roots_digest() {
                    return Err(ExecutionError::Invalid("sealed binding after roots").into());
                }
                if actual != expected {
                    return Err(PagedActionError::Invalid("original replay after RootSet"));
                }
            } else {
                binding.validate_after_roots(after, &self.candidate.state().memory)?;
            }
            let RootSetV1 {
                world_id,
                genesis_config: _,
                height: _,
                simulation_tick: _,
                state,
            } = after;
            ctx.charge_work(
                1 + state.len() as u64,
                std::mem::size_of::<RootSetV1>() as u64,
            )?;
            let clone_bytes = state.iter().try_fold(world_id.len(), |bytes, root| {
                let oasis7_formal_protocol::incremental_state::StateRootV1 {
                    namespace: _,
                    node_root,
                    leaf_count: _,
                } = root;
                bytes
                    .checked_add(node_root.len())
                    .ok_or(PagedActionError::Invalid("replay root work"))
            })?;
            ctx.charge_work(1, clone_bytes as u64)?;
            let fee = ctx.memory_budget().reserve(
                8192usize
                    .checked_add(after.world_id.len())
                    .ok_or(PagedActionError::Invalid("replay root size"))?,
                MemoryClass::Ordinary,
            )?;
            Ok(ReadyPagedReplay {
                candidate: self.candidate,
                roots: Arc::new(fee.retain(after.clone())),
            })
        })
    }
}
impl<R> ReadyPagedReplay<R> {
    /// Pure move after the caller's one external durable/seal barrier.
    pub fn install(mut self) -> PagedActionWorld<R> {
        self.candidate.state_mut().roots = self.roots;
        self.candidate
    }
}

fn replay_suffix<'a, C: FnMut() -> bool>(
    world: &World,
    parent_root: [u8; 32],
    input: OriginalReplayInput<'a>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(&'a [WorldEvent], Option<[u8; 32]>), PagedActionError> {
    let (original, signed_authority_only) = match input {
        OriginalReplayInput::CompleteJournal(journal) => {
            ctx.charge_work(journal.events.len() as u64, 0)?;
            let retained_events = &world.journal.events;
            let prefix = crate::world::persistence::validate_recovery_journal_structure(
                journal,
                retained_events.len(),
                retained_events.last().map_or(0, |event| event.id),
            )?;
            let retained = prefix_hash(retained_events, ctx)?;
            let incoming = prefix_hash(&journal.events[..prefix.prefix_len()], ctx)?;
            ctx.charge_work(1, 128)?;
            if *retained != *incoming {
                return Err(PagedActionError::World(WorldError::JournalMismatch));
            }
            return Ok((prefix.tail(), None));
        }
        OriginalReplayInput::StageS1(original) => (original, false),
        OriginalReplayInput::StageS1Authority { original, .. } => (original, true),
    };
    if !original.uses_budget(ctx.memory_budget()) {
        return Err(PagedActionError::Invalid("original replay record pool"));
    }
    let meta = original.metadata();
    let digest = |bytes: &[u8], ctx: &mut ControlPageContext<'_, C>| {
        let compressions = bytes.len().div_ceil(64) + bytes.len().div_ceil(1024);
        ctx.charge_work(1 + compressions as u64, bytes.len() as u64)?;
        Ok::<_, ControlPageError>(*blake3::hash(bytes).as_bytes())
    };
    if digest(meta.parent_roots, ctx)? != parent_root {
        return Err(PagedActionError::Invalid("original replay parent RootSet"));
    }
    if (!signed_authority_only && !meta.operations.is_empty())
        || meta.consumed.iter().next().is_some()
    {
        return Err(PagedActionError::Unsupported(
            "Stage S1 original operation replay",
        ));
    }
    let events = original.events();
    let mut allocator = (world.next_event_id, world.next_event_id_era);
    for event in events {
        ctx.charge_work(1, 0)?;
        let (expected, next, era) = World::preview_next_event_id(allocator.0, allocator.1);
        if event.id != expected {
            return Err(PagedActionError::World(WorldError::JournalMismatch));
        }
        let supported = match event.body {
            WorldEventBody::EffectQueued(_) => !signed_authority_only,
            WorldEventBody::CapabilityAuthorization(
                AuthEvent::SessionDelegationRegistered { .. }
                | AuthEvent::SessionDelegationRevoked { .. },
            ) => signed_authority_only,
            _ => false,
        };
        if !supported {
            return Err(PagedActionError::Unsupported(
                "Stage S1 original event replay",
            ));
        }
        allocator = (next, era);
    }
    Ok((events, Some(digest(meta.next_roots, ctx)?)))
}

fn prefix_hash<C: FnMut() -> bool>(
    events: &[WorldEvent],
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    use oasis7_world_state::util::{JsonHashWorkErrorV1, hash_json_with_work_v1};
    let fee = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
    // Match the TC/state consumers: charge source traversal before JSON's
    // string-escape search, then retain the original serializer's verdict.
    // A work/cancellation error is never downgraded to the codec fallback.
    let _walk_complete = oasis7_client_api::world_service_correlation::prepay_json_source_scan_v1(
        events,
        &mut |visits, bytes| ctx.charge_work(visits, bytes),
    )?;
    let hash =
        hash_json_with_work_v1(events, &mut |v, b| ctx.charge_work(v, b)).map_err(|e| match e {
            JsonHashWorkErrorV1::Work(e) => PagedActionError::from(e),
            JsonHashWorkErrorV1::Codec(e) => PagedActionError::World(e.into()),
        })?;
    Ok(fee.retain(hash))
}
struct ColdReplay<'b, 'a, 'tx, 'io, R: MerkleNodeReader, W, C> {
    backend: &'b IndexedCommandControl<'a, 'tx, 'io, R, W, C>,
    adopter: &'b ReplayJournal,
    events: &'b mut EventStageAllocations,
    receipts: &'b mut ReceiptAllocations,
    commands: &'b mut CommandAllocations,
    fields: &'b mut CommandFieldAllocations,
    limits: PagedReplayLimits,
    actions: ActionOwnerMetadata,
    signed_authority_only: bool,
    failure: Option<PagedActionError>,
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn capture<T>(&mut self, result: Result<T, PagedActionError>) -> Result<T, WorldError> {
        result.map_err(|mut error| {
            // Object-safe operations return the no-heap marker after retaining
            // their real first cause. Preserve that cause before this fold's
            // own marker slot can accidentally outrank it at the outer edge.
            if matches!(&error, PagedActionError::World(WorldError::JournalMismatch)) {
                if let Some((world, fee)) = self.backend.take_owned_failure() {
                    error = StageError::PaidWorld {
                        error: world,
                        _fee: fee,
                    }
                    .into();
                } else if let Some(cause) = self.backend.take_failure() {
                    error = cause.into();
                }
            }
            if self.failure.is_none() {
                self.failure = Some(error);
            }
            WorldError::JournalMismatch
        })
    }
}

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn original<T>(
        &mut self,
        world: &mut World,
        original: &WorldEvent,
        apply: impl FnOnce(&mut Self, &mut World, &WorldEvent) -> Result<T, WorldError>,
    ) -> Result<T, WorldError> {
        // This is the actual temporary row, not a clone of the installed tail.
        // Both encodings and both owned rows overlap in the same live pool.
        let paid = self.backend.with_io(|_, _, _, ctx| {
            let encoded = ctx.canonical_bytes(original, self.limits.maximum_event_encoded_bytes)?;
            ctx.decode_world_event_original_at_depth(
                &encoded,
                self.limits.maximum_event_owned_bytes,
                1,
            )
        });
        let paid = self.capture(paid.map_err(PagedActionError::from))?;
        apply(self, world, paid.value())
    }
    fn context_work(
        &mut self,
        context: &crate::CapabilityInvocationContext,
        event: &WorldEvent,
        grant: Option<&oasis7_wasm_abi::CapabilityGrantV2>,
    ) -> Result<(), WorldError> {
        let result = self.backend.with_io(|_, _, _, ctx| {
            // These are the exact operands of the shared fold's comparisons.
            // The allocation totals are deliberately not used as work credit.
            authorization::command_context_allocation(context, 0, ctx)?;
            if let Some(grant) = grant {
                authorization::command_subject_allocation(&grant.subject, 1, ctx)?;
                authorization::command_audience_allocation(&grant.audience, 1, ctx)?;
                let bytes = grant
                    .scope
                    .object_kind
                    .len()
                    .checked_add(grant.scope.module_id.len())
                    .ok_or(StageError::Invalid("replay grant comparison length"))?;
                ctx.charge_work(2, bytes as u64)?;
            }
            match &event.body {
                WorldEventBody::ModuleStateUpdated(v) => {
                    ctx.charge_work(
                        2,
                        v.module_id
                            .len()
                            .checked_add(v.trace_id.len())
                            .ok_or(StageError::Invalid("replay comparison length"))?
                            as u64,
                    )?;
                }
                WorldEventBody::ModuleRuntimeCharged(v) => {
                    ctx.charge_work(1, v.module_id.len() as u64)?;
                }
                WorldEventBody::ModuleEmitted(v) => {
                    ctx.charge_work(
                        2,
                        v.module_id
                            .len()
                            .checked_add(v.trace_id.len())
                            .ok_or(StageError::Invalid("replay comparison length"))?
                            as u64,
                    )?;
                }
                WorldEventBody::EffectQueued(v) => {
                    ctx.charge_work(1, v.cap_ref.len() as u64)?;
                    if let crate::EffectOrigin::Module { module_id } = &v.origin {
                        ctx.charge_work(1, module_id.len() as u64)?;
                    }
                }
                _ => {}
            }
            Ok::<_, StageError>(())
        });
        self.capture(result.map_err(PagedActionError::from))
    }
    fn grant(&mut self, world: &World, cap_ref: &str) -> Result<Option<ReplayGrant>, WorldError> {
        use crate::world::governance::FinalityAdmission as Admission;
        let result = self.backend.with_io(|_, _, _, ctx| {
            {
                let mut work = Admission::paid(ctx)?;
                let result = work.lookup(world.capability_grants_v2.len(), cap_ref.len());
                work.finish(result)?;
            }
            match world.capability_grants_v2.get(cap_ref) {
                Some(value) => ctx
                    .try_decode_capability_grant_value(
                        value,
                        self.limits.command.maximum_grant_owned_bytes,
                    )
                    .map(|v| v.map(ReplayGrant::Paid)),
                None => Ok(None),
            }
            .map_err(StageError::from)
        });
        self.capture(result.map_err(PagedActionError::from))
    }
    fn tick(&mut self, world: &mut World, tick: u64) -> Result<(), WorldError> {
        let result = self.backend.with_io(|_, _, _, ctx| {
            let root = commands::fields::plain_state_root(world, ctx)?;
            self.adopter
                .record_tick(world, self.events, tick, &root, ctx)?;
            Ok::<_, PagedActionError>(())
        });
        self.capture(result)
    }
}

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ReplayEventControl for ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn with_original<T, F>(
        &mut self,
        world: &mut World,
        event: &WorldEvent,
        apply: F,
    ) -> Result<T, WorldError>
    where
        F: FnOnce(&mut Self, &mut World, &WorldEvent) -> Result<T, WorldError>,
    {
        self.original(world, event, apply)
    }
    fn tracking_work(&mut self, visits: u64, bytes: u64) -> Result<(), WorldError> {
        self.backend.charge_work_at_depth(visits, bytes, 0)
    }
    fn tracking_reserve(&mut self, bytes: usize) -> Result<Option<MemoryReservation>, WorldError> {
        self.backend.reserve_owned(bytes).map(Some)
    }
    fn compare_context(
        &mut self,
        context: &crate::CapabilityInvocationContext,
        event: &WorldEvent,
        grant: Option<&oasis7_wasm_abi::CapabilityGrantV2>,
    ) -> Result<(), WorldError> {
        self.context_work(context, event, grant)
    }
    fn before_event(&mut self, world: &World, event: &WorldEvent) -> Result<(), WorldError> {
        self.backend.charge_work_at_depth(1, 0, 0)?;
        if event.time < world.state.time {
            // Two u64 decimal operands and the fixed literal. Exact capacity
            // bounds the sole error String; format writes cannot grow it.
            let fee = self
                .backend
                .reserve_owned(std::mem::size_of::<WorldError>() + 128)?;
            self.backend.charge_work_at_depth(1, 128, 0)?;
            use std::fmt::Write;
            let mut reason = String::with_capacity(128);
            write!(
                &mut reason,
                "journal event time {} cannot precede prior event time {}",
                event.time, world.state.time
            )
            .expect("String write");
            return Err(self
                .backend
                .retain_world_error(WorldError::ResourceBalanceInvalid { reason }, fee));
        }
        Ok(())
    }
    fn context_completed(
        &mut self,
        world: &World,
        context: &crate::CapabilityInvocationContext,
    ) -> Result<bool, WorldError> {
        let result = world.indexed_capability_context_completed(
            context,
            self.backend,
            self.limits.command.maximum_grant_owned_bytes,
        );
        self.capture(result)
    }
    fn effect_grant(
        &mut self,
        world: &World,
        cap_ref: &str,
    ) -> Result<Option<ReplayGrant>, WorldError> {
        self.grant(world, cap_ref)
    }
    fn apply(&mut self, world: &mut World, event: &WorldEvent) -> Result<(), WorldError> {
        let result = self.dispatch(world, event);
        self.capture(result)
    }
    fn finish_tick(&mut self, world: &mut World, tick: crate::WorldTime) -> Result<(), WorldError> {
        self.tick(world, tick)
    }
}

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn refresh_root(&mut self, world: &mut World) -> Result<(), PagedActionError> {
        authorization::refresh_replayed_root(
            world,
            self.backend,
            self.receipts,
            self.limits.command.maximum_effect_original_bytes,
        )
    }
    fn command(
        &mut self,
        world: &mut World,
        event: &AuthEvent,
        time: u64,
    ) -> Result<(), PagedActionError> {
        let encoded = world.validate_indexed_raw_command(
            event,
            time,
            self.backend,
            self.limits.command.maximum_grant_owned_bytes,
        )?;
        let values = self.backend.with_io(|_, _, _, ctx| {
            CommandAuthorizationValues::from_committed(world, event, encoded, None, ctx)
        })?;
        let mut candidate = self.backend.with_io(|_, _, _, ctx| {
            PreparedCommandAuthorization::prepare(world, values, self.commands, self.receipts, ctx)
        })?;
        let AuthEvent::CommandCommitted {
            receipt,
            effect_receipt_links,
            ..
        } = event
        else {
            return Err(PagedActionError::Invalid("replay command kind"));
        };
        // Original-event validation has completed before this late contribution.
        // Links and all five maps remain on this exact transaction prefix.
        self.backend.finalize_links(receipt, effect_receipt_links)?;
        candidate.root(
            world,
            self.backend,
            self.limits.command.maximum_effect_original_bytes,
        )?;
        candidate
            .into_ready()?
            .install(world, self.commands, self.receipts);
        Ok(())
    }
    fn acknowledgement(
        &mut self,
        world: &World,
        receipt: &crate::EffectReceipt,
    ) -> Result<(), PagedActionError> {
        self.backend.with_io(|tx, source, sink, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let original = read_indexed_effect_original(
                        tx,
                        source,
                        sink,
                        ctx,
                        receipt.birth_era,
                        &receipt.intent_id,
                        self.limits.command.maximum_effect_original_bytes,
                    )?;
                    let Some(original) = original else {
                        ctx.charge_work(1, receipt.intent_id.len() as u64)?;
                        let bytes = std::mem::size_of::<WorldError>()
                            .checked_add(receipt.intent_id.len())
                            .ok_or(PagedActionError::Invalid("replay receipt error size"))?;
                        let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                        return Err(StageError::PaidWorld {
                            error: WorldError::ReceiptUnknownIntent {
                                intent_id: receipt.intent_id.clone(),
                            },
                            _fee: fee,
                        }
                        .into());
                    };
                    effects::validate_replayed_receipt_binding(world, &original, receipt, ctx)?;
                    remove_indexed_effect_original(
                        tx,
                        source,
                        sink,
                        ctx,
                        receipt.birth_era,
                        &receipt.intent_id,
                        self.limits.command.maximum_effect_original_bytes,
                    )?;
                    Ok(())
                })
            })
        })
    }
    fn dispatch(&mut self, world: &mut World, event: &WorldEvent) -> Result<(), PagedActionError> {
        // The unique original fold has already reconciled causal/disposition
        // IDs. Subsequent real queue consumers must see those exact counters
        // on this prefix, rather than a stale bootstrap head until tail-end.
        self.synchronize_actions(world)?;
        match &event.body {
            WorldEventBody::EffectQueued(intent) => self.backend.push_effect(intent)?,
            WorldEventBody::ReceiptAppended(receipt) => self.acknowledgement(world, receipt)?,
            WorldEventBody::CapabilityAuthorization(auth) => match auth {
                AuthEvent::SessionDelegationRegistered { .. }
                | AuthEvent::SessionDelegationRevoked { .. }
                    if self.signed_authority_only => {}
                AuthEvent::GrantRegistered { .. }
                | AuthEvent::BudgetAccountInstalled { .. }
                | AuthEvent::InvocationContextInstalled { .. } => {
                    self.commands.apply_recorded_indexed(
                        world,
                        event,
                        self.backend,
                        self.receipts,
                        self.limits.command,
                    )?
                }
                AuthEvent::CommandCommitted { .. } => self.command(world, auth, event.time)?,
                AuthEvent::EffectReceiptCommitted { .. } => {
                    self.receipts.apply_recorded_effect_receipt(
                        world,
                        event,
                        self.backend,
                        self.limits.command.maximum_effect_original_bytes,
                    )?
                }
                AuthEvent::AuthorityInstalledWithProof { .. } => {
                    world.apply_indexed_authority_record(
                        auth,
                        self.backend,
                        self.limits.command.maximum_grant_owned_bytes,
                    )?;
                    self.refresh_root(world)?;
                }
                AuthEvent::ParticipantPolicyInstalled {
                    policy,
                    proof: Some(proof),
                } => {
                    self.participant_policy(world, policy, proof)?;
                    self.refresh_root(world)?;
                }
                AuthEvent::SafeAlternativeCommandRecorded { .. }
                | AuthEvent::SafeAlternativeOutcomeRecorded { .. } => {
                    world.apply_indexed_safe_alternative(
                        auth,
                        self.backend,
                        self.limits.command.maximum_effect_original_bytes,
                    )?;
                    self.accept_actions(world)?;
                    self.refresh_root(world)?;
                }
                _ => {
                    if world.apply_capability_authorization_mutation(auth, event.time)? {
                        self.refresh_root(world)?;
                    }
                }
            },
            WorldEventBody::ModuleStateUpdated(update) => {
                self.backend.with_io(|_, _, _, ctx| {
                    self.fields.apply_replayed_module_state(world, update, ctx)
                })?
            }
            WorldEventBody::ModuleEmitted(emitted) => {
                self.fields
                    .apply_replayed_visual(world, event.time, emitted, self.backend)?
            }
            WorldEventBody::ModuleRuntimeCharged(charge) => {
                self.fields
                    .apply_replayed_charge(world, event.time, charge, self.backend)?
            }
            WorldEventBody::ModuleEvent(_) => {
                self.fields
                    .apply_replayed_module(world, event.time, &event.body, self.backend)?
            }
            WorldEventBody::Domain(
                crate::DomainEvent::ModuleInstalled { .. }
                | crate::DomainEvent::ModuleUpgraded { .. }
                | crate::DomainEvent::ModuleRollbackApplied { .. }
                | crate::DomainEvent::ModuleTickScheduleUpdated { .. },
            ) => self
                .fields
                .apply_replayed_module(world, event.time, &event.body, self.backend)?,
            // Unchanged Domain/registry fields retain their original Hot
            // allocation contract; no incoming-row fee qualifies those graphs.
            _ => world.apply_event_body_at(&event.body, event.time, Some(event.id))?,
        }
        Ok(())
    }
}

fn participant_finality<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    world: &World,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    proposal: crate::ProposalId,
    hash: &str,
    epoch: u64,
    certificate: &crate::GovernanceFinalityCertificate,
) -> Result<(), PagedActionError> {
    control.with_io(|_, _, _, ctx| {
        ctx.contribute(|ctx| {
            use crate::world::governance::FinalityAdmission;
            let mut work = FinalityAdmission::paid(ctx)?;
            let result = (|| {
                work.lookup(
                    world.governance_finality_epoch_snapshots.len(),
                    std::mem::size_of::<u64>(),
                )?;
                // The original participant proof already required this retained
                // snapshot before reaching this shared finality kernel.
                let snapshot = world
                    .governance_finality_epoch_snapshots
                    .get(&epoch)
                    .ok_or(WorldError::JournalMismatch)?;
                world.validate_finality_certificate_with_admission(
                    proposal,
                    hash,
                    epoch,
                    certificate,
                    snapshot,
                    &mut work,
                )
            })();
            work.finish(result).map_err(PagedActionError::from)
        })
    })
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn participant_policy(
        &mut self,
        world: &mut World,
        policy: &crate::service_admission::participant::ParticipantEntryPolicyV1,
        proof: &crate::service_admission::participant_policy::ParticipantPolicyProofV1,
    ) -> Result<(), PagedActionError> {
        // Registry candidates retain their pre-existing Hot allocation
        // contract. Only the actual finality operation uses Cold admission;
        // neither the incoming row nor that temporary receipt qualifies H.
        let mut registry = world.capability_revocation_state.clone();
        let mut failure = None;
        let result = crate::world::participant_policy::project_policy_with_finality(
            world,
            &mut registry,
            policy,
            proof,
            &mut |p, h, e, c| {
                participant_finality(world, self.backend, p, h, e, c).map_err(|error| {
                    failure = Some(error);
                    WorldError::JournalMismatch
                })
            },
        );
        if let Some(error) = failure {
            return Err(error);
        }
        result?;
        world.capability_revocation_state = registry;
        Ok(())
    }
    fn history(&mut self, world: &World) -> Result<(), PagedActionError> {
        let mut failure = None;
        let result = world.validate_participant_policy_history_with_finality(&mut |p, h, e, c| {
            participant_finality(world, self.backend, p, h, e, c).map_err(|error| {
                failure = Some(error);
                WorldError::JournalMismatch
            })
        });
        if let Some(error) = failure {
            return Err(error);
        }
        result?;
        // These unchanged registry validators retain the original Hot graph
        // contract, including task/participant temporary candidates.
        crate::service_admission::participant::validate_registry(world)
            .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
        crate::service_admission::game_task::validate_history(world)
            .map_err(|reason| crate::world::capability_authorization::deny(&reason))?;
        Ok(())
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_replay_tests.rs"]
mod tests;

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ColdReplay<'_, '_, '_, '_, R, W, C>
{
    fn action_counters(world: &World) -> ActionOwnerMetadata {
        ActionOwnerMetadata {
            next_id: world.next_action_id,
            era: world.next_action_id_era,
            evicted: world.runtime_backpressure_stats.pending_actions_evicted,
        }
    }
    fn synchronize_actions(&mut self, world: &World) -> Result<(), PagedActionError> {
        let next = Self::action_counters(world);
        self.backend
            .with_io(|_, _, _, ctx| ctx.charge_work(3, 6 * std::mem::size_of::<u64>() as u64))?;
        if next == self.actions {
            return Ok(());
        }
        self.backend.with_io(|tx, source, sink, ctx| {
            let actual = read_action_owner_metadata(tx, source, ctx)?;
            ctx.charge_work(3, 6 * std::mem::size_of::<u64>() as u64)?;
            if actual != self.actions {
                return Err(PagedActionError::Invalid("replay action prefix changed"));
            }
            write_action_owner_metadata(tx, source, sink, ctx, next)?;
            Ok(())
        })?;
        self.actions = next;
        Ok(())
    }
    fn accept_actions(&mut self, world: &World) -> Result<(), PagedActionError> {
        let actual = self.backend.with_io(|tx, source, _, ctx| {
            let actual = read_action_owner_metadata(tx, source, ctx)?;
            ctx.charge_work(3, 6 * std::mem::size_of::<u64>() as u64)?;
            if actual != Self::action_counters(world) {
                return Err(PagedActionError::Invalid("replay action result binding"));
            }
            Ok(actual)
        })?;
        self.actions = actual;
        Ok(())
    }
}
