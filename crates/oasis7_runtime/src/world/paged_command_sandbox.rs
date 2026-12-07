//! Paid copies of the existing trusted-command sandbox input. The legacy
//! sandbox result remains an external candidate until the caller admits its
//! actual children; this does not claim the provider's allocation peak.
use super::*;
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::commands::authorization::tick::module_read_view::{
    ModuleArtifactSource, ModuleReadView, ReadBudget,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryReservation, ReservedValue};
use oasis7_wasm_abi::{
    AgentCommandResponse, CapabilitySubject, ModuleCallInput, ModuleCallOrigin, ModuleContext,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

pub(in crate::world) struct IndexedCommandInput<'a> {
    pub manifest: &'a ModuleManifest,
    pub response: &'a AgentCommandResponse,
    pub subject: &'a CapabilitySubject,
    pub maximum_grant_owned_bytes: usize,
    pub authorization_prefix:
        Option<crate::world::paged_actions::commands::authorization::read_view::CommandPrefix<'a>>,
}
#[path = "paged_command_raw.rs"]
mod raw;
use raw::CommandSandboxOutput;
pub use raw::PaidCommandWorkerFailure;
pub(in crate::world) use raw::{IndexedCommandSandbox, RawCommandWorker};
pub(in crate::world) use raw::{
    PaidRawModuleFailure, PaidRawModuleOutcome, execute_outcome_borrowed,
};
#[cfg(test)]
pub(in crate::world) use raw::{run_raw_call, run_raw_outcome};

#[derive(serde::Serialize)]
struct BorrowedInput<'a> {
    ctx: &'a ModuleContext,
    event: Option<&'a Vec<u8>>,
    action: Option<&'a Vec<u8>>,
    state: Option<&'a Vec<u8>>,
}
// An added source field must change this borrowed adapter and its old-wire
// comparison, rather than silently being omitted from a new input.
const _: fn(&ModuleCallInput) = |ModuleCallInput {
                                     ctx: _,
                                     event: _,
                                     action: _,
                                     state: _,
                                 }| {};

pub(super) struct PreparedSandboxInput {
    pub trace: String,
    pub bytes: ReservedValue<Vec<u8>>,
    _fee: MemoryReservation,
}
/// The one request graph owns its fee through provider success/error/unwind.
/// Only the legacy command reserves request credit for a missing artifact;
/// ordinary missing artifacts construct no request and hold no such credit.
/// The cache-field borrow keeps retained artifact/cache fees alive for the Arc;
/// this temporary request cannot escape that real backing owner.
pub(super) struct PreparedIndexedModuleRequest<'stage> {
    request: Option<oasis7_wasm_abi::ModuleCallRequest>,
    _fee: Option<MemoryReservation>,
    _stage: std::marker::PhantomData<&'stage ()>,
}
impl PreparedIndexedModuleRequest<'_> {
    pub(super) fn request(&self) -> Option<&oasis7_wasm_abi::ModuleCallRequest> {
        self.request.as_ref()
    }
}
pub(super) struct IndexedModuleRequestInput<'a> {
    pub(super) manifest: &'a ModuleManifest,
    pub(super) module_id: &'a str,
    pub(super) trace_id: &'a str,
    pub(super) bytes: &'a [u8],
}
/// Fixed internal callers preserve their original cache semantics.
#[derive(Clone, Copy)]
pub(super) enum CacheRecency {
    Preserve,
    Refresh,
}
/// Concrete cache write set. A Factory candidate must own these same four
/// fields independently before it can use this kernel; no Stage clone or
/// mutation of a parent's cache is implied by constructing the field borrow.
pub(super) struct ModuleRequestTarget<'a> {
    pub(super) cache: &'a mut oasis7_wasm_abi::ModuleCache,
    pub(super) additions: &'a mut Vec<ModuleArtifact>,
    pub(super) cache_fee: &'a mut MemoryReservation,
    pub(super) aggregate_fee: &'a mut MemoryReservation,
}
// This adapter preserves the original ControlPageError in the actual backend
// first-cause slot; it never reclassifies a read failure as artifact absence.
struct ArtifactBudget<'a, 'io, C> {
    ctx: &'a mut ControlPageContext<'io, C>,
}
impl<C: FnMut() -> bool> ReadBudget for ArtifactBudget<'_, '_, C> {
    type Error = ControlPageError;
    fn work(&mut self, visits: u64, bytes: u64) -> Result<(), Self::Error> {
        self.ctx.charge_work(visits, bytes)
    }
    fn invalid(&mut self, reason: &'static str) -> Self::Error {
        ControlPageError::Invalid(reason)
    }
    fn check_fee(&mut self, fee: &MemoryReservation) -> Result<(), Self::Error> {
        self.ctx.charge_work(1, 0)?;
        if fee.uses_budget(self.ctx.memory_budget()) {
            Ok(())
        } else {
            Err(ControlPageError::Invalid("raw artifact source fee pool"))
        }
    }
    fn memory_budget(&self) -> Option<&oasis7_proto::memory_budget::MemoryBudget> {
        Some(self.ctx.memory_budget())
    }
}
fn read_artifact<'a, R, W, C>(
    modules: ModuleReadView<'a>,
    hash: &str,
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
) -> Result<Option<ModuleArtifactSource<'a>>, WorldError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    io.record(
        io.with_control(|_, _, _, ctx| modules.artifact_source(hash, &mut ArtifactBudget { ctx })),
    )
}
pub(super) fn prepare_module_request<'cache, R, W, C>(
    target: ModuleRequestTarget<'cache>,
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    input: IndexedModuleRequestInput<'_>,
    modules: ModuleReadView<'_>,
    recency: CacheRecency,
) -> Result<PreparedIndexedModuleRequest<'cache>, WorldError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    use oasis7_proto::memory_budget::requested_btree_bytes;
    if matches!(recency, CacheRecency::Refresh) {
        io.record(io.with_control(|_, _, _, ctx| {
            ctx.charge_work(1, 0)?;
            if !target.cache_fee.uses_budget(ctx.memory_budget())
                || !target.aggregate_fee.uses_budget(ctx.memory_budget())
            {
                return Err(ControlPageError::Invalid(
                    "ordinary module cache pools differ",
                ));
            }
            Ok(())
        }))?;
    }

    let manifest = input.manifest;
    let hash = &manifest.wasm_hash;
    let n = target
        .cache
        .len()
        .checked_add(1)
        .ok_or(WorldError::JournalMismatch)?;
    let mut backing =
        requested_btree_bytes::<String, ModuleArtifact>(n).ok_or(WorldError::JournalMismatch)?;
    backing = add(
        backing,
        requested_btree_bytes::<String, u128>(n).ok_or(WorldError::JournalMismatch)?,
    )?;
    backing = add(
        backing,
        requested_btree_bytes::<u128, String>(n).ok_or(WorldError::JournalMismatch)?,
    )?;
    backing = add(
        backing,
        hash.len()
            .checked_mul(5)
            .ok_or(WorldError::JournalMismatch)?,
    )?;
    let height = usize::BITS as usize - n.leading_zeros() as usize;
    let visits = (height + 2)
        .checked_mul(72)
        .ok_or(WorldError::JournalMismatch)?;
    io.charge_work_at_depth(
        visits as u64,
        visits
            .checked_mul(hash.len())
            .and_then(|n| n.checked_mul(2))
            .ok_or(WorldError::JournalMismatch)? as u64,
        2,
    )?;
    // Ordinary repeated calls replace the cache owner credit rather than
    // accumulating a full map credit on every hit. Keep the previous fee
    // until the original touch/insert has physically retired old nodes.
    let (previous_cache_fee, preloaded) = match recency {
        CacheRecency::Preserve => {
            let mut backing_fee = io.reserve_owned(backing)?;
            target
                .cache_fee
                .merge(&mut backing_fee)
                .map_err(|_| WorldError::JournalMismatch)?;
            (None, None)
        }
        CacheRecency::Refresh => {
            let probes = (height + 2)
                .checked_mul(12)
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(
                probes as u64,
                probes
                    .checked_mul(hash.len())
                    .and_then(|n| n.checked_mul(2))
                    .ok_or(WorldError::JournalMismatch)? as u64,
                2,
            )?;
            let loaded = if target.cache.peek(hash).is_none() {
                Some(read_artifact(modules, hash, io)?)
            } else {
                None
            };
            if matches!(loaded, Some(None)) {
                // Neither cache nor request can change on this path.
                // Do not reserve their hypothetical replacement graph.
                return Ok(PreparedIndexedModuleRequest {
                    request: None,
                    _fee: None,
                    _stage: std::marker::PhantomData,
                });
            }
            let count = target.cache.len();
            let iterator = count
                .checked_mul(2)
                .and_then(|n| n.checked_add(2 * height + 1))
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(iterator as u64, 0, 1)?;
            for (key, artifact) in target.cache.iter() {
                let text = key
                    .len()
                    .checked_mul(3)
                    .and_then(|n| n.checked_add(artifact.wasm_hash.len()))
                    .ok_or(WorldError::JournalMismatch)?;
                io.charge_work_at_depth(2, text as u64, 2)?;
                backing = add(
                    backing,
                    add(
                        text,
                        super::indexed_memory::artifact_backing_bytes(artifact.bytes.len())?,
                    )?,
                )?;
            }
            io.charge_work_at_depth(target.additions.len() as u64 + 1, 0, 1)?;
            // Additions remain owners even after the cache evicts an Arc.
            for artifact in target.additions.iter() {
                io.charge_work_at_depth(1, 0, 2)?;
                backing = add(
                    backing,
                    super::indexed_memory::artifact_backing_bytes(artifact.bytes.len())?,
                )?;
            }
            if let Some(Some(bytes)) = loaded {
                let retained = super::indexed_memory::artifact_backing_bytes(bytes.len())?;
                backing = add(
                    backing,
                    retained.checked_mul(2).ok_or(WorldError::JournalMismatch)?,
                )?;
            }
            let replacement = io.reserve_owned(backing)?;
            let previous = std::mem::replace(target.cache_fee, replacement);
            (Some(previous), loaded)
        }
    };
    let mut request_bytes = add(
        std::mem::size_of::<oasis7_wasm_abi::ModuleCallRequest>(),
        input.bytes.len(),
    )?;
    for length in [
        input.module_id.len(),
        input.trace_id.len(),
        hash.len()
            .checked_mul(2)
            .ok_or(WorldError::JournalMismatch)?,
        manifest.kind.entrypoint().len(),
    ] {
        request_bytes = add(request_bytes, length)?;
    }
    // Preserve the old command's early reservation and error priority.
    // Ordinary missing artifacts never allocate/copy a request input.
    let mut request_fee = if matches!(recency, CacheRecency::Preserve) {
        io.charge_work_at_depth(6, request_bytes as u64, 2)?;
        Some(io.reserve_owned(request_bytes)?)
    } else {
        None
    };
    let cached = match recency {
        CacheRecency::Preserve => target
            .cache
            .peek(hash)
            .map(|artifact| Arc::clone(&artifact.bytes)),
        CacheRecency::Refresh => target.cache.get(hash).map(|artifact| artifact.bytes),
    };
    let bytes = if let Some(bytes) = cached {
        bytes
    } else {
        let bytes = if let Some(loaded) = preloaded {
            loaded
        } else {
            read_artifact(modules, hash, io)?
        };
        let Some(bytes) = bytes else {
            return Ok(PreparedIndexedModuleRequest {
                request: None,
                _fee: request_fee,
                _stage: std::marker::PhantomData,
            });
        };
        if matches!(recency, CacheRecency::Preserve) {
            let retained = super::indexed_memory::artifact_backing_bytes(bytes.len())?;
            let mut retained_fee = io.reserve_owned(retained)?;
            target
                .cache_fee
                .merge(&mut retained_fee)
                .map_err(|_| WorldError::JournalMismatch)?;
        }
        let additional = target
            .additions
            .len()
            .checked_add(1)
            .ok_or(WorldError::JournalMismatch)?;
        let mut buffer_overlap = None;
        if matches!(recency, CacheRecency::Preserve) {
            let allocation = additional
                .checked_mul(std::mem::size_of::<ModuleArtifact>())
                .and_then(|n| n.checked_add(hash.len()))
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(additional as u64, allocation as u64, 2)?;
            let mut fee = io.reserve_owned(allocation)?;
            target
                .aggregate_fee
                .merge(&mut fee)
                .map_err(|_| WorldError::JournalMismatch)?;
            if target.additions.len() == target.additions.capacity() {
                target.additions.reserve_exact(1);
            }
        } else {
            let old_capacity = target.additions.capacity();
            let grows = target.additions.len() == old_capacity;
            let new_capacity = if grows { additional } else { old_capacity };
            let retained_growth = new_capacity
                .checked_sub(old_capacity)
                .and_then(|n| n.checked_mul(std::mem::size_of::<ModuleArtifact>()))
                .and_then(|n| n.checked_add(hash.len()))
                .ok_or(WorldError::JournalMismatch)?;
            let peak = if grows {
                new_capacity
                    .checked_mul(std::mem::size_of::<ModuleArtifact>())
                    .and_then(|n| n.checked_add(hash.len()))
                    .ok_or(WorldError::JournalMismatch)?
            } else {
                hash.len()
            };
            io.charge_work_at_depth(2, peak as u64, 2)?;
            let mut fee = io.reserve_owned(peak)?;
            let mut retained = fee
                .split(retained_growth)
                .map_err(|_| WorldError::JournalMismatch)?;
            target
                .aggregate_fee
                .merge(&mut retained)
                .map_err(|_| WorldError::JournalMismatch)?;
            if grows {
                target.additions.reserve_exact(1);
                if target.additions.capacity() != new_capacity {
                    io.record(io.with_control::<()>(|_, _, _, _| {
                        Err(ControlPageError::Invalid(
                            "ordinary cache additions capacity",
                        ))
                    }))?;
                }
            }
            buffer_overlap = Some(fee);
        }
        // Source fees remain with the actual borrowed ModuleReadView owner.
        // Pending Vec bytes become an Arc only here, after the cache backing
        // reservation above covers its qualified header+payload layout.
        let bytes = match bytes {
            ModuleArtifactSource::Shared(bytes) => Arc::clone(bytes),
            ModuleArtifactSource::Pending(bytes) => {
                io.record(io.with_control(|_, _, _, ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    let copied = bytes
                        .len()
                        .checked_add(2 * std::mem::size_of::<usize>())
                        .ok_or(ControlPageError::Invalid("raw artifact Arc work"))?;
                    ctx.charge_work(4, copied as u64)?;
                    Ok(())
                }))?;
                // Rust 1.96 alloc/sync.rs: u8's TrivialClone specialization
                // allocates one padded ArcInner slice and copy_nonoverlapping.
                Arc::<[u8]>::from(bytes)
            }
        };
        target.cache.insert(ModuleArtifact {
            wasm_hash: hash.clone(),
            bytes: Arc::clone(&bytes),
        });
        target.additions.push(ModuleArtifact {
            wasm_hash: hash.clone(),
            bytes: Arc::clone(&bytes),
        });
        drop(buffer_overlap); // the replaced Vec allocation is now gone
        bytes
    };
    if request_fee.is_none() {
        io.charge_work_at_depth(6, request_bytes as u64, 2)?;
        request_fee = Some(io.reserve_owned(request_bytes)?);
    }
    let request = oasis7_wasm_abi::ModuleCallRequest {
        module_id: input.module_id.to_owned(),
        wasm_hash: hash.clone(),
        trace_id: input.trace_id.to_owned(),
        entrypoint: manifest.kind.entrypoint().to_owned(),
        input: input.bytes.to_vec(),
        limits: manifest.limits.clone(),
        wasm_bytes: bytes,
    };
    drop(previous_cache_fee);
    Ok(PreparedIndexedModuleRequest {
        request: Some(request),
        _fee: request_fee,
        _stage: std::marker::PhantomData,
    })
}
fn paid_deny(
    io: &dyn CommandEffectBackend,
    prefix: &str,
    detail: &str,
) -> Result<WorldError, WorldError> {
    let length = add(prefix.len(), detail.len())?;
    io.charge_work_at_depth(2, length as u64, 1)?;
    let fee = io.reserve_owned(add(length, std::mem::size_of::<WorldError>())?)?;
    let mut reason = String::with_capacity(length);
    reason.push_str(prefix);
    reason.push_str(detail);
    Ok(io.retain_world_error(super::super::capability_authorization::deny(reason), fee))
}
fn control<T, R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    f: impl FnOnce(&mut ControlPageContext<'_, C>) -> Result<T, ControlPageError>,
) -> Result<T, WorldError> {
    io.record(io.with_control(|_, _, _, ctx| f(ctx)))
}
fn add(a: usize, b: usize) -> Result<usize, WorldError> {
    a.checked_add(b).ok_or(WorldError::JournalMismatch)
}

fn resolve_cap<'a>(
    manifest: &'a ModuleManifest,
    effect: &'a oasis7_wasm_abi::ModuleEffectIntent,
    io: &dyn CommandEffectBackend,
) -> Result<&'a str, StageError> {
    io.charge_work_at_depth(1, effect.cap_ref.len() as u64, 1)?;
    let reference = if let Some(slot) = effect.cap_slot.as_deref() {
        let height = usize::BITS as usize
            - manifest.abi_contract.cap_slots.len().max(1).leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(12)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(slot.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            1,
        )?;
        let Some(bound) = manifest.abi_contract.cap_slots.get(slot) else {
            return Err(paid_deny(io, "trusted effect cap slot is not bound: ", slot)?.into());
        };
        io.charge_work_at_depth(1, add(bound.len(), effect.cap_ref.len())? as u64, 1)?;
        if !effect.cap_ref.trim().is_empty() && effect.cap_ref != *bound {
            return Err(
                paid_deny(io, "trusted effect cap slot conflicts with cap_ref", "")?.into(),
            );
        }
        bound.as_str()
    } else if effect.cap_ref.trim().is_empty() {
        return Err(paid_deny(io, "trusted effect cap_ref is empty", "")?.into());
    } else {
        effect.cap_ref.as_str()
    };
    io.charge_work_at_depth(manifest.required_caps.len() as u64 + 1, 0, 1)?;
    let mut declared = false;
    for required in &manifest.required_caps {
        io.charge_work_at_depth(1, add(required.len(), reference.len())? as u64, 1)?;
        if required == reference {
            declared = true;
            break;
        }
    }
    if !declared {
        return Err(
            paid_deny(io, "trusted effect cap_ref is not declared by manifest", "")?.into(),
        );
    }
    Ok(reference)
}

impl World {
    pub(in crate::world) fn execute_indexed_trusted_module_sandbox<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        staged: &mut TrustedCommandStage<'_>,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: IndexedCommandInput<'_>,
        sandbox: IndexedCommandSandbox<'_>,
    ) -> Result<CommandSandboxOutput, StageError> {
        use std::fmt::Write;
        if !std::ptr::eq(self, staged.base) {
            return Err(StageError::Invalid("command World mismatch"));
        }
        let prepared = staged.prepare_indexed_sandbox_input(io, &input)?;
        if let Some(shortage) = self.module_runtime_resource_shortage_in_overlay(
            input.manifest,
            prepared.bytes.len() as u64,
            Some(&staged.agent_resource_updates),
            &mut |visits, bytes| io.charge_work_at_depth(visits, bytes, 1),
        )? {
            let maximum = add(shortage.payer_agent_id.len(), 288)?;
            io.charge_work_at_depth(1, maximum as u64, 1)?;
            let fee = io.reserve_owned(add(maximum, std::mem::size_of::<WorldError>())?)?;
            let mut reason = String::with_capacity(maximum);
            write!(&mut reason, "runtime upper-bound charge: module runtime upper-bound fee insufficient payer={} data {}/{} electricity {}/{}", shortage.payer_agent_id, shortage.available_compute, shortage.compute_fee_amount, shortage.available_electricity, shortage.electricity_fee_amount).expect("String write");
            return Err(io
                .retain_world_error(super::super::capability_authorization::deny(reason), fee)
                .into());
        }
        let output_holder =
            staged.call_indexed_module_raw(io, input.manifest, &prepared, sandbox)?;
        let output = output_holder.output();
        // The legacy candidate remains external. The raw opt-in instead
        // retains its paid holder through this entire shared command suffix.
        if input.manifest.kind == oasis7_wasm_abi::ModuleKind::Pure && output.new_state.is_some() {
            return Err(paid_deny(io, "pure module returned state in trusted command", "")?.into());
        }
        if output.tick_lifecycle.is_some() {
            return Err(paid_deny(
                io,
                "trusted module commands cannot return tick lifecycle directives",
                "",
            )?
            .into());
        }
        if let Some(prefix) = World::module_output_limit_reason(
            &input.manifest.limits,
            output.effects.len(),
            output.emits.len(),
            output.output_bytes,
        ) {
            let length = add(prefix.len(), input.manifest.module_id.len())?;
            io.charge_work_at_depth(2, length as u64, 1)?;
            let fee = io.reserve_owned(add(length, std::mem::size_of::<WorldError>())?)?;
            let mut reason = String::with_capacity(length);
            reason.push_str(prefix);
            reason.push_str(&input.manifest.module_id);
            return Err(io
                .retain_world_error(WorldError::ModuleChangeInvalid { reason }, fee)
                .into());
        }
        staged.reserve_indexed_output_events(output)?;
        let vector_bytes = output
            .effects
            .len()
            .checked_mul(std::mem::size_of::<EffectIntent>())
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(output.effects.len() as u64 + 1, 0, 1)?;
        let _intents_fee = io.reserve_owned(vector_bytes)?;
        let mut intents = Vec::with_capacity(output.effects.len());
        if intents.capacity() > output.effects.len() {
            return Err(StageError::Invalid("command intent Vec capacity"));
        }
        for effect in &output.effects {
            let reference = resolve_cap(input.manifest, effect, io)?;
            crate::world::paged_actions::commands::authorization::read_view::CommandReadView::staged(
                self, None, input.authorization_prefix,
            ).verify_indexed_trusted_effect_grant(
                io,
                reference,
                input.manifest,
                input.response,
                effect,
                input.maximum_grant_owned_bytes,
            )?;
            intents.push(staged.build_trusted_intent(
                io,
                effect,
                reference,
                &input.manifest.module_id,
            )?);
        }
        staged.charge_indexed_runtime(
            io,
            input.manifest,
            &prepared.trace,
            prepared.bytes.len() as u64,
            output,
        )?;
        if let Some(state) = &output.new_state {
            let bytes = add(
                std::mem::size_of::<oasis7_wasm_abi::ModuleStateUpdate>(),
                add(
                    input.manifest.module_id.len(),
                    add(prepared.trace.len(), state.len())?,
                )?,
            )?;
            io.charge_work_at_depth(4, bytes as u64, 3)?;
            staged.merge_indexed_fee(io.reserve_owned(bytes)?)?;
            staged.append_event(WorldEventBody::ModuleStateUpdated(
                oasis7_wasm_abi::ModuleStateUpdate {
                    module_id: input.manifest.module_id.clone(),
                    trace_id: prepared.trace.clone(),
                    state: state.clone(),
                },
            ))?;
        }
        for intent in intents {
            staged.append_event(WorldEventBody::EffectQueued(intent))?;
        }
        for emit in &output.emits {
            let children = control(io, |ctx| {
                crate::world::effect_event_stage::EffectEventStage::json_clone_allocation(
                    &emit.payload,
                    3,
                    ctx,
                )
                .map_err(|error| match error {
                    StageError::Control(error) => error,
                    StageError::Memory(error) => error.into(),
                    _ => ControlPageError::Invalid("command emit allocation"),
                })
            })?;
            let bytes = add(
                std::mem::size_of::<oasis7_wasm_abi::ModuleEmitEvent>(),
                add(
                    children,
                    add(
                        input.manifest.module_id.len(),
                        add(prepared.trace.len(), emit.kind.len())?,
                    )?,
                )?,
            )?;
            io.charge_work_at_depth(4, bytes as u64, 3)?;
            staged.merge_indexed_fee(io.reserve_owned(bytes)?)?;
            staged.append_event(WorldEventBody::ModuleEmitted(
                oasis7_wasm_abi::ModuleEmitEvent {
                    module_id: input.manifest.module_id.clone(),
                    trace_id: prepared.trace.clone(),
                    kind: emit.kind.clone(),
                    payload: emit.payload.clone(),
                },
            ))?;
        }
        Ok(output_holder)
    }
}
fn json_hash<T: serde::Serialize + ?Sized>(
    value: &T,
    io: &dyn CommandEffectBackend,
) -> Result<String, WorldError> {
    match oasis7_world_state::util::hash_json_with_work_v1(value, &mut |visits, bytes| {
        io.charge_work_at_depth(visits, bytes, 0)
    }) {
        Ok(value) => Ok(value),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Work(error)) => Err(error),
        Err(oasis7_world_state::util::JsonHashWorkErrorV1::Codec(error)) => Err(error.into()),
    }
}

impl TrustedCommandStage<'_> {
    fn charge_indexed_runtime(
        &mut self,
        io: &dyn CommandEffectBackend,
        manifest: &ModuleManifest,
        trace: &str,
        input_bytes: u64,
        output: &oasis7_wasm_abi::ModuleOutput,
    ) -> Result<(), StageError> {
        let base = self.base;
        let height = usize::BITS as usize
            - base
                .state
                .module_artifact_owners
                .len()
                .max(1)
                .leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(12)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(manifest.wasm_hash.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            1,
        )?;
        let Some(payer) = base.state.module_artifact_owners.get(&manifest.wasm_hash) else {
            return Ok(());
        };
        let height = usize::BITS as usize
            - base
                .state
                .agents
                .len()
                .max(self.agent_resource_updates.len())
                .max(1)
                .leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(24)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(payer.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            1,
        )?;
        let Some(cell) = base.state.agents.get(payer) else {
            return Ok(());
        };
        io.charge_work_at_depth(32, 0, 1)?;
        let amounts = super::super::incremental_module_fee::actual(input_bytes, output);
        let stock = self
            .agent_resource_updates
            .get(payer)
            .map(|value| &value.resources)
            .unwrap_or(&cell.state.resources);
        let available_compute = stock.get(ResourceKind::Data);
        let available_electricity = stock.get(ResourceKind::Electricity);
        if available_compute < amounts.compute || available_electricity < amounts.electricity {
            use std::fmt::Write;
            let maximum = add(payer.len(), 256)?;
            io.charge_work_at_depth(1, maximum as u64, 1)?;
            let fee = io.reserve_owned(add(maximum, std::mem::size_of::<WorldError>())?)?;
            let mut reason = String::with_capacity(maximum);
            write!(&mut reason, "runtime charge: module runtime fee insufficient payer={} data {}/{} electricity {}/{}", payer, available_compute, amounts.compute, available_electricity, amounts.electricity).expect("String write");
            return Err(io
                .retain_world_error(super::super::capability_authorization::deny(reason), fee)
                .into());
        }
        let bytes = add(manifest.module_id.len(), add(trace.len(), payer.len())?)?;
        io.charge_work_at_depth(4, bytes as u64, 3)?;
        self.merge_indexed_fee(
            io.reserve_owned(add(bytes, std::mem::size_of::<ModuleRuntimeChargeEvent>())?)?,
        )?;
        self.append_event(WorldEventBody::ModuleRuntimeCharged(
            ModuleRuntimeChargeEvent {
                module_id: manifest.module_id.clone(),
                trace_id: trace.to_owned(),
                payer_agent_id: payer.clone(),
                compute_fee_kind: ResourceKind::Data,
                compute_fee_amount: amounts.compute,
                electricity_fee_kind: ResourceKind::Electricity,
                electricity_fee_amount: amounts.electricity,
                input_bytes,
                output_bytes: output.output_bytes,
                effect_count: u32::try_from(output.effects.len()).unwrap_or(u32::MAX),
                emit_count: u32::try_from(output.emits.len()).unwrap_or(u32::MAX),
            },
        ))?;
        Ok(())
    }
    fn build_trusted_intent(
        &mut self,
        io: &dyn CommandEffectBackend,
        effect: &oasis7_wasm_abi::ModuleEffectIntent,
        reference: &str,
        module: &str,
    ) -> Result<EffectIntent, StageError> {
        self.admit_indexed_effect_parts(&effect.kind, &effect.params, reference, module)?;
        let birth_era = self.next_effect_birth_era();
        let sequence = self.allocate_next_intent_seq();
        let mut id = String::with_capacity(27);
        {
            use std::fmt::Write;
            write!(&mut id, "intent-{sequence}").expect("String write");
        }
        let intent = EffectIntent {
            birth_era,
            intent_id: id,
            kind: effect.kind.clone(),
            params: effect.params.clone(),
            cap_ref: reference.to_owned(),
            origin: EffectOrigin::Module {
                module_id: module.to_owned(),
            },
        };
        let base = self.base;
        io.charge_work_at_depth(
            (base.policies.rules.len() as u64)
                .checked_mul(2)
                .and_then(|n| n.checked_add(1))
                .ok_or(WorldError::JournalMismatch)?,
            0,
            1,
        )?;
        for rule in &base.policies.rules {
            let bytes = add(
                rule.when.effect_kind.as_ref().map_or(0, String::len),
                add(
                    rule.when.cap_name.as_ref().map_or(0, String::len),
                    add(intent.kind.len(), intent.cap_ref.len())?,
                )?,
            )?;
            io.charge_work_at_depth(1, bytes as u64, 2)?;
        }
        let decision = base.policies.decide_ref(&intent);
        let reason = match decision {
            oasis7_world_state::policy::BorrowedPolicyDecision::Allow => None,
            oasis7_world_state::policy::BorrowedPolicyDecision::Deny(reason) => Some(reason),
        };
        let bytes = add(
            intent.intent_id.len(),
            add(
                intent.kind.len(),
                add(intent.cap_ref.len(), reason.map_or(0, str::len))?,
            )?,
        )?;
        io.charge_work_at_depth(4, bytes as u64, 3)?;
        self.merge_indexed_fee(
            io.reserve_owned(add(std::mem::size_of::<PolicyDecisionRecord>(), bytes)?)?,
        )?;
        let decision = reason.map_or(crate::PolicyDecision::Allow, |reason| {
            crate::PolicyDecision::Deny {
                reason: reason.to_owned(),
            }
        });
        let record = PolicyDecisionRecord::from_intent(&intent, decision);
        self.append_event(WorldEventBody::PolicyDecisionRecorded(record))?;
        if let Some(reason) = reason {
            return Err(paid_deny(io, "trusted effect policy denied ", reason)?.into());
        }
        Ok(intent)
    }
    pub(super) fn prepare_indexed_module_request<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: IndexedModuleRequestInput<'_>,
        modules: ModuleReadView<'_>,
        recency: CacheRecency,
    ) -> Result<PreparedIndexedModuleRequest<'_>, WorldError> {
        prepare_module_request(
            ModuleRequestTarget {
                cache: &mut self.module_cache,
                additions: &mut self.module_cache_additions,
                cache_fee: &mut self
                    .indexed_seed_fees
                    .as_mut()
                    .ok_or(WorldError::JournalMismatch)?
                    .cache,
                aggregate_fee: self
                    .indexed_allocations
                    .as_mut()
                    .ok_or(WorldError::JournalMismatch)?,
            },
            io,
            input,
            modules,
            recency,
        )
    }
    pub(super) fn call_indexed_module_raw<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        manifest: &ModuleManifest,
        input: &PreparedSandboxInput,
        sandbox: IndexedCommandSandbox<'_>,
    ) -> Result<CommandSandboxOutput, StageError> {
        let base = self.base;
        let prepared = self.prepare_indexed_module_request(
            io,
            IndexedModuleRequestInput {
                manifest,
                module_id: &manifest.module_id,
                trace_id: &input.trace,
                bytes: input.bytes.as_slice(),
            },
            ModuleReadView::base(base),
            CacheRecency::Preserve,
        )?;
        let Some(request) = prepared.request() else {
            let hash = &manifest.wasm_hash;
            use std::fmt::Write;
            let inner_length = add("module artifact bytes missing ".len(), hash.len())?;
            io.charge_work_at_depth(1, inner_length as u64, 1)?;
            let _inner_fee = io.reserve_owned(add(inner_length, std::mem::size_of::<String>())?)?;
            let mut inner = String::with_capacity(inner_length);
            write!(&mut inner, "module artifact bytes missing {hash}").expect("String write");
            // Rust Debug escaping needs at most six ASCII bytes for an
            // input byte; all surrounding variant/field text is fixed.
            let maximum = inner_length
                .checked_mul(6)
                .and_then(|n| n.checked_add(128))
                .ok_or(WorldError::JournalMismatch)?;
            io.charge_work_at_depth(1, maximum as u64, 1)?;
            let fee = io.reserve_owned(add(maximum, std::mem::size_of::<WorldError>())?)?;
            let mut reason = String::with_capacity(maximum);
            write!(
                &mut reason,
                "sandbox: load module failed: ModuleChangeInvalid {{ reason: {inner:?} }}"
            )
            .expect("String write");
            return Err(io
                .retain_world_error(super::super::capability_authorization::deny(reason), fee)
                .into());
        };
        match sandbox {
            IndexedCommandSandbox::Legacy(sandbox) => match sandbox.call(request) {
                Ok(output) => Ok(CommandSandboxOutput::Legacy(output)),
                Err(failure) => Err(paid_deny(io, "sandbox: ", &failure.detail)?.into()),
            },
            IndexedCommandSandbox::Raw(worker) => raw::execute(io, request, worker),
        }
    }
    pub(super) fn indexed_module_state(&self, module: &str) -> Option<&Vec<u8>> {
        self.module_states
            .get(module)
            .or_else(|| self.base.state.module_states.get(module))
    }
    pub(super) fn prepare_indexed_sandbox_input<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        input: &IndexedCommandInput<'_>,
    ) -> Result<PreparedSandboxInput, WorldError> {
        use std::fmt::Write;
        let IndexedCommandInput {
            manifest,
            response,
            subject,
            maximum_grant_owned_bytes: _,
            authorization_prefix: _,
        } = input;
        let caller = match subject {
            CapabilitySubject::Agent { agent_id, .. } => agent_id,
            CapabilitySubject::Module { module_id, .. } => module_id,
            CapabilitySubject::System { system_id, .. } => system_id,
        };
        let trace_bytes = add("trusted-command-".len(), response.response_nonce.len())?;
        let mut children = add(
            trace_bytes
                .checked_mul(2)
                .ok_or(WorldError::JournalMismatch)?,
            caller.len(),
        )?;
        for value in [
            &manifest.module_id,
            &manifest.version,
            &response.response_nonce,
        ] {
            children = add(children, value.len())?;
        }
        // Every remaining string is a closed literal/enum label or a 64-byte
        // SHA-256 result. This is a bound on this concrete context, not a JSON
        // size multiplier or an admission of arbitrary Serde values.
        children = add(children, 6 + 22 + 22 + 64 + 64 + 7 + 13)?;
        io.charge_work_at_depth(20, children as u64, 4)?;
        let fee = io.reserve_owned(add(
            children,
            add(
                std::mem::size_of::<ModuleContext>(),
                std::mem::size_of::<PreparedSandboxInput>(),
            )?,
        )?)?;
        let mut trace = String::with_capacity(trace_bytes);
        write!(&mut trace, "trusted-command-{}", response.response_nonce).expect("String write");
        let envelope_maximum = response
            .envelope
            .payload
            .len()
            .checked_mul(2)
            .and_then(|n| n.checked_add(response.envelope.namespace.len()))
            .and_then(|n| n.checked_add(response.envelope.name.len()))
            .and_then(|n| n.checked_add(response.envelope.schema_hash.len()))
            .and_then(|n| n.checked_add(256))
            .ok_or(WorldError::JournalMismatch)?;
        let action = control(io, |ctx| {
            ctx.canonical_bytes(&response.envelope, envelope_maximum)
        })?;
        let context = ModuleContext {
            v: "wasm-1".to_owned(),
            module_id: manifest.module_id.clone(),
            trace_id: trace.clone(),
            time: self.now,
            origin: ModuleCallOrigin {
                kind: "trusted_module_command".to_owned(),
                id: response.response_nonce.clone(),
            },
            caller: super::super::capability_authorization_events::module_call_caller(subject),
            limits: manifest.limits.clone(),
            stage: Some("trusted_module_command".to_owned()),
            world_config_hash: Some(json_hash(&self.base.manifest, io)?),
            manifest_hash: Some(json_hash(*manifest, io)?),
            journal_height: Some(self.prefix_journal_len()? as u64),
            module_version: Some(manifest.version.clone()),
            module_kind: Some(
                match manifest.kind {
                    oasis7_wasm_abi::ModuleKind::Pure => "Pure",
                    oasis7_wasm_abi::ModuleKind::Reducer => "Reducer",
                }
                .to_owned(),
            ),
            module_role: Some(
                match manifest.role {
                    oasis7_wasm_abi::ModuleRole::Rule => "Rule",
                    oasis7_wasm_abi::ModuleRole::Domain => "Domain",
                    oasis7_wasm_abi::ModuleRole::Gameplay => "Gameplay",
                    oasis7_wasm_abi::ModuleRole::Body => "Body",
                    oasis7_wasm_abi::ModuleRole::AgentInternal => "AgentInternal",
                }
                .to_owned(),
            ),
        };
        let height = usize::BITS as usize
            - self
                .base
                .state
                .module_states
                .len()
                .max(self.module_states.len())
                .max(1)
                .leading_zeros() as usize;
        let visits = (height + 2)
            .checked_mul(24)
            .ok_or(WorldError::JournalMismatch)?;
        io.charge_work_at_depth(
            visits as u64,
            visits
                .checked_mul(manifest.module_id.len())
                .and_then(|n| n.checked_mul(2))
                .ok_or(WorldError::JournalMismatch)? as u64,
            1,
        )?;
        let empty_state = Vec::new();
        let state = (manifest.kind == oasis7_wasm_abi::ModuleKind::Reducer).then(|| {
            self.indexed_module_state(&manifest.module_id)
                .unwrap_or(&empty_state)
        });
        let call = BorrowedInput {
            ctx: &context,
            event: None,
            action: Some(&action),
            state,
        };
        let maximum = action
            .len()
            .checked_add(state.map_or(0, Vec::len))
            .and_then(|n| n.checked_mul(2))
            .and_then(|n| n.checked_add(children))
            .and_then(|n| n.checked_add(2048))
            .ok_or(WorldError::JournalMismatch)?;
        let bytes = control(io, |ctx| ctx.canonical_bytes(&call, maximum))?;
        Ok(PreparedSandboxInput {
            trace,
            bytes,
            _fee: fee,
        })
    }
}
