//! Whole indexed command preparation uses the same World and transaction.
#[path = "paged_command_authorization.rs"]
pub(in crate::world) mod authorization;
use crate::world::capability_authorization_command_stage::IndexedCommandParts;
use authorization::PreparedCommandAuthorization;
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::capability_authorization::CapabilityAuthorizationAuditReceipt;

pub(in crate::world) struct PreparedIndexedCommand {
    pub(in crate::world) audit: ReservedValue<CapabilityAuthorizationAuditReceipt>,
    pub(in crate::world) contribution: Option<(IndexedCommandParts, PreparedCommandAuthorization)>,
}

#[path = "paged_command_fields.rs"]
pub(in crate::world) mod fields;
pub(in crate::world) use fields::plain_state_root;

use super::*;
use crate::world::capability_authorization_command_stage::IndexedCommandControl;
use crate::world::effect_event_stage::{EffectEventStage, ReadyEffectEventStage, StageError};
use authorization::IndexedCommandRequest;
use authorization::ReadyCommandAuthorization;

/// Borrowed external command candidates. Their prior construction belongs to
/// the caller/provider; this owner admits every new retained copy separately.
pub struct PagedCommandRequest<'a> {
    pub grant: &'a oasis7_wasm_abi::CapabilityGrantV2,
    pub catalog: &'a oasis7_wasm_abi::CapabilityCatalogSnapshot,
    pub response: &'a oasis7_wasm_abi::AgentCommandResponse,
    pub sandbox: &'a mut dyn oasis7_wasm_abi::ModuleSandbox,
    pub staged_context: Option<&'a (String, crate::CapabilityInvocationContext)>,
}
/// Explicit paid raw-worker execution. Native executable provenance remains
/// the caller's responsibility; the invocation allocator is created internally.
pub struct PagedRawCommandRequest<'a> {
    pub grant: &'a oasis7_wasm_abi::CapabilityGrantV2,
    pub catalog: &'a oasis7_wasm_abi::CapabilityCatalogSnapshot,
    pub response: &'a oasis7_wasm_abi::AgentCommandResponse,
    pub staged_context: Option<&'a (String, crate::CapabilityInvocationContext)>,
    pub executable: oasis7_wasm_executor::bounded_worker::WorkerExecutableV1<'a>,
    pub worker_limits: oasis7_wasm_executor::bounded_worker::WorkerLimitsV1,
    pub cancelled: &'a std::sync::atomic::AtomicBool,
    pub maximum_output_owned_bytes: usize,
}
pub struct PreparedPagedCommand<'a, R> {
    owner: &'a mut PagedActionWorld<R>,
    guard: PreparedGuard,
    metadata: Option<EffectOwnerMetadata>,
    audit: ReservedValue<CapabilityAuthorizationAuditReceipt>,
    fields: Option<fields::ReadyCommandFields>,
    authorization: Option<ReadyCommandAuthorization>,
    stage: Option<EffectEventStage>,
    state_root: Option<ReservedValue<String>>,
}
pub struct ReadyPagedCommandInstall<'a, R> {
    prepared: PreparedPagedCommand<'a, R>,
    roots: Arc<ReservedValue<RootSetV1>>,
    stage: Option<ReadyEffectEventStage>,
}
impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    pub fn prepare_trusted_command<'a, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        request: PagedCommandRequest<'_>,
        limits: PagedCommandLimits,
    ) -> Result<PreparedPagedCommand<'a, R>, PagedActionError> {
        self.prepare_command(tx, sink, ctx, IndexedCommandRequest {
            grant: request.grant, catalog: request.catalog, response: request.response,
            sandbox: super::super::capability_authorization_command_stage::IndexedCommandSandbox::Legacy(request.sandbox),
            staged_context: request.staged_context,
        }, limits)
    }
    pub fn prepare_trusted_command_raw<'a, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        request: PagedRawCommandRequest<'_>,
        limits: PagedCommandLimits,
    ) -> Result<PreparedPagedCommand<'a, R>, PagedActionError> {
        use super::super::capability_authorization_command_stage::{
            IndexedCommandSandbox, RawCommandWorker,
        };
        self.prepare_command(
            tx,
            sink,
            ctx,
            IndexedCommandRequest {
                grant: request.grant,
                catalog: request.catalog,
                response: request.response,
                sandbox: IndexedCommandSandbox::Raw(RawCommandWorker {
                    executable: request.executable,
                    limits: request.worker_limits,
                    cancelled: request.cancelled,
                    maximum_owned: request.maximum_output_owned_bytes,
                }),
                staged_context: request.staged_context,
            },
            limits,
        )
    }
    fn prepare_command<'a, W: ValueNodeWriter, C: FnMut() -> bool>(
        &'a mut self,
        tx: &mut ExecutionTransaction<'_, R>,
        sink: &mut W,
        ctx: &mut ControlPageContext<'_, C>,
        request: IndexedCommandRequest<'_>,
        limits: PagedCommandLimits,
    ) -> Result<PreparedPagedCommand<'a, R>, PagedActionError> {
        let (metadata, audit, fields, authorization, stage, state_root) = tx.contribute(|tx| {
            ctx.contribute(|ctx| {
                tx.claim_world_event_counter()?;
                ctx.qualify_owned_control_allocations()?;
                self.reject_unvalidated_control_prefix(tx, ctx)?;
                if !tx.uses_budget(ctx.memory_budget())
                    || !self.state().memory.same_pool(ctx.memory_budget())
                    || tx.parent_fence().parent_roots != ctx.root_digest(&self.state().roots)?
                {
                    return Err(PagedActionError::Invalid("command parent/pool"));
                }
                let expected = self.state().effects.ok_or(PagedActionError::Invalid(
                    "Effects profile not bootstrapped",
                ))?;
                let current = read_effect_owner_metadata(tx, &*self.state().source, ctx)?;
                if current != expected
                    || current.next_event_id != self.state().world.next_event_id
                    || current.next_event_era != self.state().world.next_event_id_era
                {
                    return Err(PagedActionError::Invalid("command allocator/cache"));
                }
                let control = IndexedCommandControl::new(
                    tx,
                    &*self.state().source,
                    sink,
                    ctx,
                    self.state().world.runtime_memory_limits.max_pending_effects,
                    limits.maximum_effect_original_bytes,
                )?;
                let result = self.state().world.prepare_indexed_trusted_module_command(
                    &control,
                    &self.state().command_allocations,
                    &self.state().receipt_allocations,
                    limits,
                    request,
                );
                // The object-safe legacy call boundary only carries a unit
                // marker. Preserve the actual first paid/control error.
                if let Some((error, fee)) = control.take_owned_failure() {
                    return Err(effects::stage_error(StageError::PaidWorld {
                        error,
                        _fee: fee,
                    }));
                }
                if let Some(error) = control.take_failure() {
                    return Err(error.into());
                }
                let PreparedIndexedCommand {
                    audit,
                    contribution,
                } = result?;
                let Some((parts, authorization)) = contribution else {
                    control.finish(current.next_id, current.era)?;
                    return Ok((None, audit, None, None, None, None));
                };
                let mut metadata =
                    control.finish(parts.next_intent_id, parts.next_intent_id_era)?;
                let state_root = fields::command_state_root(&self.state().world, &parts, ctx)?;
                let (fields, events) = fields::ReadyCommandFields::prepare(
                    &self.state().world,
                    &self.state().command_fields,
                    parts,
                    ctx,
                )?;
                let mut stage =
                    EffectEventStage::new_command(&self.state().world, ctx, events.events().len())
                        .map_err(effects::stage_error)?;
                for event in events.events().iter() {
                    let id = stage
                        .push(&self.state().world, &event.body, &event.caused_by, ctx)
                        .map_err(effects::stage_error)?;
                    if id != event.id || event.time != self.state().world.state.time {
                        return Err(PagedActionError::Invalid("command event prefix"));
                    }
                }
                metadata =
                    effects::bind_event_metadata(&self.state().world, &stage, metadata, ctx)?;
                write_effect_owner_metadata(tx, &*self.state().source, sink, ctx, metadata)?;
                let authorization = authorization.into_ready()?;
                Ok((
                    Some(metadata),
                    audit,
                    Some(fields),
                    Some(authorization),
                    Some(stage),
                    Some(state_root),
                ))
            })
        })?;
        Ok(PreparedPagedCommand {
            owner: self,
            guard: tx.guard(),
            metadata,
            audit,
            fields,
            authorization,
            stage,
            state_root,
        })
    }
}
impl<'a, R> PreparedPagedCommand<'a, R> {
    pub fn audit(&self) -> &CapabilityAuthorizationAuditReceipt {
        &self.audit
    }
    pub fn events(&self) -> impl Iterator<Item = &crate::WorldEvent> + Clone {
        self.stage
            .as_ref()
            .into_iter()
            .flat_map(|stage| stage.events())
    }
    pub fn qualify<C: FnMut() -> bool>(
        self,
        binding: &SealedExecutionBindingV1,
        after: &RootSetV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReadyPagedCommandInstall<'a, R>, PagedActionError> {
        ctx.contribute(|ctx| {
            binding.validate_source_guard(&self.guard, &self.owner.state().memory)?;
            binding.validate_after_roots(after, &self.owner.state().memory)?;
            if !self.owner.state().memory.same_pool(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("command qualify pool"));
            }
            let fee = ctx
                .memory_budget()
                .reserve(8192 + after.world_id.len(), MemoryClass::Ordinary)?;
            let roots = Arc::new(fee.retain(after.clone()));
            let mut prepared = self;
            let stage = if let Some(stage) = prepared.stage.take() {
                let state_root = prepared
                    .state_root
                    .take()
                    .ok_or(PagedActionError::Invalid("command state root"))?;
                ctx.charge_work(1, state_root.len() as u64)?;
                let _temporary = ctx.memory_budget().reserve(128, MemoryClass::Ordinary)?;
                Some(
                    stage
                        .finish(
                            &prepared.owner.state().world,
                            &prepared.owner.state().event_allocations,
                            state_root.to_string(),
                            ctx,
                        )
                        .map_err(effects::stage_error)?,
                )
            } else {
                None
            };
            Ok(ReadyPagedCommandInstall {
                prepared,
                roots,
                stage,
            })
        })
    }
}
impl<R> ReadyPagedCommandInstall<'_, R> {
    pub fn events(&self) -> impl Iterator<Item = &crate::WorldEvent> + Clone {
        self.stage
            .as_ref()
            .into_iter()
            .flat_map(|stage| stage.events())
    }
    pub fn install(self) -> ReservedValue<CapabilityAuthorizationAuditReceipt> {
        let Self {
            prepared,
            roots,
            stage,
        } = self;
        let PreparedPagedCommand {
            owner,
            metadata,
            audit,
            fields,
            authorization,
            ..
        } = prepared;
        let state = owner.state_mut();
        if let Some(fields) = fields {
            fields.install(&mut state.world, &mut state.command_fields);
        }
        if let Some(authorization) = authorization {
            authorization.install(
                &mut state.world,
                &mut state.command_allocations,
                &mut state.receipt_allocations,
            );
        }
        if let Some(stage) = stage {
            stage.install(&mut state.world, &mut state.event_allocations);
        }
        if let Some(metadata) = metadata {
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
        }
        state.roots = roots;
        audit
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_command_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "effect_event_owned_carrier_tests.rs"]
mod owned_carrier_tests;
