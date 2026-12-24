//! Paid construction of the original pure-policy invocation input.
//! These borrows are DATA; the real target owns source provenance and metadata.
use super::manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest};
use super::module_failure::{
    PaidModuleDiagnostic, construct_hash_business_error, construct_vm_failure,
};
use crate::world::capability_authorization_command_stage::{
    ModuleBusinessFailureView, ModuleCallFailureForTarget, ModuleTraceOwner, PreparedPolicyCall,
};
use crate::world::module_runtime::policy_input::policy_hook_payload;
use crate::world::module_runtime_labels::{module_kind_label, module_role_label};
use crate::world::paged_actions::PagedActionError;
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{ModuleCallErrorCode, ModuleEffectIntent, ModuleManifest};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleCallCallerParts, ModuleCallOriginParts, ModuleContextParts,
};
use oasis7_world_state::manifest::Manifest;
use std::mem::size_of;

pub(in crate::world) struct PolicyInputContext<'a> {
    pub(in crate::world) world_manifest: &'a Manifest,
    pub(in crate::world) time: u64,
    pub(in crate::world) journal_height: u64,
}
pub(in crate::world) struct PolicyHookInput<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) trace_id: &'a str,
    pub(in crate::world) policy_module_id: &'a str,
    pub(in crate::world) manifest: &'a ModuleManifest,
    pub(in crate::world) effect: &'a ModuleEffectIntent,
    pub(in crate::world) resolved_cap_ref: &'a str,
}
type Prepared = PreparedPolicyCall<ReservedValue<Vec<u8>>>;
type Outcome = Result<Prepared, PaidModuleDiagnostic>;
type Failure = ModuleCallFailureForTarget<PaidModuleDiagnostic, PagedActionError>;

fn trace<C: FnMut() -> bool>(
    source: &str,
    policy: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    let length = "policy-"
        .len()
        .checked_add(source.len())
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_add(policy.len()))
        .ok_or(PagedActionError::Invalid("policy trace length"))?;
    ctx.charge_work(4, length as u64)?;
    let bytes = size_of::<String>()
        .checked_add(length)
        .ok_or(PagedActionError::Invalid("policy trace allocation"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut value = String::with_capacity(length);
    if value.capacity() != length {
        return Err(PagedActionError::Invalid("policy trace capacity"));
    }
    value.push_str("policy-");
    value.push_str(source);
    value.push('-');
    value.push_str(policy);
    Ok(fee.retain(value))
}

fn hash_codec_failure<C: FnMut() -> bool>(
    codec: &super::manifest_hash::PaidManifestHashCodec,
    request: &PolicyHookInput<'_>,
    world: bool,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<PaidModuleDiagnostic, PagedActionError> {
    // Preserve the original From<serde_json::Error> -> Serde(String) before
    // the original Debug wrapper. The codec owner remains live throughout.
    let error = construct_hash_business_error(codec, ctx)?;
    error.admit_debug(ctx)?;
    if world {
        construct_vm_failure(
            request.module_id,
            request.trace_id,
            ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} cannot read world config hash: {:?}",
                request.policy_module_id,
                error.world_error()
            ),
            ctx,
        )
    } else {
        construct_vm_failure(
            request.module_id,
            request.trace_id,
            ModuleCallErrorCode::PolicyDenied,
            format_args!(
                "pure policy hook {} cannot hash module manifest: {:?}",
                request.policy_module_id,
                error.world_error()
            ),
            ctx,
        )
    }
}

pub(in crate::world) fn prepare_policy_hook_input<C: FnMut() -> bool>(
    context: PolicyInputContext<'_>,
    request: PolicyHookInput<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<Prepared, Failure> {
    // Only the outer Result is fatal to this context. A funded VM diagnostic
    // is successful DATA in the contribution, never an error-latch side channel.
    let outcome = ctx.contribute(|ctx| -> Result<Outcome, PagedActionError> {
        ctx.qualify_owned_control_allocations()?;
        let trace = trace(request.trace_id, request.policy_module_id, ctx)?;
        let world_hash =
            match hash_manifest(ManifestHashSource::World(context.world_manifest), ctx)? {
                ManifestHashOutcome::Hash(hash) => hash,
                ManifestHashOutcome::Codec(error) => {
                    return Ok(Err(hash_codec_failure(&error, &request, true, ctx)?));
                }
            };
        let module_hash = match hash_manifest(ManifestHashSource::Module(request.manifest), ctx)? {
            ManifestHashOutcome::Hash(hash) => hash,
            ManifestHashOutcome::Codec(error) => {
                return Ok(Err(hash_codec_failure(&error, &request, false, ctx)?));
            }
        };
        let height = Some(context.journal_height);
        let context_parts = ModuleContextParts {
            v: "wasm-1",
            module_id: request.policy_module_id,
            trace_id: trace.as_str(),
            time: context.time,
            origin: ModuleCallOriginParts {
                kind: "module_policy",
                id: request.trace_id,
            },
            caller: ModuleCallCallerParts::Module {
                module_id: request.module_id,
            },
            limits: &request.manifest.limits,
            stage: Some("module_policy"),
            world_config_hash: Some(world_hash.as_str()),
            manifest_hash: Some(module_hash.as_str()),
            journal_height: &height,
            module_version: Some(&request.manifest.version),
            module_kind: Some(module_kind_label(&request.manifest.kind)),
            module_role: Some(module_role_label(&request.manifest.role)),
        };
        let owned_context = ctx.construct_tick_module_context(context_parts, maximum)?;
        // Exactly the same borrowed payload as the Hot producer. The original
        // self-describe tag belongs to each encoded action and outer envelope.
        let payload = policy_hook_payload(
            request.module_id,
            request.trace_id,
            request.effect,
            request.resolved_cap_ref,
        );
        let action = ctx.self_described_canonical_bytes(&payload, maximum)?;
        let input = ctx.complete_tick_module_call_input(
            owned_context,
            None,
            Some(action.as_slice()),
            None,
            maximum,
        )?;
        let bytes = ctx.encode_tick_module_call_input(&input, maximum)?;
        Ok(Ok(PreparedPolicyCall {
            trace: ModuleTraceOwner::Paid(trace),
            input: bytes,
        }))
    });
    match outcome {
        Ok(Ok(prepared)) => Ok(prepared),
        Ok(Err(vm)) => Err(ModuleCallFailureForTarget::Vm(vm)),
        Err(error) => Err(ModuleCallFailureForTarget::Fatal(error)),
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_policy_input_tests.rs"]
mod tests;
