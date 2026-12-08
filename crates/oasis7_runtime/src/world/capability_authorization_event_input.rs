//! Original event-route input with route-local lazy payload/hash owners.
//! The source is an opaque paid event; selection remains the route's job.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, ModuleTraceOwner,
    TrustedCommandStage,
    module_rule_input::{decimal_id, read_staged_reducer_state},
};
use crate::world::economy_product_validation::write_product_validation_event_trace_id;
use crate::world::module_runtime_labels::{module_kind_label, module_role_label};
use crate::world::paged_actions::PagedActionError;
use crate::world::paged_actions::commands::authorization::tick::{
    manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest},
    module_failure::construct_hash_business_error,
};
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_proto::memory_budget::{MemoryClass, ReservedValue};
use oasis7_wasm_abi::{ModuleKind, ModuleManifest};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ModuleCallCallerParts, ModuleCallOriginParts, ModuleContextParts,
    OwnedTickEvent,
};
use oasis7_world_state::manifest::Manifest;
use std::mem::size_of;

pub(super) struct EventInputRequest<'a> {
    pub(super) module_id: &'a str,
    pub(super) instance_id: &'a str,
    pub(super) manifest: &'a ModuleManifest,
    pub(super) product_validation_event_id_era: Option<u64>,
}

/// These source borrows cannot change while their once-per-route encodings
/// remain cached. No caller can inject an already-qualified byte count.
pub(super) struct EventInputCache<'a> {
    source: &'a OwnedTickEvent,
    world_manifest: &'a Manifest,
    event_bytes: Option<ReservedValue<Vec<u8>>>,
    world_hash: Option<ReservedValue<String>>,
}
impl<'a> EventInputCache<'a> {
    pub(super) fn new(source: &'a OwnedTickEvent, world_manifest: &'a Manifest) -> Self {
        Self {
            source,
            world_manifest,
            event_bytes: None,
            world_hash: None,
        }
    }

    pub(super) fn prepare<'state, R, W, C>(
        &mut self,
        stage: &TrustedCommandStage<'_>,
        control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        request: EventInputRequest<'_>,
        read_reducer_state: impl FnOnce(
            &str,
            &mut ControlPageContext<'_, C>,
        ) -> Result<Option<&'state [u8]>, PagedActionError>,
        maximum: usize,
    ) -> Result<(ModuleTraceOwner, ReservedValue<Vec<u8>>), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            stage.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, control as &dyn CommandEffectBackend)
        );
        let (trace, owned_context) = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(4, 0)?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "event input Stage control mismatch",
                        ));
                    }
                    if !self.source.uses_budget(ctx.memory_budget())
                        || self
                            .event_bytes
                            .as_ref()
                            .is_some_and(|bytes| !bytes.uses_budget(ctx.memory_budget()))
                        || self
                            .world_hash
                            .as_ref()
                            .is_some_and(|hash| !hash.uses_budget(ctx.memory_budget()))
                    {
                        return Err(PagedActionError::Invalid("event input source pool"));
                    }
                    // Hot first encodes the event, then hashes the world manifest,
                    // only after the first actual subscription match.
                    if self.event_bytes.is_none() {
                        self.event_bytes =
                            Some(ctx.self_described_canonical_bytes(self.source.value(), maximum)?);
                    }
                    if self.world_hash.is_none() {
                        self.world_hash = Some(
                            match hash_manifest(
                                ManifestHashSource::World(self.world_manifest),
                                ctx,
                            )? {
                                ManifestHashOutcome::Hash(hash) => hash,
                                ManifestHashOutcome::Codec(codec) => {
                                    return Err(
                                        construct_hash_business_error(&codec, ctx)?.into_fatal()
                                    );
                                }
                            },
                        );
                    }
                    let event = self.source.value();
                    let trace = event_trace(
                        event.id,
                        request.instance_id,
                        request.product_validation_event_id_era,
                        ctx,
                    )?;
                    let module_hash =
                        match hash_manifest(ManifestHashSource::Module(request.manifest), ctx)? {
                            ManifestHashOutcome::Hash(hash) => hash,
                            ManifestHashOutcome::Codec(codec) => {
                                return Err(
                                    construct_hash_business_error(&codec, ctx)?.into_fatal()
                                );
                            }
                        };
                    // The origin numeric String is constructed at the original ctx
                    // construction point, after trace/module hash, not before them.
                    let event_id = decimal_id(event.id, ctx)?;
                    let height = Some(event.id);
                    let context = ctx.construct_tick_module_context(
                        ModuleContextParts {
                            v: "wasm-1",
                            module_id: request.module_id,
                            trace_id: trace.as_str(),
                            time: event.time,
                            origin: ModuleCallOriginParts {
                                kind: "event",
                                id: event_id.as_str(),
                            },
                            caller: ModuleCallCallerParts::LegacyUnspecified,
                            limits: &request.manifest.limits,
                            stage: Some("post_event"),
                            world_config_hash: Some(
                                self.world_hash
                                    .as_ref()
                                    .expect("world hash prepared")
                                    .as_str(),
                            ),
                            manifest_hash: Some(module_hash.as_str()),
                            journal_height: &height,
                            module_version: Some(&request.manifest.version),
                            module_kind: Some(module_kind_label(&request.manifest.kind)),
                            module_role: Some(module_role_label(&request.manifest.role)),
                        },
                        maximum,
                    )?;
                    Ok::<_, PagedActionError>((trace, context))
                })
            })
        })?;
        let input = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let state = if request.manifest.kind == ModuleKind::Reducer {
                        let key = request.instance_id;
                        let value = match read_staged_reducer_state(stage, key, ctx)? {
                            Some(state) => Some(state),
                            None => read_reducer_state(key, ctx)?,
                        };
                        Some(value.unwrap_or(&[]))
                    } else {
                        None
                    };
                    let input = ctx.complete_tick_module_call_input(
                        owned_context,
                        Some(
                            self.event_bytes
                                .as_ref()
                                .expect("event bytes prepared")
                                .as_slice(),
                        ),
                        None,
                        state,
                        maximum,
                    )?;
                    Ok::<_, PagedActionError>(ctx.encode_tick_module_call_input(&input, maximum)?)
                })
            })
        })?;
        Ok((ModuleTraceOwner::Paid(trace), input))
    }
}

fn decimal_digits<C: FnMut() -> bool>(
    mut value: u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<usize, PagedActionError> {
    ctx.charge_work(21, 0)?;
    let mut length = 1;
    while value >= 10 {
        value /= 10;
        length += 1;
    }
    Ok(length)
}
fn event_trace<C: FnMut() -> bool>(
    id: u64,
    instance: &str,
    era: Option<u64>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<String>, PagedActionError> {
    let digits = decimal_digits(id, ctx)?;
    let extra = match era {
        Some(era) if era != 0 => 5 + decimal_digits(era, ctx)?,
        _ => 0,
    };
    let length = "event-"
        .len()
        .checked_add(digits)
        .and_then(|n| n.checked_add(1))
        .and_then(|n| n.checked_add(instance.len()))
        .and_then(|n| n.checked_add(extra))
        .ok_or(PagedActionError::Invalid("event trace length"))?;
    ctx.charge_work(64, length as u64)?;
    let bytes = length
        .checked_add(size_of::<String>())
        .ok_or(PagedActionError::Invalid("event trace allocation"))?;
    let fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
    let mut trace = String::with_capacity(length);
    if trace.capacity() != length {
        return Err(PagedActionError::Invalid("event trace capacity"));
    }
    write_product_validation_event_trace_id(era.unwrap_or(0), id, instance, &mut trace)
        .map_err(|_| PagedActionError::Invalid("event trace format"))?;
    Ok(fee.retain(trace))
}

#[cfg(test)]
#[path = "capability_authorization_event_input_tests.rs"]
mod tests;
