//! Complete paid post-event route segment under the enclosing atomic Frame.
//! No error may be finished or installed as a successful route/Ready.
use super::{
    event_input::{EventInputCache, EventInputRequest},
    module_failure,
};
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, ModuleCallFailureForTarget, ModulePreparationFailure,
    ModuleVmFailureView, PaidModuleBusinessError, PaidModuleVm, RawCommandWorker,
    TrustedCommandStage, execute_module_call_for_target_with_trace,
    module_target::{PaidModuleCallTarget, PaidModuleSources},
};
use crate::world::module_runtime::{ModuleSelectionSources, collect_paid_module_invocations};
use crate::world::module_runtime_labels::event_kind_label;
use crate::world::paged_actions::{
    PagedActionError, commands::authorization::json::world_event_json,
};
use crate::world::paid_rule_preparation::PaidRulePreparation;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_wasm_router::{
    PrepareFailure, prepare_subscriptions_with_hooks,
    prepared_module_subscribes_to_event_with_hooks,
};
use oasis7_world_state::control_page_cbor::{
    ModuleCallFailureParts, OwnedTickEvent, TickEventMeta, WorldEventBodyParts,
};

pub(super) struct EventRouteSources<'a> {
    pub(super) selection: ModuleSelectionSources<'a>,
    pub(super) modules: PaidModuleSources<'a>,
}
impl<'a> EventRouteSources<'a> {
    fn modules(&self) -> PaidModuleSources<'a> {
        let source = &self.modules;
        PaidModuleSources {
            registry: source.registry,
            world_manifest: source.world_manifest,
            artifacts: source.artifacts,
            artifact_owners: source.artifact_owners,
            capabilities: source.capabilities,
            policies: source.policies,
            treasury: source.treasury,
            read_stock: source.read_stock,
        }
    }
}
pub(super) struct EventRouteRequest {
    pub(super) source: OwnedTickEvent,
    pub(super) product_validation_event_id_era: Option<u64>,
    pub(super) maximum: usize,
}
/// Native whole-tick failure installs nothing. Preserve the original error
/// and Hot failure-audit DATA at the pre-route allocator, not partial suffix IDs.
pub(super) struct PaidEventRouteVmFailure {
    pub(super) error: PaidModuleVm,
    pub(super) audit: OwnedTickEvent,
}
pub(super) enum EventRouteFailure {
    Fatal(PagedActionError),
    Business(PaidModuleBusinessError),
    Vm(oasis7_proto::memory_budget::ReservedValue<Box<PaidEventRouteVmFailure>>),
}
impl From<PagedActionError> for EventRouteFailure {
    fn from(error: PagedActionError) -> Self {
        Self::Fatal(error)
    }
}

pub(super) fn run_event_route<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &EventRouteSources<'_>,
    request: EventRouteRequest,
    worker: &mut RawCommandWorker<'_>,
) -> Result<usize, EventRouteFailure>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let result = run_event_route_inner(stage, control, sources, request, worker);
    if result.is_err() {
        // Preserve the returned funded business/VM owner. This local marker
        // only makes the actual pre-seal Frame unusable; an existing typed
        // admission/control first cause remains sticky and is never replaced.
        let _ = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|_| {
                    Err::<(), PagedActionError>(PagedActionError::Invalid(
                        "post-event route aborted",
                    ))
                })
            })
        });
    }
    result
}

fn run_event_route_inner<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: &EventRouteSources<'_>,
    request: EventRouteRequest,
    worker: &mut RawCommandWorker<'_>,
) -> Result<usize, EventRouteFailure>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    stage.check_indexed_control(control)?;
    // These are the allocator/time of Hot's outer World after a failed
    // route-local candidate is dropped. The routed event can be historical.
    let before_route = stage.current_event_metadata(None);
    let audit_id = before_route.id;
    let audit_time = before_route.time;
    stage.begin_indexed_module_route(control)?;
    let source = &request.source;
    let maximum = request.maximum;
    let (event_kind, json) = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(1, 0)?;
                if !source.uses_budget(ctx.memory_budget()) {
                    return Err(PagedActionError::Invalid("event route source pool"));
                }
                let event_kind = event_kind_label(&source.value().body);
                // Original full event JSON is produced even for an empty inventory.
                let json = world_event_json(source.value(), maximum, ctx)
                    .map_err(|error| error.into_fatal())?;
                Ok::<_, PagedActionError>((event_kind, json))
            })
        })
    })?;
    let selected = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    match collect_paid_module_invocations(
                        ModuleSelectionSources {
                            registry: sources.selection.registry,
                            instances: sources.selection.instances,
                            installed_targets: sources.selection.installed_targets,
                        },
                        maximum,
                        ctx,
                    ) {
                        Ok(rows) => Ok(Ok(rows)),
                        Err(ModulePreparationFailure::Business(error)) => Ok(Err(error)),
                        Err(ModulePreparationFailure::Fatal(error)) => Err(error),
                    }
                })
            })
        })?
        .map_err(EventRouteFailure::Business)?;
    let mut input_cache = EventInputCache::new(source, sources.modules.world_manifest);
    control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                let visits = selected
                    .invocations()
                    .len()
                    .checked_add(1)
                    .ok_or(PagedActionError::Invalid("event route iteration"))?;
                ctx.charge_work(visits as u64, 0)?;
                Ok::<_, PagedActionError>(())
            })
        })
    })?;
    let mut invoked = 0usize;
    for invocation in selected.invocations() {
        let subscribed = {
            let mut hooks = PaidRulePreparation::new(control, worker);
            let prepared = match prepare_subscriptions_with_hooks(
                &invocation.manifest.subscriptions,
                &invocation.manifest.module_id,
                &mut hooks,
            ) {
                Ok(prepared) => prepared,
                Err(PrepareFailure::Control(error)) => return Err(EventRouteFailure::Fatal(error)),
                Err(PrepareFailure::Domain(error)) => {
                    let error =
                        control.with_io(|tx, _, _, ctx| {
                            tx.contribute(|_| {
                                ctx.contribute(|ctx| {
                                    module_failure::construct_module_business_error(
                            module_failure::ModuleBusinessErrorParts::ModuleChangeInvalid {
                                prefix: "", value: error.message(),
                            }, ctx,
                        )
                                })
                            })
                        })?;
                    return Err(EventRouteFailure::Business(error));
                }
            };
            prepared_module_subscribes_to_event_with_hooks(
                &prepared,
                event_kind,
                json.value(),
                &mut hooks,
            )?
        };
        if !subscribed {
            continue;
        }
        let (trace, input) = input_cache.prepare(
            stage,
            control,
            EventInputRequest {
                module_id: invocation.module_id,
                instance_id: invocation.instance_id,
                manifest: invocation.manifest,
                product_validation_event_id_era: request.product_validation_event_id_era,
            },
            maximum,
        )?;
        let result = {
            let mut target = PaidModuleCallTarget::new(stage, control, sources.modules(), maximum)?;
            execute_module_call_for_target_with_trace(
                &mut target,
                invocation.module_id,
                invocation.instance_id,
                invocation.manifest,
                trace,
                input,
                worker,
            )
        };
        match result {
            Ok((_trace, _output)) => {
                invoked = invoked
                    .checked_add(1)
                    .ok_or(PagedActionError::Invalid("event invocation count"))?;
            }
            Err(ModuleCallFailureForTarget::Fatal(error)) => {
                return Err(EventRouteFailure::Fatal(error));
            }
            Err(ModuleCallFailureForTarget::Vm(error)) => {
                // Actual error owner remains alive while its audit strings
                // and header are admitted/constructed. This is failure DATA;
                // the enclosing failed Frame cannot publish or become Ready.
                let audit = control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            ctx.construct_tick_event_parts(
                                TickEventMeta {
                                    id: audit_id,
                                    time: audit_time,
                                    caused_by: None,
                                },
                                WorldEventBodyParts::ModuleCallFailed(
                                    ModuleCallFailureParts::borrow_fields(error.failure()),
                                ),
                                maximum,
                            )
                            .map_err(PagedActionError::from)
                        })
                    })
                })?;
                // Fund the actual boxed failure root before allocation while
                // both existing graph owners still hold their reservations.
                // The outer reservation drops after Box and its child owners.
                let failure = control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| pack_vm_failure(error, audit, maximum, ctx))
                })?;
                return Err(EventRouteFailure::Vm(failure));
            }
        }
    }
    stage.finish_indexed_module_route(control)?;
    Ok(invoked)
}

/// Only this same-pool constructor allocates the failure root. Child owners
/// remain whole inside the contribution on every early return or unwind.
fn pack_vm_failure<C: FnMut() -> bool>(
    error: PaidModuleVm,
    audit: OwnedTickEvent,
    maximum: usize,
    ctx: &mut oasis7_world_state::control_page_cbor::ControlPageContext<'_, C>,
) -> Result<
    oasis7_proto::memory_budget::ReservedValue<Box<PaidEventRouteVmFailure>>,
    PagedActionError,
> {
    ctx.contribute(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let bytes = std::mem::size_of::<PaidEventRouteVmFailure>();
        if bytes > maximum {
            return Err(PagedActionError::Invalid("event failure root maximum"));
        }
        ctx.charge_work(1, bytes as u64)?;
        let fee = ctx
            .memory_budget()
            .reserve(bytes, oasis7_proto::memory_budget::MemoryClass::Ordinary)?;
        Ok(fee.retain(Box::new(PaidEventRouteVmFailure { error, audit })))
    })
}

#[cfg(test)]
#[path = "paged_tick_event_failure_tests.rs"]
mod failure_tests;

#[cfg(test)]
#[path = "paged_tick_event_route_tests.rs"]
mod tests;
