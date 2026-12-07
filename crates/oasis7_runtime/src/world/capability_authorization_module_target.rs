//! The indexed adapter of the original shared module interpreter.
//! Sources are actual borrowed latest views, not registration or invocation
//! authority. The owning caller must preserve its original publish/drop
//! boundary; this adapter does not create a Factory or public-call savepoint.
use super::module_charge::{OrdinaryRuntimeCharge, RuntimeChargeSources};
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, ModuleBusinessErrorParts,
    ModuleCallFailureForTarget, ModuleCallFaultOf, ModuleCallTarget, ModulePreparationFailure,
    ModulePreparationFaultOf, ModuleVmFailureView, OrdinaryRawModuleInput, PaidModuleBusinessError,
    PaidModuleVm, PreparedPolicyCall, RawCommandWorker, TrustedCommandStage, World,
    construct_module_business_error, construct_vm_failure,
};
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::{
    manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest},
    module_failure::construct_hash_business_error,
    policy_input::{PolicyHookInput, PolicyInputContext, prepare_policy_hook_input},
};
use crate::{CapabilityGrant, Manifest, PolicySet};
use oasis7_agent_api::{world_action::ResourceKind, world_resource::ResourceStock};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    ModuleCallErrorCode, ModuleEffectIntent, ModuleManifest, ModuleOutput, ModuleRegistry,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, EffectIntentParts, ModuleCallFailureParts, ModuleEmitEventParts,
    ModuleStateUpdateParts, OwnedTickEffectIntent, OwnedTickModuleManifest, PaidModuleOutput,
    TickEventMeta, WorldEventBodyParts,
};
use std::{collections::BTreeMap, mem::size_of, sync::Arc};

pub(in crate::world) struct PaidModuleSources<'a> {
    pub(in crate::world) registry: &'a ModuleRegistry,
    pub(in crate::world) world_manifest: &'a Manifest,
    pub(in crate::world) artifacts: &'a BTreeMap<String, Arc<[u8]>>,
    pub(in crate::world) artifact_owners: &'a BTreeMap<String, String>,
    pub(in crate::world) capabilities: &'a BTreeMap<String, CapabilityGrant>,
    pub(in crate::world) policies: &'a PolicySet,
    pub(in crate::world) treasury: &'a BTreeMap<ResourceKind, i64>,
    /// The real frame's budgeted reader, including current Agent existence.
    /// A registration must invalidate an older Stage resource patch before
    /// publishing that new Agent generation to this view.
    pub(in crate::world) read_stock:
        &'a dyn Fn(&str) -> Result<Option<&'a ResourceStock>, PagedActionError>,
}

pub(in crate::world) struct PaidModuleCallTarget<
    'call,
    'world,
    'io,
    'parent,
    'ctx,
    'source,
    R: MerkleNodeReader,
    W,
    C,
> {
    stage: &'call mut TrustedCommandStage<'world>,
    control: &'call IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    sources: PaidModuleSources<'source>,
    maximum_owned: usize,
    _fee: MemoryReservation,
}

fn lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    count: usize,
    key: &str,
) -> Result<(), PagedActionError> {
    let height = usize::BITS as usize - count.max(1).leading_zeros() as usize;
    let visits = (height + 2)
        .checked_mul(12)
        .ok_or(PagedActionError::Invalid("module source lookup work"))?;
    let bytes = visits
        .checked_mul(key.len())
        .and_then(|n| n.checked_mul(2))
        .ok_or(PagedActionError::Invalid("module source lookup bytes"))?;
    ctx.charge_work_at_depth(visits as u64, bytes as u64, 1)?;
    Ok(())
}

impl<'call, 'world, 'io, 'parent, 'ctx, 'source, R, W, C>
    PaidModuleCallTarget<'call, 'world, 'io, 'parent, 'ctx, 'source, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(in crate::world) fn new(
        stage: &'call mut TrustedCommandStage<'world>,
        control: &'call IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        sources: PaidModuleSources<'source>,
        maximum_owned: usize,
    ) -> Result<Self, PagedActionError> {
        let same = matches!(stage.control, CommandControl::Indexed(actual)
            if std::ptr::addr_eq(actual, control as &dyn CommandEffectBackend));
        let fee = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "module target Stage control mismatch",
                        ));
                    }
                    Ok(ctx
                        .memory_budget()
                        .reserve(size_of::<Self>(), MemoryClass::Ordinary)?)
                })
            })
        })?;
        Ok(Self {
            stage,
            control,
            sources,
            maximum_owned,
            _fee: fee,
        })
    }

    fn append(&mut self, body: WorldEventBodyParts<'_>) -> Result<u64, PagedActionError> {
        let (id, _, _) =
            World::preview_next_event_id(self.stage.next_event_id, self.stage.next_event_id_era);
        let meta = TickEventMeta {
            id,
            time: self.stage.now,
            caused_by: None,
        };
        let event = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.construct_tick_event_parts(meta, body, self.maximum_owned)
                    .map_err(PagedActionError::from)
            })
        })?;
        self.stage.append_indexed_module_event(self.control, event)
    }
}

impl<R, W, C> ModuleCallTarget for PaidModuleCallTarget<'_, '_, '_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    type Output = PaidModuleOutput;
    type Backend<'backend> = RawCommandWorker<'backend>;
    type Manifest = OwnedTickModuleManifest;
    type Hash = ReservedValue<String>;
    type Intent = OwnedTickEffectIntent;
    type Scratch = MemoryReservation;
    type Input = ReservedValue<Vec<u8>>;
    type VmFailure = PaidModuleVm;
    type BusinessFailure = PaidModuleBusinessError;
    type FatalError = PagedActionError;

    fn reserve_module_call_scratch(
        &mut self,
        count: usize,
        element_bytes: usize,
    ) -> Result<Self::Scratch, Self::FatalError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let bytes = count
                        .checked_mul(element_bytes)
                        .ok_or(PagedActionError::Invalid("module scratch allocation"))?;
                    let visits = (count as u64)
                        .checked_add(1)
                        .ok_or(PagedActionError::Invalid("module scratch work"))?;
                    ctx.charge_work(visits, 0)?;
                    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
                })
            })
        })
    }

    fn active_manifest_for_call(
        &self,
        module_id: &str,
    ) -> Result<Self::Manifest, ModulePreparationFaultOf<Self>> {
        let outcome = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(
                        |ctx| -> Result<
                            Result<Self::Manifest, Self::BusinessFailure>,
                            PagedActionError,
                        > {
                            ctx.qualify_owned_control_allocations()?;
                            lookup(ctx, self.sources.registry.active.len(), module_id)?;
                            let Some(version) = self.sources.registry.active.get(module_id) else {
                                return Ok(Err(construct_module_business_error(
                                    ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: "module not active ",
                                        value: module_id,
                                    },
                                    ctx,
                                )?));
                            };
                            let length = module_id
                                .len()
                                .checked_add(1)
                                .and_then(|n| n.checked_add(version.len()))
                                .ok_or(PagedActionError::Invalid("module registry key length"))?;
                            ctx.charge_work(3, length as u64)?;
                            // The original key constructor formats two &str
                            // values and one separator. Fund its qualified
                            // String growth overlap, then retain actual capacity.
                            let peak = length
                                .max(8)
                                .checked_mul(3)
                                .and_then(|n| n.checked_add(size_of::<String>()))
                                .ok_or(PagedActionError::Invalid("module registry key phase"))?;
                            let mut phase =
                                ctx.memory_budget().reserve(peak, MemoryClass::Ordinary)?;
                            let key = ModuleRegistry::record_key(module_id, version);
                            let retained = size_of::<String>().checked_add(key.capacity()).ok_or(
                                PagedActionError::Invalid("module registry key allocation"),
                            )?;
                            let fee = phase.split(retained).map_err(|_| {
                                PagedActionError::Invalid("module registry key capacity")
                            })?;
                            let key = fee.retain(key);
                            drop(phase);
                            lookup(ctx, self.sources.registry.records.len(), key.as_str())?;
                            let Some(record) = self.sources.registry.records.get(key.as_str())
                            else {
                                return Ok(Err(construct_module_business_error(
                                    ModuleBusinessErrorParts::ModuleChangeInvalid {
                                        prefix: "module record missing ",
                                        value: key.as_str(),
                                    },
                                    ctx,
                                )?));
                            };
                            Ok(Ok(ctx.clone_tick_module_manifest_graph(
                                &record.manifest,
                                self.maximum_owned,
                            )?))
                        },
                    )
            })
        });
        match outcome {
            Ok(Ok(manifest)) => Ok(manifest),
            Ok(Err(error)) => Err(ModulePreparationFailure::Business(error)),
            Err(error) => Err(ModulePreparationFailure::Fatal(error)),
        }
    }

    fn current_manifest_hash_for_call(&self) -> Result<Self::Hash, ModulePreparationFaultOf<Self>> {
        let outcome = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(
                    |ctx| -> Result<Result<Self::Hash, Self::BusinessFailure>, PagedActionError> {
                        match hash_manifest(
                            ManifestHashSource::World(self.sources.world_manifest),
                            ctx,
                        )? {
                            ManifestHashOutcome::Hash(hash) => Ok(Ok(hash)),
                            ManifestHashOutcome::Codec(codec) => {
                                let error = construct_hash_business_error(&codec, ctx)?;
                                error.admit_debug(ctx)?;
                                Ok(Err(error))
                            }
                        }
                    },
                )
            })
        });
        match outcome {
            Ok(Ok(hash)) => Ok(hash),
            Ok(Err(error)) => Err(ModulePreparationFailure::Business(error)),
            Err(error) => Err(ModulePreparationFailure::Fatal(error)),
        }
    }

    fn state_time_for_call(&self) -> u64 {
        self.stage.now
    }
    fn journal_height_for_call(&self) -> u64 {
        self.stage.journal_height_for_route()
    }

    fn call_module_raw_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        input: Self::Input,
        manifest: &ModuleManifest,
        sandbox: &mut Self::Backend<'_>,
    ) -> Result<Self::Output, ModuleCallFaultOf<Self>> {
        self.stage.call_indexed_ordinary_module_raw(
            self.control,
            OrdinaryRawModuleInput {
                module_id,
                trace_id,
                bytes: input.as_slice(),
                manifest,
            },
            self.sources.artifacts,
            sandbox,
        )
    }

    fn module_call_failed_for_call(
        &mut self,
        failure: &Self::VmFailure,
    ) -> Result<(), Self::FatalError> {
        let value = failure.failure();
        self.append(WorldEventBodyParts::ModuleCallFailed(
            ModuleCallFailureParts {
                module_id: &value.module_id,
                trace_id: &value.trace_id,
                code: &value.code,
                detail: &value.detail,
            },
        ))?;
        Ok(())
    }

    fn module_call_rejected_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        code: ModuleCallErrorCode,
        detail: std::fmt::Arguments<'_>,
    ) -> Result<Self::VmFailure, Self::FatalError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                construct_vm_failure(module_id, trace_id, code, detail, ctx)
                    .map(PaidModuleVm::Diagnostic)
            })
        })
    }

    fn prepare_policy_hook_input_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        policy_module_id: &str,
        manifest: &ModuleManifest,
        effect: &ModuleEffectIntent,
        resolved_cap_ref: &str,
    ) -> Result<PreparedPolicyCall<Self::Input>, ModuleCallFaultOf<Self>> {
        let result = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                match prepare_policy_hook_input(
                    PolicyInputContext {
                        world_manifest: self.sources.world_manifest,
                        time: self.stage.now,
                        journal_height: self.stage.journal_height_for_route(),
                    },
                    PolicyHookInput {
                        module_id,
                        trace_id,
                        policy_module_id,
                        manifest,
                        effect,
                        resolved_cap_ref,
                    },
                    self.maximum_owned,
                    ctx,
                ) {
                    Ok(input) => Ok(Ok(input)),
                    Err(ModuleCallFailureForTarget::Vm(error)) => Ok(Err(error)),
                    Err(ModuleCallFailureForTarget::Fatal(error)) => Err(error),
                }
            })
        });
        match result {
            Ok(Ok(input)) => Ok(input),
            Ok(Err(error)) => Err(ModuleCallFailureForTarget::Vm(PaidModuleVm::Diagnostic(
                error,
            ))),
            Err(error) => Err(ModuleCallFailureForTarget::Fatal(error)),
        }
    }

    fn append_module_state_for_call(
        &mut self,
        state_key: &str,
        trace_id: &str,
        state: &[u8],
    ) -> Result<u64, Self::FatalError> {
        self.append(WorldEventBodyParts::ModuleStateUpdated(
            ModuleStateUpdateParts {
                module_id: state_key,
                trace_id,
                state,
            },
        ))
    }
    fn append_module_emit_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        kind: &str,
        payload: &serde_json::Value,
    ) -> Result<u64, Self::FatalError> {
        self.append(WorldEventBodyParts::ModuleEmitted(ModuleEmitEventParts {
            module_id,
            trace_id,
            kind,
            payload,
        }))
    }
    fn append_module_effect_for_call(
        &mut self,
        intent: Self::Intent,
    ) -> Result<u64, Self::FatalError> {
        self.append(WorldEventBodyParts::EffectQueued(
            EffectIntentParts::borrow_fields(intent.intent()),
        ))
    }

    fn try_charge_module_runtime_for_call(
        &mut self,
        module_id: &str,
        trace_id: &str,
        manifest: &ModuleManifest,
        input_bytes: u64,
        output: &ModuleOutput,
    ) -> Result<(), ModuleCallFaultOf<Self>> {
        self.stage.try_charge_indexed_ordinary_module(
            self.control,
            OrdinaryRuntimeCharge {
                module_id,
                trace_id,
                manifest,
                input_bytes,
                output,
            },
            RuntimeChargeSources {
                artifact_owners: self.sources.artifact_owners,
                treasury: self.sources.treasury,
            },
            |payer| (self.sources.read_stock)(payer),
            self.maximum_owned,
        )
    }
    fn build_effect_intent_for_call(
        &mut self,
        kind: &str,
        params: &serde_json::Value,
        cap_ref: &str,
        module_id: &str,
    ) -> Result<Self::Intent, ModulePreparationFaultOf<Self>> {
        self.stage.build_paid_module_effect_intent(
            self.control,
            self.sources.capabilities,
            self.sources.policies,
            module_id,
            kind,
            params,
            cap_ref,
            self.maximum_owned,
            self.maximum_owned,
        )
    }
}

#[cfg(test)]
#[path = "capability_authorization_module_target_tests.rs"]
mod tests;
