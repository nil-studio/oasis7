//! Paid construction of the original ordinary-action Rule invocation input.
//!
//! Module and instance identifiers plus the manifest are borrowed DATA from
//! the caller's selection pass. This producer does not select or authorize a
//! module invocation.
use super::manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest};
use super::module_failure::construct_hash_business_error;
use crate::world::capability_authorization_command_stage::{
    IndexedCommandControl, ModuleTraceOwner, TrustedCommandStage,
};
use crate::world::module_runtime_labels::{
    module_kind_label, module_role_label, subscription_stage_label,
};
use crate::world::paged_actions::PagedActionError;
use crate::{ActionEnvelope, ModuleSubscriptionStage, WorldEvent};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{ModuleKind, ModuleManifest};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleCallCallerParts, ModuleCallOriginParts, ModuleContextParts,
};
use oasis7_world_state::manifest::Manifest;
use std::fmt::Write as _;
use std::mem::size_of;

/// The selected invocation is DATA supplied by the ordinary Rule caller.
/// `result_event` is used only for the original PostAction input shape.
pub(in crate::world) struct RuleActionInputRequest<'a> {
    pub(in crate::world) module_id: &'a str,
    pub(in crate::world) instance_id: &'a str,
    pub(in crate::world) manifest: &'a ModuleManifest,
    pub(in crate::world) envelope: &'a ActionEnvelope,
    pub(in crate::world) stage: ModuleSubscriptionStage,
    pub(in crate::world) result_event: Option<&'a WorldEvent>,
}

pub(super) fn decimal_id<C: FnMut() -> bool>(
    id: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    let mut value = id;
    let mut length = 1usize;
    while value >= 10 {
        value /= 10;
        length = length
            .checked_add(1)
            .ok_or(PagedActionError::Invalid("action id length"))?;
    }
    ctx.charge_work(
        u64::try_from(length).map_err(|_| PagedActionError::Invalid("action id work"))?,
        u64::try_from(length).map_err(|_| PagedActionError::Invalid("action id bytes"))?,
    )?;
    let bytes = size_of::<String>()
        .checked_add(length)
        .ok_or(PagedActionError::Invalid("action id allocation"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut text = String::with_capacity(length);
    if text.capacity() != length {
        return Err(PagedActionError::Invalid("action id capacity"));
    }
    write!(&mut text, "{id}").map_err(|_| PagedActionError::Invalid("action id format"))?;
    Ok(fee.retain(text))
}

fn action_trace<C: FnMut() -> bool>(
    action_id: &str,
    instance_id: &str,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    let length = "action-"
        .len()
        .checked_add(action_id.len())
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_add(instance_id.len()))
        .ok_or(PagedActionError::Invalid("action trace length"))?;
    ctx.charge_work(
        4,
        u64::try_from(length).map_err(|_| PagedActionError::Invalid("action trace work"))?,
    )?;
    let bytes = size_of::<String>()
        .checked_add(length)
        .ok_or(PagedActionError::Invalid("action trace allocation"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut text = String::with_capacity(length);
    if text.capacity() != length {
        return Err(PagedActionError::Invalid("action trace capacity"));
    }
    text.push_str("action-");
    text.push_str(action_id);
    text.push('-');
    text.push_str(instance_id);
    Ok(fee.retain(text))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn prepare_action_rule_input<
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
>(
    stage: &TrustedCommandStage<'_>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    world_manifest: &Manifest,
    request: RuleActionInputRequest<'_>,
    maximum: usize,
) -> Result<(ModuleTraceOwner, ReservedValue<Vec<u8>>), PagedActionError> {
    // This is the first operation: a mismatched Stage must poison the actual
    // indexed consumer before any source scan, reservation, or payload work.
    stage.check_indexed_control(control)?;

    // Preserve the original Hot producer's order: full action/event bytes,
    // world hash, trace, module hash, then context. Separate loans are
    // required because borrowed_module_state meters through this same control.
    let (action, event, world_hash, module_hash, action_id, trace, owned_context) = control
        .with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let action = ctx.self_described_canonical_bytes(request.envelope, maximum)?;
                    let event = if request.stage == ModuleSubscriptionStage::PostAction {
                        request
                            .result_event
                            .map(|event| ctx.self_described_canonical_bytes(event, maximum))
                            .transpose()?
                    } else {
                        None
                    };
                    let world_hash =
                        match hash_manifest(ManifestHashSource::World(world_manifest), ctx)? {
                            ManifestHashOutcome::Hash(hash) => hash,
                            ManifestHashOutcome::Codec(codec) => {
                                return Err(
                                    construct_hash_business_error(&codec, ctx)?.into_fatal()
                                );
                            }
                        };
                    let action_id = decimal_id(request.envelope.id, ctx)?;
                    let trace = action_trace(action_id.as_str(), request.instance_id, ctx)?;
                    let module_hash =
                        match hash_manifest(ManifestHashSource::Module(request.manifest), ctx)? {
                            ManifestHashOutcome::Hash(hash) => hash,
                            ManifestHashOutcome::Codec(codec) => {
                                return Err(
                                    construct_hash_business_error(&codec, ctx)?.into_fatal()
                                );
                            }
                        };
                    let height = Some(stage.journal_height_for_route());
                    let parts = ModuleContextParts {
                        v: "wasm-1",
                        module_id: request.module_id,
                        trace_id: trace.as_str(),
                        time: stage.state_time_for_route(),
                        origin: ModuleCallOriginParts {
                            kind: "action",
                            id: action_id.as_str(),
                        },
                        caller: ModuleCallCallerParts::LegacyUnspecified,
                        limits: &request.manifest.limits,
                        stage: Some(subscription_stage_label(request.stage)),
                        world_config_hash: Some(world_hash.as_str()),
                        manifest_hash: Some(module_hash.as_str()),
                        journal_height: &height,
                        module_version: Some(&request.manifest.version),
                        module_kind: Some(module_kind_label(&request.manifest.kind)),
                        module_role: Some(module_role_label(&request.manifest.role)),
                    };
                    let owned_context = ctx.construct_tick_module_context(parts, maximum)?;
                    Ok((
                        action,
                        event,
                        world_hash,
                        module_hash,
                        action_id,
                        trace,
                        owned_context,
                    ))
                })
            })
        })?;

    // The hash strings and origin id have already been copied into the paid
    // context. The input only retains the trace, canonical payloads, and its
    // own final encoded bytes.
    drop(world_hash);
    drop(module_hash);
    drop(action_id);

    let state = if request.manifest.kind == ModuleKind::Reducer {
        match stage.borrowed_module_state(request.instance_id) {
            Ok(state) => Some(state.unwrap_or(&[])),
            Err(fallback) => return Err(stage_lookup_error(control, fallback)),
        }
    } else {
        None
    };
    let input = control.with_io(|tx, _, _, ctx| {
        tx.contribute(|_| {
            ctx.contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                let input = ctx.complete_tick_module_call_input(
                    owned_context,
                    event.as_ref().map(|bytes| bytes.as_slice()),
                    Some(action.as_slice()),
                    state,
                    maximum,
                )?;
                Ok::<_, PagedActionError>(ctx.encode_tick_module_call_input(&input, maximum)?)
            })
        })
    })?;

    Ok((ModuleTraceOwner::Paid(trace), input))
}

pub(super) fn stage_lookup_error<R, W, C>(
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: crate::WorldError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, _fee)) = control.take_owned_failure() {
        return crate::world::effect_event_stage::StageError::PaidWorld { error, _fee }.into();
    }
    if let Some(error) = control.take_failure() {
        return PagedActionError::Page(error);
    }
    PagedActionError::World(fallback)
}

#[cfg(test)]
#[path = "paged_tick_rule_input_tests.rs"]
mod tests;
