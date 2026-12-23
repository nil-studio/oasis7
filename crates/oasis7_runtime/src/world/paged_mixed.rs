//! One opt-in, atomic Actions/Effects/raw-command frame on the existing owner.
use super::mixed_authorization::{MixedAuthorizationInput, ReadyMixedAuthorization};
use super::mixed_commands::MixedCommands;
use super::*;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, IndexedCommandSandbox, RawCommandWorker,
};
use crate::world::effect_event_stage::{EffectEventStage, ReadyEffectEventStage, StageError};
use crate::world::paged_actions::*;

pub enum PagedMixedRequest<'a> {
    /// Caller-owned DATA carrier. The frame moves the request out of this Box;
    /// it does not allocate the Box or qualify the caller's input allocation.
    Action(Box<PagedActionRequest>),
    Effect(PagedEffectRequest<'a>),
    Command(PagedRawCommandRequest<'a>),
}
#[cfg(test)]
#[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
pub(in crate::world) enum PagedMixedLegacyRequest<'a> {
    Action(Box<PagedActionRequest>),
    Effect(PagedEffectRequest<'a>),
    Command(PagedCommandRequest<'a>),
}
enum Input<'a> {
    Action(Box<PagedActionRequest>),
    Effect(PagedEffectRequest<'a>),
    Command(IndexedCommandRequest<'a>),
}
#[derive(Clone, Copy)]
pub struct PagedMixedLimits {
    pub command: PagedCommandLimits,
    pub maximum_operations: usize,
    pub maximum_action_original_bytes: usize,
}
pub enum PagedMixedOutcome {
    Action(PagedActionOutcome),
    Effect(PagedEffectOutcome),
    Command(Box<ReservedValue<CapabilityAuthorizationAuditReceipt>>),
}
pub struct PreparedPagedMixed<'a, R> {
    owner: &'a mut PagedActionWorld<R>,
    guard: PreparedGuard,
    actions: ActionOwnerMetadata,
    effects: EffectOwnerMetadata,
    fields: Option<commands::fields::ReadyCommandFields>,
    authorization: ReadyMixedAuthorization,
    stage: Option<EffectEventStage>,
    state_root: Option<ReservedValue<String>>,
    outcomes: Vec<PagedMixedOutcome>,
    fee: MemoryReservation,
}
pub struct ReadyPagedMixed<'a, R> {
    prepared: PreparedPagedMixed<'a, R>,
    roots: Arc<ReservedValue<RootSetV1>>,
    stage: Option<ReadyEffectEventStage>,
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    pub fn prepare_mixed<'a, 'input, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        requests: impl IntoIterator<Item = PagedMixedRequest<'input>>,
        limits: PagedMixedLimits,
    ) -> Result<PreparedPagedMixed<'a, R>, PagedActionError> {
        self.prepare_mixed_inputs(
            tx,
            sink,
            ctx,
            requests.into_iter().map(|request| match request {
                PagedMixedRequest::Action(value) => Input::Action(value),
                PagedMixedRequest::Effect(value) => Input::Effect(value),
                PagedMixedRequest::Command(value) => Input::Command(IndexedCommandRequest {
                    grant: value.grant,
                    catalog: value.catalog,
                    response: value.response,
                    staged_context: value.staged_context,
                    sandbox: IndexedCommandSandbox::Raw(RawCommandWorker {
                        executable: value.executable,
                        limits: value.worker_limits,
                        cancelled: value.cancelled,
                        maximum_owned: value.maximum_output_owned_bytes,
                    }),
                }),
            }),
            limits,
        )
    }
    #[cfg(test)]
    #[cfg_attr(not(feature = "test_tier_full"), allow(dead_code))]
    pub(in crate::world) fn prepare_mixed_legacy<
        'a,
        'input,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        requests: impl IntoIterator<Item = PagedMixedLegacyRequest<'input>>,
        limits: PagedMixedLimits,
    ) -> Result<PreparedPagedMixed<'a, R>, PagedActionError> {
        self.prepare_mixed_inputs(
            tx,
            sink,
            ctx,
            requests.into_iter().map(|request| match request {
                PagedMixedLegacyRequest::Action(value) => Input::Action(value),
                PagedMixedLegacyRequest::Effect(value) => Input::Effect(value),
                PagedMixedLegacyRequest::Command(value) => Input::Command(IndexedCommandRequest {
                    grant: value.grant,
                    catalog: value.catalog,
                    response: value.response,
                    staged_context: value.staged_context,
                    sandbox: IndexedCommandSandbox::Legacy(value.sandbox),
                }),
            }),
            limits,
        )
    }
    fn prepare_mixed_inputs<'a, 'input, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        requests: impl Iterator<Item = Input<'input>>,
        limits: PagedMixedLimits,
    ) -> Result<PreparedPagedMixed<'a, R>, PagedActionError> {
        let (actions, metadata, fields, authorization, stage, state_root, outcomes, fee) = tx
            .contribute(|tx| {
                ctx.contribute(|ctx| {
                    tx.claim_world_event_counter()?;
                    ctx.qualify_owned_control_allocations()?;
                    self.reject_unvalidated_control_prefix(tx, ctx)?;
                    if !tx.uses_budget(ctx.memory_budget())
                        || !self.state().memory.same_pool(ctx.memory_budget())
                        || tx.parent_fence().parent_roots != ctx.root_digest(&self.state().roots)?
                    {
                        return Err(PagedActionError::Invalid("mixed parent/pool"));
                    }
                    if limits.maximum_operations == 0 {
                        return Err(PagedActionError::Invalid("mixed operation bound"));
                    }
                    let expected = self.state().effects.ok_or(PagedActionError::Invalid(
                        "Effects profile not bootstrapped",
                    ))?;
                    let actual = read_effect_owner_metadata(tx, &*self.state().source, ctx)?;
                    let mut actions = read_action_owner_metadata(tx, &*self.state().source, ctx)?;
                    if actual != expected
                        || actual.next_event_id != self.state().world.next_event_id
                        || actual.next_event_era != self.state().world.next_event_id_era
                        || actions != self.metadata()
                    {
                        return Err(PagedActionError::Invalid("mixed allocator/cache"));
                    }
                    let per_output = add(
                        size_of::<PagedMixedOutcome>(),
                        add(
                            size_of::<ReservedValue<crate::ActionEnvelope>>(),
                            add(
                                size_of::<ReservedValue<crate::EffectIntent>>(),
                                size_of::<ReservedValue<CapabilityAuthorizationAuditReceipt>>(),
                            )?,
                        )?,
                    )?;
                    let mut fee = ctx.memory_budget().reserve(
                        add(
                            size_of::<PreparedPagedMixed<'_, R>>(),
                            mul(limits.maximum_operations, per_output)?,
                        )?,
                        MemoryClass::Ordinary,
                    )?;
                    let mut outcomes = Vec::with_capacity(limits.maximum_operations);
                    if outcomes.capacity() != limits.maximum_operations {
                        return Err(PagedActionError::Invalid("mixed outcome capacity"));
                    }
                    let control = IndexedCommandControl::new(
                        tx,
                        &*self.state().source,
                        sink,
                        ctx,
                        self.state().world.runtime_memory_limits.max_pending_effects,
                        limits.command.maximum_effect_original_bytes,
                    )?;
                    let world = &*self.state().world;
                    let mut commands = MixedCommands::new();
                    let mut blocked = 0u64;
                    let result = (|| {
                        for request in requests {
                            if outcomes.len() == limits.maximum_operations {
                                return Err(PagedActionError::Invalid("mixed operation bound"));
                            }
                            control.with_io(|_, _, _, ctx| ctx.charge_work(1, 0))?;
                            let outcome = match request {
                                Input::Action(value) => PagedMixedOutcome::Action(
                                    control.with_io(|tx, source, sink, ctx| {
                                        action_contribution::ActionContributionIo {
                                            tx,
                                            source,
                                            sink,
                                            ctx,
                                            metadata: &mut actions,
                                            maximum_pending: world
                                                .runtime_memory_limits
                                                .max_pending_actions
                                                .max(1)
                                                as u64,
                                            maximum_original: limits.maximum_action_original_bytes,
                                        }
                                        .apply(*value)
                                    })?,
                                ),
                                Input::Effect(value) => {
                                    let (outcome, is_blocked) = commands.effect(
                                        world,
                                        &control,
                                        value,
                                        limits.command.maximum_effect_original_bytes,
                                        limits.maximum_operations,
                                        &mut fee,
                                    )?;
                                    blocked = blocked.saturating_add(u64::from(is_blocked));
                                    PagedMixedOutcome::Effect(outcome)
                                }
                                Input::Command(value) => PagedMixedOutcome::Command(Box::new(
                                    commands.contribute(world, &control, value, limits.command)?,
                                )),
                            };
                            outcomes.push(outcome);
                        }
                        let MixedCommands {
                            stage,
                            updates,
                            root,
                            receipts,
                        } = commands;
                        let parts = stage
                            .map(|stage| {
                                stage
                                    .into_indexed_parts()
                                    .map_err(|e| effects::stage_error(e.into()))
                            })
                            .transpose()?;
                        let (next, era) = parts
                            .as_ref()
                            .map_or((expected.next_id, expected.era), |p| {
                                (p.next_intent_id, p.next_intent_id_era)
                            });
                        let state_root = parts
                            .as_ref()
                            .map(|parts| {
                                control.with_io(|_, _, _, ctx| {
                                    commands::fields::command_state_root(world, parts, ctx)
                                })
                            })
                            .transpose()?;
                        let (fields, stage) = if let Some(parts) = parts {
                            let (fields, events) = control.with_io(|_, _, _, ctx| {
                                commands::fields::ReadyCommandFields::prepare(
                                    world,
                                    &self.state().command_fields,
                                    parts,
                                    ctx,
                                )
                            })?;
                            let stage = if events.events().is_empty() {
                                None
                            } else {
                                Some(
                                    control
                                        .with_io(|_, _, _, ctx| {
                                            EffectEventStage::from_owned(world, events, ctx)
                                        })
                                        .map_err(effects::stage_error)?,
                                )
                            };
                            (Some(fields), stage)
                        } else {
                            (None, None)
                        };
                        let authorization = control.with_io(|_, _, _, ctx| {
                            ReadyMixedAuthorization::prepare(
                                world,
                                &self.state().command_allocations,
                                &self.state().receipt_allocations,
                                MixedAuthorizationInput {
                                    updates,
                                    root,
                                    closures: receipts,
                                },
                                ctx,
                            )
                        })?;
                        Ok::<_, PagedActionError>((
                            next,
                            era,
                            fields,
                            authorization,
                            stage,
                            state_root,
                        ))
                    })();
                    if let Some((error, fee)) = control.take_owned_failure() {
                        return Err(effects::stage_error(StageError::PaidWorld {
                            error,
                            _fee: fee,
                        }));
                    }
                    if let Some(error) = control.take_failure() {
                        return Err(error.into());
                    }
                    let (next, era, fields, authorization, stage, state_root) = result?;
                    let mut metadata = control.finish(next, era)?;
                    metadata.dispatch_blocked = metadata.dispatch_blocked.saturating_add(blocked);
                    metadata =
                        effects::bind_mixed_event_metadata(world, stage.as_ref(), metadata, ctx)?;
                    write_action_owner_metadata(tx, &*self.state().source, sink, ctx, actions)?;
                    write_effect_owner_metadata(tx, &*self.state().source, sink, ctx, metadata)?;
                    Ok((
                        actions,
                        metadata,
                        fields,
                        authorization,
                        stage,
                        state_root,
                        outcomes,
                        fee,
                    ))
                })
            })?;
        Ok(PreparedPagedMixed {
            owner: self,
            guard: tx.guard(),
            actions,
            effects: metadata,
            fields,
            authorization,
            stage,
            state_root,
            outcomes,
            fee,
        })
    }
}
impl<'a, R> PreparedPagedMixed<'a, R> {
    pub fn outcomes(&self) -> &[PagedMixedOutcome] {
        &self.outcomes
    }
    pub fn events(&self) -> impl Iterator<Item = &crate::WorldEvent> + Clone {
        self.stage.as_ref().into_iter().flat_map(|s| s.events())
    }
    pub fn simulation_tick(&self) -> u64 {
        self.owner.state().world.state.time
    }
    pub fn qualify<C: FnMut() -> bool>(
        self,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyPagedMixed<'a, R>, PagedActionError> {
        ctx.contribute(|ctx| {
            binding.validate_source_guard(&self.guard, &self.owner.state().memory)?;
            binding.validate_after_roots(after, &self.owner.state().memory)?;
            if !self.owner.state().memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("mixed qualify pool"));
            }
            ctx.charge_work(17, after.world_id.len() as u64)?;
            if after.simulation_tick != self.simulation_tick() {
                return Err(PagedActionError::Invalid("mixed simulation tick"));
            }
            let fee = ctx
                .memory_budget()
                .reserve(add(8192, after.world_id.len())?, MemoryClass::Ordinary)?;
            let roots = Arc::new(fee.retain(after.clone()));
            let mut prepared = self;
            let stage = if let Some(stage) = prepared.stage.take() {
                let root = prepared
                    .state_root
                    .take()
                    .ok_or(PagedActionError::Invalid("mixed consensus root"))?;
                ctx.charge_work(1, root.len() as u64)?;
                let _temporary = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
                Some(
                    stage
                        .finish(
                            &prepared.owner.state().world,
                            &prepared.owner.state().event_allocations,
                            root.to_string(),
                            ctx,
                        )
                        .map_err(effects::stage_error)?,
                )
            } else {
                None
            };
            Ok(ReadyPagedMixed {
                prepared,
                roots,
                stage,
            })
        })
    }
}
impl<R> ReadyPagedMixed<'_, R> {
    pub fn events(&self) -> impl Iterator<Item = &crate::WorldEvent> + Clone {
        self.stage.as_ref().into_iter().flat_map(|s| s.events())
    }
    pub fn install(self) -> ReservedValue<Vec<PagedMixedOutcome>> {
        let Self {
            prepared,
            roots,
            stage,
        } = self;
        let PreparedPagedMixed {
            owner,
            actions,
            effects,
            fields,
            authorization,
            outcomes,
            fee,
            ..
        } = prepared;
        let state = owner.state_mut();
        if let Some(fields) = fields {
            fields.install(&mut state.world, &mut state.command_fields);
        }
        authorization.install(
            &mut state.world,
            &mut state.command_allocations,
            &mut state.receipt_allocations,
        );
        if let Some(stage) = stage {
            stage.install(&mut state.world, &mut state.event_allocations);
        }
        state.world.next_action_id = actions.next_id;
        state.world.next_action_id_era = actions.era;
        state
            .world
            .runtime_backpressure_stats
            .pending_actions_evicted = actions.evicted;
        state.world.next_intent_id = effects.next_id;
        state.world.next_intent_id_era = effects.era;
        state
            .world
            .runtime_backpressure_stats
            .pending_effects_evicted = effects.pending_evicted;
        state
            .world
            .runtime_backpressure_stats
            .inflight_effects_evicted = effects.inflight_evicted;
        state
            .world
            .runtime_backpressure_stats
            .inflight_effect_dispatch_blocked = effects.dispatch_blocked;
        state.effects = Some(effects);
        state.roots = roots;
        fee.retain(outcomes)
    }
}
