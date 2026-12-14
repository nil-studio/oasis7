//! Execute the ordinary industrial prologue against the same private prefix as
//! PreAction. A VM denial is an action result, not a failed page transaction.
use super::{
    IndexedCommandControl, ModuleCallFailureForTarget, ModuleCallTarget, ModulePreparationFailure,
    ModuleTraceOwner, ModuleVmFailureView, RawCommandWorker, TrustedCommandStage,
    module_call_ports::execute_module_call_for_target_with_trace,
    module_rule_input::read_staged_reducer_state,
    module_target::PaidModuleCallTarget,
    rule_phase::{RulePhaseFailure, RulePhaseSources},
};
use crate::world::paged_actions::commands::authorization::tick::{
    manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest},
    module_failure::{PaidModuleVm, construct_hash_business_error},
};
use crate::world::{
    economy::EconomyActionResolution,
    module_runtime_labels::{module_kind_label, module_role_label},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{ActionEnvelope, DomainEvent, RejectReason, WorldError};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleKind, ModuleOutput};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleCallCallerParts, ModuleCallOriginParts, ModuleContextParts,
    OwnedTickDomainEvent, OwnedTickEnvelope,
};

pub(in crate::world) enum Resolution {
    Resolved(OwnedTickEnvelope),
    Denied(OwnedTickDomainEvent),
}
pub(in crate::world) struct Request<'a> {
    pub original: &'a ActionEnvelope,
    pub module: &'a str,
    pub family: &'static str,
    pub payload: ReservedValue<Vec<u8>>,
    pub maximum: usize,
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("industrial module input")
}

pub(in crate::world) fn deny<C: FnMut() -> bool>(
    id: u64,
    reason: RejectReason,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Resolution, PagedActionError> {
    Ok(Resolution::Denied(ctx.clone_tick_domain_event_graph(
        &DomainEvent::ActionRejected {
            action_id: id,
            reason,
        },
        maximum,
    )?))
}

fn vm_denial<C: FnMut() -> bool>(
    id: u64,
    error: &PaidModuleVm,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Resolution, PagedActionError> {
    let value = error.failure();
    let bytes = value
        .module_id
        .len()
        .checked_add(value.trace_id.len())
        .and_then(|n| n.checked_add(value.detail.len()))
        .and_then(|n| n.checked_add(size_of::<WorldError>()))
        .ok_or_else(invalid)?;
    if bytes > maximum {
        return Err(invalid());
    }
    ctx.charge_work(4, bytes as u64)?;
    let _fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let error = WorldError::ModuleCallFailed {
        module_id: value.module_id.clone(),
        trace_id: value.trace_id.clone(),
        code: value.code.clone(),
        detail: value.detail.clone(),
    };
    let (note, _note_fee) = paid_diagnostic::prepare(
        format_args!("economy module evaluation failed; action rejected: {error:?}"),
        size_of::<RejectReason>() + size_of::<String>(),
        maximum,
        "economy VM denial",
        ctx,
    )?;
    deny(
        id,
        RejectReason::RuleDenied { notes: vec![note] },
        maximum,
        ctx,
    )
}

pub(in crate::world) fn invoke<R, W, C>(
    stage: &mut TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    sources: RulePhaseSources<'_, '_, C>,
    worker: &mut RawCommandWorker<'_>,
    request: Request<'_>,
    decode: impl FnOnce(&ModuleOutput) -> Result<EconomyActionResolution, String>,
) -> Result<Resolution, RulePhaseFailure>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let Request {
        original,
        module,
        family,
        payload,
        maximum,
    } = request;
    let target = PaidModuleCallTarget::new(stage, control, sources.modules, maximum)?;
    let owner = target
        .active_manifest_for_call(module)
        .map_err(|e| match e {
            ModulePreparationFailure::Business(e) => RulePhaseFailure::Business(e),
            ModulePreparationFailure::Fatal(e) => RulePhaseFailure::Fatal(e),
        })?;
    drop(target);
    let manifest = owner.manifest();
    let (trace, input) = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                let (trace, fee) = paid_diagnostic::prepare(
                    format_args!("action-{}-{module}-{family}", original.id),
                    size_of::<String>(),
                    maximum,
                    "economy trace",
                    ctx,
                )?;
                let trace = fee.retain(trace);
                let world = match hash_manifest(
                    ManifestHashSource::World(sources.modules.world_manifest),
                    ctx,
                )? {
                    ManifestHashOutcome::Hash(h) => h,
                    ManifestHashOutcome::Codec(e) => {
                        return Err(construct_hash_business_error(&e, ctx)?.into_fatal());
                    }
                };
                let hash = match hash_manifest(ManifestHashSource::Module(manifest), ctx)? {
                    ManifestHashOutcome::Hash(h) => h,
                    ManifestHashOutcome::Codec(e) => {
                        return Err(construct_hash_business_error(&e, ctx)?.into_fatal());
                    }
                };
                let context = ctx.construct_tick_module_context(
                    ModuleContextParts {
                        v: "wasm-1",
                        module_id: module,
                        trace_id: &trace,
                        time: stage.state_time_for_route(),
                        origin: ModuleCallOriginParts {
                            kind: "action",
                            id: &trace,
                        },
                        caller: ModuleCallCallerParts::LegacyUnspecified,
                        limits: &manifest.limits,
                        stage: Some("economy_action"),
                        world_config_hash: Some(&world),
                        manifest_hash: Some(&hash),
                        journal_height: &Some(sources.modules.journal_height),
                        module_version: Some(&manifest.version),
                        module_kind: Some(module_kind_label(&manifest.kind)),
                        module_role: Some(module_role_label(&manifest.role)),
                    },
                    maximum,
                )?;
                let state = if manifest.kind == ModuleKind::Reducer {
                    Some(match read_staged_reducer_state(stage, module, ctx)? {
                        Some(value) => value,
                        None => (sources.read_reducer_state)(module, ctx)?.unwrap_or_default(),
                    })
                } else {
                    None
                };
                let input = ctx.complete_tick_module_call_input(
                    context,
                    None,
                    Some(payload.as_slice()),
                    state,
                    maximum,
                )?;
                Ok::<_, PagedActionError>((
                    ModuleTraceOwner::Paid(trace),
                    ctx.encode_tick_module_call_input(&input, maximum)?,
                ))
            })
        })
    })?;
    let mut target = PaidModuleCallTarget::new(stage, control, sources.modules, maximum)?;
    let rejected = |failure: &PaidModuleVm| {
        control
            .with_io(|tx, _, _, ctx| {
                tx.contribute(|_| vm_denial(original.id, failure, maximum, ctx))
            })
            .map_err(RulePhaseFailure::Fatal)
    };
    let (trace, output) = match execute_module_call_for_target_with_trace(
        &mut target,
        module,
        module,
        manifest,
        trace,
        input,
        worker,
    ) {
        Ok(pair) => pair,
        Err(ModuleCallFailureForTarget::Vm(error)) => return rejected(&error),
        Err(ModuleCallFailureForTarget::Fatal(error)) => return Err(error.into()),
    };
    let result = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            if !output.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            // The VM wire reader has already priced all nested JSON nodes.
            // Cover a cloned payload, typed vectors, diagnostics and action fields.
            let bytes = output
                .reserved_owned_bytes()
                .checked_mul(16)
                .and_then(|n| n.checked_add(8192))
                .ok_or_else(invalid)?;
            if bytes > maximum {
                return Err(invalid());
            }
            ctx.charge_work(output.reserved_owned_bytes() as u64, bytes as u64)?;
            let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            Ok(match decode(output.output()) {
                Ok(EconomyActionResolution::Resolved(action)) => Ok(Resolution::Resolved(
                    ctx.clone_pricing_action_envelope(original, &action, maximum)?,
                )),
                Ok(EconomyActionResolution::Rejected(reason)) => {
                    Ok(deny(original.id, reason, maximum, ctx)?)
                }
                Err(message) => Err(fee.retain(message)),
            })
        })
    })?;
    match result {
        Ok(value) => Ok(value),
        Err(message) => {
            let failure = target.module_call_rejected_for_call(
                module,
                trace.text(),
                ModuleCallErrorCode::InvalidOutput,
                format_args!("{}", message.as_str()),
            )?;
            target.module_call_failed_for_call(&failure)?;
            rejected(&failure)
        }
    }
}
