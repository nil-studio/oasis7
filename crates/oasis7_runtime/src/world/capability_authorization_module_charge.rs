//! The original actual-runtime fee plan and its paid ordinary consumer.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, ModuleCallFailureForTarget,
    TrustedCommandStage,
};
use crate::world::paged_actions::commands::authorization::tick::module_failure::{
    PaidModuleVm, construct_vm_failure,
};
use crate::world::paged_actions::commands::authorization::tick::module_read_view::ModuleReadView;
use crate::world::{incremental_module_fee, paged_actions::PagedActionError};
use crate::{ModuleManifest, WorldError, WorldEventBody};
use oasis7_agent_api::{world_action::ResourceKind, world_resource::ResourceStock};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, requested_btree_bytes};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleCallFailure, ModuleOutput};
use oasis7_world_state::control_page_cbor::{
    ControlPageError, ModuleRuntimeChargeEventParts, WorldEventBodyParts,
};
use std::{collections::BTreeMap, mem::size_of};

#[derive(Clone, Copy)]
pub(in crate::world) struct RuntimeChargePayer<'a> {
    pub(in crate::world) id: &'a str,
    pub(in crate::world) compute: i64,
    pub(in crate::world) electricity: i64,
}
#[derive(Clone, Copy)]
pub(in crate::world) struct RuntimeChargePlan<'a> {
    pub(in crate::world) payer: RuntimeChargePayer<'a>,
    pub(in crate::world) compute: i64,
    pub(in crate::world) electricity: i64,
    pub(in crate::world) input_bytes: u64,
    pub(in crate::world) output_bytes: u64,
    pub(in crate::world) effect_count: u32,
    pub(in crate::world) emit_count: u32,
}
pub(in crate::world) enum RuntimeChargeDecision<'a> {
    Skip,
    Insufficient(RuntimeChargePlan<'a>),
    Charge(RuntimeChargePlan<'a>),
}
pub(in crate::world) fn plan_runtime_charge<'a>(
    payer: Option<RuntimeChargePayer<'a>>,
    input_bytes: u64,
    output: &ModuleOutput,
) -> RuntimeChargeDecision<'a> {
    let Some(payer) = payer else {
        return RuntimeChargeDecision::Skip;
    };
    let amounts = incremental_module_fee::actual(input_bytes, output);
    let plan = RuntimeChargePlan {
        payer,
        compute: amounts.compute,
        electricity: amounts.electricity,
        input_bytes,
        output_bytes: output.output_bytes,
        effect_count: u32::try_from(output.effects.len()).unwrap_or(u32::MAX),
        emit_count: u32::try_from(output.emits.len()).unwrap_or(u32::MAX),
    };
    if payer.compute < plan.compute || payer.electricity < plan.electricity {
        RuntimeChargeDecision::Insufficient(plan)
    } else {
        RuntimeChargeDecision::Charge(plan)
    }
}
impl RuntimeChargePlan<'_> {
    pub(in crate::world) fn legacy_insufficient(
        &self,
        module_id: &str,
        trace_id: &str,
    ) -> ModuleCallFailure {
        ModuleCallFailure {
            module_id: module_id.to_owned(),
            trace_id: trace_id.to_owned(),
            code: ModuleCallErrorCode::PolicyDenied,
            detail: format!(
                "module runtime fee insufficient payer={} data {}/{} electricity {}/{}",
                self.payer.id,
                self.payer.compute,
                self.compute,
                self.payer.electricity,
                self.electricity
            ),
        }
    }
}
pub(in crate::world) struct OrdinaryRuntimeCharge<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) trace_id: &'a str,
    pub(in crate::world) manifest: &'a ModuleManifest,
    pub(in crate::world) input_bytes: u64,
    pub(in crate::world) output: &'a ModuleOutput,
}
pub(in crate::world) struct RuntimeChargeSources<'a> {
    pub(in crate::world) modules: ModuleReadView<'a>,
    pub(in crate::world) treasury: &'a BTreeMap<ResourceKind, i64>,
}
// Every input-dependent field in the closed legacy StockError Debug source
// is a bounded scalar. A new variant/field/type must reopen this proof.
const _: fn(&oasis7_agent_api::world_resource::StockError) = |error| {
    use oasis7_agent_api::world_resource::StockError;
    match error {
        StockError::NegativeAmount { amount } => {
            let _: i64 = *amount;
        }
        StockError::Overflow {
            kind,
            current,
            delta,
        } => {
            let _: ResourceKind = *kind;
            let _: i64 = *current;
            let _: i64 = *delta;
        }
        StockError::Insufficient {
            kind,
            requested,
            available,
        } => {
            let _: ResourceKind = *kind;
            let _: i64 = *requested;
            let _: i64 = *available;
        }
    }
};

type Failure = ModuleCallFailureForTarget<PaidModuleVm, PagedActionError>;
fn add(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_add(b)
        .ok_or(PagedActionError::Invalid("runtime charge allocation"))
}
fn tree<K, V>(n: usize) -> Result<usize, PagedActionError> {
    requested_btree_bytes::<K, V>(n).ok_or(PagedActionError::Invalid("runtime charge tree"))
}
fn lookup<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    count: usize,
    key: &str,
) -> Result<(), Failure>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
    let probes = (height + 2)
        .checked_mul(12)
        .ok_or(ModuleCallFailureForTarget::Fatal(
            PagedActionError::Invalid("runtime charge lookup"),
        ))?;
    let bytes = probes
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(ModuleCallFailureForTarget::Fatal(
            PagedActionError::Invalid("runtime charge lookup"),
        ))?;
    io.charge_work_at_depth(probes as u64, bytes as u64, 1)
        .map_err(|error| ModuleCallFailureForTarget::Fatal(restore(io, error)))
}
fn restore<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    error: WorldError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, fee)) = io.take_owned_failure() {
        return crate::world::effect_event_stage::StageError::PaidWorld { error, _fee: fee }.into();
    }
    if let Some(error) = io.take_failure() {
        return error.into();
    }
    error.into()
}
/// Only the changed stock is cloned. Other latest patches are borrowed while
/// measuring their replacement fee, never copied into a second Agent world.
struct ReadyCharge {
    payer: String,
    update: crate::state::CommandAgentResourceUpdate,
    treasury: BTreeMap<ResourceKind, i64>,
    replacement: MemoryReservation,
    temporary: MemoryReservation,
    patch_bytes: usize,
}
impl ReadyCharge {
    fn install(self, stage: &mut TrustedCommandStage<'_>) {
        let previous;
        let temporary = self.temporary;
        let replacement = self.replacement;
        let payer = self.payer;
        let update = self.update;
        let treasury = self.treasury;
        let patch_bytes = self.patch_bytes;
        previous = std::mem::replace(
            &mut stage
                .indexed_seed_fees
                .as_mut()
                .expect("prepared resource fees")
                .resources,
            replacement,
        );
        stage.agent_resource_updates.insert(payer, update);
        stage.indexed_resource_patch_bytes = patch_bytes;
        stage.resource_updates.extend(treasury);
        // The replaced stock/key and temporary treasury map have died. The
        // new complete field fee covers every surviving patch and tree node.
        drop(previous);
        drop(temporary);
    }
}

// ResourceKind is closed to two keys, both fit in one pinned BTree leaf.
// Empty stocks may retain that leaf after removal, so count it conservatively.
pub(super) fn resource_patch_bytes(payer: &str) -> Result<usize, WorldError> {
    let _: fn(ResourceKind) = |kind| match kind {
        ResourceKind::Data | ResourceKind::Electricity => (),
    };
    payer
        .len()
        .checked_add(
            requested_btree_bytes::<ResourceKind, i64>(1).ok_or(WorldError::JournalMismatch)?,
        )
        .ok_or(WorldError::JournalMismatch)
}

pub(super) fn next_resource_patch_bytes(
    total: usize,
    existing: bool,
    payer: &str,
) -> Result<usize, WorldError> {
    if existing {
        return Ok(total);
    }
    total
        .checked_add(resource_patch_bytes(payer)?)
        .ok_or(WorldError::JournalMismatch)
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn invalidate_indexed_runtime_resource_patch<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        payer: &str,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        if !same {
            let result = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid(
                    "runtime charge Stage control mismatch",
                ))
            });
            let _ = io.record(result);
            return Err(restore(io, WorldError::JournalMismatch));
        }
        let height = usize::BITS as usize
            - self.agent_resource_updates.len().max(1).leading_zeros() as usize;
        let probes = (height + 2)
            .checked_mul(24)
            .ok_or(PagedActionError::Invalid("runtime charge remove work"))?;
        let bytes = probes
            .checked_mul(payer.len())
            .and_then(|n| n.checked_mul(2))
            .ok_or(PagedActionError::Invalid("runtime charge remove work"))?;
        io.charge_work_at_depth(probes as u64, bytes as u64, 1)
            .map_err(|error| restore(io, error))?;
        if self.agent_resource_updates.contains_key(payer) {
            let next = self
                .indexed_resource_patch_bytes
                .checked_sub(resource_patch_bytes(payer)?)
                .ok_or(PagedActionError::Invalid("runtime charge patch counter"))?;
            drop(self.agent_resource_updates.remove(payer));
            self.indexed_resource_patch_bytes = next;
        }
        Ok(())
    }

    /// `read_stock` reads actual latest Agent existence/stock through the real
    /// frame view, charging its lookup before reading; None preserves Skip.
    pub(in crate::world) fn try_charge_indexed_ordinary_module<'source, R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        call: OrdinaryRuntimeCharge<'_>,
        sources: RuntimeChargeSources<'source>,
        read_stock: impl FnOnce(&str) -> Result<Option<&'source ResourceStock>, PagedActionError>,
        maximum: usize,
    ) -> Result<(), Failure>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        if !same {
            let result = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid(
                    "runtime charge Stage control mismatch",
                ))
            });
            let _ = io.record(result);
            return Err(ModuleCallFailureForTarget::Fatal(restore(
                io,
                WorldError::JournalMismatch,
            )));
        }
        let payer = io
            .with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        sources
                            .modules
                            .artifact_owner(&call.manifest.wasm_hash, ctx)
                    })
                })
            })
            .map_err(|error| {
                let actual = if let Some((error, fee)) = io.take_owned_failure() {
                    crate::world::effect_event_stage::StageError::PaidWorld { error, _fee: fee }
                        .into()
                } else if let Some(error) = io.take_failure() {
                    error.into()
                } else {
                    error
                };
                ModuleCallFailureForTarget::Fatal(actual)
            })?;
        let Some(payer) = payer else {
            return Ok(());
        };
        let source_stock = read_stock(payer).map_err(|error| {
            // Preserve the source reader's actual typed cause, even if it did
            // not itself enter a contribution. Do not record a replacement.
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid(
                    "runtime charge source read failed",
                ))
            });
            let actual = if let Some((error, fee)) = io.take_owned_failure() {
                crate::world::effect_event_stage::StageError::PaidWorld { error, _fee: fee }.into()
            } else if let Some(error) = io.take_failure() {
                error.into()
            } else {
                error
            };
            ModuleCallFailureForTarget::Fatal(actual)
        })?;
        let Some(base_stock) = source_stock else {
            return Ok(());
        };
        lookup(io, self.agent_resource_updates.len(), payer)?;
        let stock = self
            .agent_resource_updates
            .get(payer)
            .map_or(base_stock, |patch| &patch.resources);
        io.charge_work_at_depth(32, 0, 2)
            .map_err(|error| ModuleCallFailureForTarget::Fatal(restore(io, error)))?;
        let plan = match plan_runtime_charge(
            Some(RuntimeChargePayer {
                id: payer,
                compute: stock.get(ResourceKind::Data),
                electricity: stock.get(ResourceKind::Electricity),
            }),
            call.input_bytes,
            call.output,
        ) {
            RuntimeChargeDecision::Skip => return Ok(()),
            RuntimeChargeDecision::Insufficient(plan) => {
                let failure = io.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        construct_vm_failure(
                            call.module_id,
                            call.trace_id,
                            ModuleCallErrorCode::PolicyDenied,
                            format_args!(
                                "module runtime fee insufficient payer={} data {}/{} electricity {}/{}",
                                plan.payer.id,
                                plan.payer.compute,
                                plan.compute,
                                plan.payer.electricity,
                                plan.electricity,
                            ),
                            ctx,
                        )
                    })
                })
                .map_err(ModuleCallFailureForTarget::Fatal)?;
                return Err(ModuleCallFailureForTarget::Vm(PaidModuleVm::Diagnostic(
                    failure,
                )));
            }
            RuntimeChargeDecision::Charge(plan) => plan,
        };
        let meta = self.module_event_metadata();
        let prepared = io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !self
                        .indexed_seed_fees
                        .as_ref()
                        .is_some_and(|fees| fees.resources.uses_budget(ctx.memory_budget()))
                        || !self
                            .indexed_allocations
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("runtime charge resource pool"));
                    }

                    let event = ctx.construct_tick_event_parts(
                        meta,
                        WorldEventBodyParts::ModuleRuntimeCharged(ModuleRuntimeChargeEventParts {
                            module_id: call.module_id,
                            trace_id: call.trace_id,
                            payer_agent_id: payer,
                            compute_fee_kind: &ResourceKind::Data,
                            compute_fee_amount: plan.compute,
                            electricity_fee_kind: &ResourceKind::Electricity,
                            electricity_fee_amount: plan.electricity,
                            input_bytes: plan.input_bytes,
                            output_bytes: plan.output_bytes,
                            effect_count: plan.effect_count,
                            emit_count: plan.emit_count,
                        }),
                        maximum,
                    )?;
                    let WorldEventBody::ModuleRuntimeCharged(charge) = &event.value().body else {
                        return Err(PagedActionError::Invalid("runtime charge event"));
                    };
                    // Closed ResourceKind and StockError graphs: fixed numeric/variant
                    // text plus payer text. Fund format growth before the legacy kernel.
                    let diagnostic = add(payer.len(), 512)?;
                    ctx.charge_work(
                        128,
                        diagnostic
                            .checked_mul(8)
                            .ok_or(PagedActionError::Invalid("runtime charge diagnostic work"))?
                            as u64,
                    )?;
                    let error_fee = ctx.memory_budget().reserve(
                        add(
                            size_of::<WorldError>(),
                            add(
                                diagnostic.checked_mul(4).ok_or(PagedActionError::Invalid(
                                    "runtime charge diagnostic allocation",
                                ))?,
                                8,
                            )?,
                        )?,
                        MemoryClass::Ordinary,
                    )?;
                    let count = self.agent_resource_updates.len();
                    // The same actual map lookup above supplies old-row
                    // existence. A row's two-kind Stock has at most one leaf;
                    // the counter includes its retained empty-leaf upper bound.
                    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
                    let probes = (height + 2)
                        .checked_mul(24)
                        .ok_or(PagedActionError::Invalid("runtime charge insertion work"))?;
                    ctx.charge_work(
                        probes as u64,
                        probes
                            .checked_mul(payer.len())
                            .and_then(|n| n.checked_mul(2))
                            .ok_or(PagedActionError::Invalid("runtime charge insertion work"))?
                            as u64,
                    )?;
                    let patch_bytes = next_resource_patch_bytes(
                        self.indexed_resource_patch_bytes,
                        self.agent_resource_updates.contains_key(payer),
                        payer,
                    )
                    .map_err(PagedActionError::World)?;
                    ctx.charge_work(stock.amounts.len() as u64 + 1, payer.len() as u64)?;
                    let mut bytes = add(
                        tree::<String, crate::state::CommandAgentResourceUpdate>(add(count, 1)?)?,
                        patch_bytes,
                    )?;
                    // Two resource kinds exhaust the enum. These bounds include both
                    // treasury lookups and the eventual two in-place inserts.
                    let _: fn(ResourceKind) = |kind| match kind {
                        ResourceKind::Data | ResourceKind::Electricity => (),
                    };
                    ctx.charge_work(128, 0)?;
                    bytes = add(bytes, tree::<ResourceKind, i64>(2)?)?;
                    if bytes > maximum {
                        return Err(PagedActionError::Invalid("runtime charge field bound"));
                    }
                    let replacement = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    let temporary = ctx
                        .memory_budget()
                        .reserve(tree::<ResourceKind, i64>(2)?, MemoryClass::Ordinary)?;
                    let mut resources = stock.clone();
                    let updates =
                        match incremental_module_fee::prepare_balances(
                            charge,
                            &mut resources,
                            |kind| {
                                self.resource_updates
                                    .get(&kind)
                                    .copied()
                                    .or_else(|| sources.treasury.get(&kind).copied())
                            },
                        ) {
                            Ok(updates) => updates,
                            Err(error) => {
                                let WorldError::ResourceBalanceInvalid { reason } = &error else {
                                    return Err(PagedActionError::Invalid(
                                        "runtime charge business variant",
                                    ));
                                };
                                ctx.charge_work(
                                    2,
                                    reason.len().checked_mul(20).ok_or(
                                        PagedActionError::Invalid("runtime charge error work"),
                                    )? as u64,
                                )?;
                                let diagnostic = construct_vm_failure(
                                    call.module_id,
                                    call.trace_id,
                                    ModuleCallErrorCode::PolicyDenied,
                                    format_args!("module runtime fee apply failed: {error:?}"),
                                    ctx,
                                )?;
                                drop(error);
                                drop(error_fee);
                                return Ok(Err(PaidModuleVm::Diagnostic(diagnostic)));
                            }
                        };
                    let ready = ReadyCharge {
                        payer: payer.to_owned(),
                        update: crate::state::CommandAgentResourceUpdate {
                            resources,
                            last_active: self.now,
                        },
                        treasury: updates,
                        replacement,
                        temporary,
                        patch_bytes,
                    };
                    drop(error_fee);
                    Ok(Ok((ready, event)))
                })
            })
        });
        let (ready, event) = match prepared.map_err(ModuleCallFailureForTarget::Fatal)? {
            Ok(ready) => ready,
            Err(vm) => return Err(ModuleCallFailureForTarget::Vm(vm)),
        };
        self.append_indexed_module_charge_using(io, event, move |stage, _| {
            ready.install(stage);
            Ok(())
        })
        .map_err(ModuleCallFailureForTarget::Fatal)?;
        Ok(())
    }
}

pub(in crate::world) struct ModuleInstanceFeeSources<'a> {
    pub(in crate::world) treasury: &'a BTreeMap<ResourceKind, i64>,
    pub(in crate::world) read_stock:
        &'a dyn Fn(&str) -> Result<Option<&'a ResourceStock>, PagedActionError>,
    pub(in crate::world) maximum: usize,
}
/// Private field preparation, not action admission. Stock loans last only
/// through the owned fee preparation, before any mutable field preparation.
pub(in crate::world) trait ModuleInstancePreparation<'world> {
    fn stock(&self, id: &str) -> Result<Option<&ResourceStock>, PagedActionError>;
    fn prepare_fields(
        &mut self,
        stage: &TrustedCommandStage<'world>,
        event: &crate::WorldEvent,
    ) -> Result<(), PagedActionError>;
    fn apply_fields(
        &mut self,
        stage: &mut TrustedCommandStage<'world>,
        body: &WorldEventBody,
    ) -> Result<(), PagedActionError>;
}
struct ClosureInstancePreparation<'a, F, G> {
    read_stock: &'a dyn Fn(&str) -> Result<Option<&'a ResourceStock>, PagedActionError>,
    prepare: Option<F>,
    apply: Option<G>,
}
impl<'world, F, G> ModuleInstancePreparation<'world> for ClosureInstancePreparation<'_, F, G>
where
    F: FnOnce(&TrustedCommandStage<'world>, &crate::WorldEvent) -> Result<(), PagedActionError>,
    G: FnOnce(&mut TrustedCommandStage<'world>, &WorldEventBody) -> Result<(), PagedActionError>,
{
    fn stock(&self, id: &str) -> Result<Option<&ResourceStock>, PagedActionError> {
        (self.read_stock)(id)
    }
    fn prepare_fields(
        &mut self,
        stage: &TrustedCommandStage<'world>,
        event: &crate::WorldEvent,
    ) -> Result<(), PagedActionError> {
        self.prepare
            .take()
            .expect("instance preparation called once")(stage, event)
    }
    fn apply_fields(
        &mut self,
        stage: &mut TrustedCommandStage<'world>,
        body: &WorldEventBody,
    ) -> Result<(), PagedActionError> {
        self.apply.take().expect("instance application called once")(stage, body)
    }
}
// The module action uses its original single-kind fee policy. Only the
// concrete private resource-patch transport is shared with runtime charging.
impl<'world> TrustedCommandStage<'world> {
    #[cfg(test)]
    pub(in crate::world) fn indexed_lifecycle_fields_for_test(
        &self,
    ) -> (
        &BTreeMap<String, crate::state::CommandAgentResourceUpdate>,
        &BTreeMap<ResourceKind, i64>,
        &[crate::WorldEvent],
    ) {
        (
            &self.agent_resource_updates,
            &self.resource_updates,
            &self.events,
        )
    }

    /// Resolve the current payer stock without constructing the fee update.
    /// This is the original install/upgrade pre-proposal affordability phase;
    /// the actual debit and treasury patch still occur at the lifecycle tail.
    pub(in crate::world) fn current_module_action_fee_stock<'a, R, W, C>(
        &'a self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        agent_id: &str,
        base: Option<&'a ResourceStock>,
    ) -> Result<Option<&'a ResourceStock>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "module action fee Stage control mismatch",
                        ));
                    }
                    ctx.charge_work(
                        2,
                        (size_of::<ResourceStock>()
                            + size_of::<BTreeMap<String, crate::state::CommandAgentResourceUpdate>>(
                            )) as u64,
                    )?;
                    if !self
                        .indexed_seed_fees
                        .as_ref()
                        .is_some_and(|fees| fees.resources.uses_budget(ctx.memory_budget()))
                        || !self
                            .indexed_allocations
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("module action fee resource pool"));
                    }
                    let count = self.agent_resource_updates.len();
                    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
                    let probes = (height + 2)
                        .checked_mul(12)
                        .ok_or(PagedActionError::Invalid("module action fee stock lookup"))?;
                    let bytes = probes
                        .checked_mul(agent_id.len())
                        .and_then(|n| n.checked_mul(2))
                        .ok_or(PagedActionError::Invalid("module action fee stock lookup"))?;
                    ctx.charge_work(probes as u64, bytes as u64)?;
                    Ok(base.map(|stock| {
                        self.agent_resource_updates
                            .get(agent_id)
                            .map_or(stock, |patch| &patch.resources)
                    }))
                })
            })
        })
    }

    pub(in crate::world) fn append_indexed_module_instance_with_fee<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: oasis7_world_state::control_page_cbor::OwnedTickEvent,
        sources: ModuleInstanceFeeSources<'_>,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let mut preparation = ClosureInstancePreparation {
            read_stock: sources.read_stock,
            prepare: Some(precheck),
            apply: Some(apply),
        };
        self.append_indexed_module_instance_preparing(
            io,
            action_id,
            event,
            sources.treasury,
            sources.maximum,
            &mut preparation,
        )
    }

    pub(in crate::world) fn append_indexed_module_instance_preparing<R, W, C, P>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: oasis7_world_state::control_page_cbor::OwnedTickEvent,
        treasury: &BTreeMap<ResourceKind, i64>,
        maximum: usize,
        preparation: &mut P,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        P: ModuleInstancePreparation<'world>,
    {
        let prepared = std::cell::RefCell::new(None);
        let preparation = std::cell::RefCell::new(preparation);
        self.append_indexed_module_instance_event_using(
            io,
            action_id,
            event,
            |stage, event| {
                let WorldEventBody::Domain(body) = &event.body else {
                    return Err(PagedActionError::Invalid("module action fee domain"));
                };
                let request = oasis7_world_state::state::module_instance_transition::ModuleInstanceRequest::try_from_event(body)
                    .ok_or(PagedActionError::Invalid("module action fee request"))?;
                let (agent_id, fee_kind, fee_amount) = request.actor_fee();
                let ready = {
                    let source = preparation.borrow();
                    stage.prepare_indexed_module_action_fee_patch(
                        io,
                        oasis7_world_state::state::module_instance_transition::ModuleActionFeeRequest {
                            agent_id, fee_kind, fee_amount, now: stage.now,
                        },
                        |payer| source.stock(payer),
                        treasury,
                        maximum,
                    )?
                };
                // No stock borrow escapes the owned fee plan. The next loan
                // can update activity/mailboxes in this same actual Frame.
                preparation.borrow_mut().prepare_fields(stage, event)?;
                *prepared.borrow_mut() = Some(ready);
                Ok(())
            },
            |stage, body| {
                prepared.borrow_mut().take().expect("module fee prechecked").install(stage);
                preparation.borrow_mut().apply_fields(stage, body)
            },
        )
    }

    fn prepare_indexed_module_action_fee_patch<'source, R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        request: oasis7_world_state::state::module_instance_transition::ModuleActionFeeRequest<'_>,
        read_stock: impl FnOnce(&str) -> Result<Option<&'source ResourceStock>, PagedActionError>,
        treasury: &BTreeMap<ResourceKind, i64>,
        maximum: usize,
    ) -> Result<ReadyCharge, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        use oasis7_world_state::state::module_instance_transition::{
            ModuleActionFeeFailure, ModuleActionFeeWork, prepare_module_action_fee_plan,
        };
        let mut selected = None;
        let planned = prepare_module_action_fee_plan(
            request,
            |phase| {
                let (visits, bytes) = match phase {
                    ModuleActionFeeWork::ValidateAmount => (1, size_of::<i64>()),
                    ModuleActionFeeWork::ReadResourceStockMetadata => {
                        (1, size_of::<ResourceStock>())
                    }
                    ModuleActionFeeWork::ReadResourceStock { entries } => {
                        let height = (usize::BITS - entries.max(1).leading_zeros()) as usize;
                        let visits = add(mul_action(height + 2, 12)?, 32)?;
                        (visits, mul_action(visits, 2 * size_of::<ResourceKind>())?)
                    }
                    ModuleActionFeeWork::UpdateLastActive => (1, size_of::<u64>()),
                };
                io.charge_work_at_depth(visits as u64, bytes as u64, 1)
                    .map_err(|error| restore(io, error))
            },
            |payer| {
                let Some(base) = read_stock(payer)? else {
                    return Ok(None);
                };
                io.charge_work_at_depth(
                    1,
                    size_of::<BTreeMap<String, crate::state::CommandAgentResourceUpdate>>() as u64,
                    1,
                )
                .map_err(|error| restore(io, error))?;
                lookup(io, self.agent_resource_updates.len(), payer).map_err(|failure| {
                    match failure {
                        ModuleCallFailureForTarget::Fatal(error) => error,
                        ModuleCallFailureForTarget::Vm(_) => {
                            PagedActionError::Invalid("module action fee lookup classification")
                        }
                    }
                })?;
                let stock = self
                    .agent_resource_updates
                    .get(payer)
                    .map_or(base, |patch| &patch.resources);
                selected = Some(stock);
                Ok(Some(stock))
            },
            |kind| {
                let _: fn(ResourceKind) = |kind| match kind {
                    ResourceKind::Data | ResourceKind::Electricity => (),
                };
                io.charge_work_at_depth(
                    64,
                    (4 * size_of::<ResourceKind>() + 2 * size_of::<i64>()) as u64,
                    1,
                )
                .map_err(|error| restore(io, error))?;
                Ok(self
                    .resource_updates
                    .get(&kind)
                    .copied()
                    .or_else(|| treasury.get(&kind).copied())
                    .unwrap_or(0))
            },
        )?;
        let plan = match planned {
            Ok(plan) => plan,
            Err(failure) => {
                return io.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| reject_module_action_fee(failure, maximum, ctx))
                    })
                });
            }
        };
        let stock = selected.ok_or(PagedActionError::Invalid("module action fee stock missing"))?;
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(4, size_of::<ResourceStock>() as u64)?;
                    if !self
                        .indexed_seed_fees
                        .as_ref()
                        .is_some_and(|fees| fees.resources.uses_budget(ctx.memory_budget()))
                        || !self
                            .indexed_allocations
                            .as_ref()
                            .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("module action fee resource pool"));
                    }
                    let count = self.agent_resource_updates.len();
                    let height = (usize::BITS - count.max(1).leading_zeros()) as usize;
                    let probes = mul_action(height + 2, 24)?;
                    ctx.charge_work(
                        probes as u64,
                        mul_action(mul_action(probes, plan.agent_id.len())?, 2)? as u64,
                    )?;
                    let patch_bytes = next_resource_patch_bytes(
                        self.indexed_resource_patch_bytes,
                        self.agent_resource_updates.contains_key(plan.agent_id),
                        plan.agent_id,
                    )
                    .map_err(PagedActionError::World)?;
                    let bytes = add(
                        tree::<String, crate::state::CommandAgentResourceUpdate>(add(count, 1)?)?,
                        add(patch_bytes, tree::<ResourceKind, i64>(2)?)?,
                    )?;
                    if bytes > maximum {
                        return Err(PagedActionError::Invalid("module action fee field bound"));
                    }
                    ctx.charge_work(
                        128,
                        add(
                            plan.agent_id.len(),
                            mul_action(stock.amounts.len(), size_of::<(ResourceKind, i64)>())?,
                        )? as u64,
                    )?;
                    let replacement = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                    let temporary = ctx
                        .memory_budget()
                        .reserve(tree::<ResourceKind, i64>(2)?, MemoryClass::Ordinary)?;
                    let mut resources = stock.clone();
                    let mut updates = BTreeMap::new();
                    if let Some(balance) = plan.treasury_after {
                        if let Err(error) = resources.remove(plan.fee_kind, plan.fee_amount) {
                            return reject_module_action_fee(
                                ModuleActionFeeFailure::Debit {
                                    agent_id: plan.agent_id,
                                    kind: plan.fee_kind,
                                    amount: plan.fee_amount,
                                    error,
                                },
                                maximum,
                                ctx,
                            );
                        }
                        updates.insert(plan.fee_kind, balance);
                    }
                    Ok(ReadyCharge {
                        payer: plan.agent_id.to_owned(),
                        update: crate::state::CommandAgentResourceUpdate {
                            resources,
                            last_active: plan.last_active,
                        },
                        treasury: updates,
                        replacement,
                        temporary,
                        patch_bytes,
                    })
                })
            })
        })
    }
}
fn mul_action(a: usize, b: usize) -> Result<usize, PagedActionError> {
    a.checked_mul(b)
        .ok_or(PagedActionError::Invalid("module action fee arithmetic"))
}
struct FeeText<'a> {
    value: &'a mut String,
    bound: usize,
}
impl std::fmt::Write for FeeText<'_> {
    fn write_str(&mut self, value: &str) -> std::fmt::Result {
        if self
            .value
            .len()
            .checked_add(value.len())
            .is_none_or(|n| n > self.bound)
        {
            return Err(std::fmt::Error);
        }
        self.value.push_str(value);
        Ok(())
    }
}
fn reject_module_action_fee<T, C: FnMut() -> bool>(
    failure: oasis7_world_state::state::module_instance_transition::ModuleActionFeeFailure<'_>,
    maximum: usize,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<T, PagedActionError> {
    use oasis7_world_state::state::module_instance_transition::ModuleActionFeeFailure;
    ctx.qualify_owned_control_allocations()?;
    let bound = failure
        .maximum_display_bytes()
        .ok_or(PagedActionError::Invalid(
            "module action fee diagnostic length",
        ))?;
    let bytes = add(size_of::<WorldError>(), bound)?;
    if bytes > maximum {
        return Err(PagedActionError::Invalid(
            "module action fee diagnostic maximum",
        ));
    }
    // Render reads the closed diagnostic source and writes the destination;
    // separately admit the retained String's eventual destruction work.
    ctx.charge_work(
        add(bound, 32)? as u64,
        add(size_of::<WorldError>(), mul_action(bound, 2)?)? as u64,
    )?;
    ctx.charge_work(1, bound as u64)?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut value = String::with_capacity(bound);
    if value.capacity() != bound {
        return Err(PagedActionError::Invalid(
            "module action fee diagnostic capacity",
        ));
    }
    std::fmt::write(
        &mut FeeText {
            value: &mut value,
            bound,
        },
        format_args!("{failure}"),
    )
    .map_err(|_| PagedActionError::Invalid("module action fee diagnostic format"))?;
    let error = match failure {
        ModuleActionFeeFailure::AgentNotFound { .. } => {
            WorldError::AgentNotFound { agent_id: value }
        }
        ModuleActionFeeFailure::NegativeAmount { .. } | ModuleActionFeeFailure::Debit { .. } => {
            WorldError::ResourceBalanceInvalid { reason: value }
        }
    };
    Err(crate::world::effect_event_stage::StageError::PaidWorld { error, _fee: fee }.into())
}

#[path = "capability_authorization_native_actor_stocks.rs"]
mod native_actor_stocks;
pub(in crate::world) use native_actor_stocks::{
    ContractActorStockSource, NativeActorStock, PreparedNativeActorStocks, PreparedWarStock,
};

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_module_charge_tests.rs"]
mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_module_action_fee_tests.rs"]
mod action_fee_tests;
