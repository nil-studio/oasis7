//! Recompute an authority-only original against the actual retained Runtime owner.
use super::{MAX_ORIGINALS, paid_wire_id, prepare, step_refs};
use crate::world::paged_actions::stage_s1_session_owner::PreparedStageS1SessionWrite;
use crate::world::paged_actions::{PagedActionError, PagedActionWorld};
use crate::world::step_staged_clock::TickClockDelta;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, StageS1OriginalKind, StageS1OriginalReadError, StageS1OriginalReceipt,
        StageS1OriginalRecord,
    },
    session_delegation::{SessionAuthorityOriginal, SessionAuthorityPrefix},
};
use std::mem::size_of;

impl<R> PagedActionWorld<R> {
    /// The detached plan uses native signature, eligibility and prefix rules.
    /// It still needs the recovered transaction and its original seal to install.
    // dark: #8601
    pub(in crate::world::paged_actions) fn prepare_recovered_stage_s1_authority<
        C: FnMut() -> bool,
    >(
        &self,
        original: &StageS1OriginalRecord,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedStageS1SessionWrite, PagedActionError> {
        ctx.contribute(|ctx| {
            let state = self.state();
            if !state.memory.same_pool(ctx.memory_budget())
                || !original.uses_budget(ctx.memory_budget())
            {
                return Err(PagedActionError::Invalid("Stage S1 authority replay pool"));
            }
            let manifest_world = &state.world.chain_resource_manifest.world_id;
            let root_world = &state.roots.world_id;
            ctx.charge_work(
                2,
                manifest_world.len().saturating_add(root_world.len()) as u64,
            )?;
            if manifest_world != root_world {
                return Err(PagedActionError::Invalid("Stage S1 authority replay world"));
            }
            let meta = original.metadata();
            let parent = meta.parent_roots;
            let compressions = parent.len().div_ceil(64) + parent.len().div_ceil(1024);
            ctx.charge_work(1 + compressions as u64, parent.len() as u64)?;
            if *blake3::hash(parent).as_bytes() != ctx.root_digest(&state.roots)? {
                return Err(PagedActionError::Invalid(
                    "Stage S1 authority replay RootSet",
                ));
            }
            if meta.operations.is_empty()
                || !meta.tail.is_empty()
                || meta.consumed.iter().next().is_some()
            {
                return Err(PagedActionError::Unsupported(
                    "Stage S1 authority-only replay",
                ));
            }
            let wire = paid_wire_id(&state.world, ctx)?;
            ctx.check_stage_s1_original_authority_events(original, wire)
                .map_err(|error| match error {
                    StageS1OriginalReadError::Control(error) => error.into(),
                    _ => PagedActionError::Invalid("Stage S1 authority original receipt"),
                })?;
            let count = meta.operations.len();
            if count > MAX_ORIGINALS {
                return Err(PagedActionError::Invalid(
                    "Stage S1 authority replay capacity",
                ));
            }
            let bytes = count * size_of::<SessionAuthorityOriginal<'_>>();
            let preparation_maximum = maximum.checked_sub(bytes).ok_or(
                PagedActionError::Invalid("Stage S1 authority replay capacity"),
            )?;
            ctx.charge_work(count as u64, bytes as u64)?;
            let originals_fee = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
            let mut inputs = Vec::with_capacity(count);
            if inputs.capacity() != count {
                return Err(PagedActionError::Invalid(
                    "Stage S1 authority replay capacity",
                ));
            }
            for op in meta.operations {
                inputs.push(match op.kind {
                    StageS1OriginalKind::Register => {
                        SessionAuthorityOriginal::Register(&op.original)
                    }
                    StageS1OriginalKind::Revoke => SessionAuthorityOriginal::Revoke(&op.original),
                    StageS1OriginalKind::Intent => {
                        return Err(PagedActionError::Unsupported(
                            "Stage S1 authority-only replay",
                        ));
                    }
                });
            }
            let base = &state.world;
            let (prefix, events, _event_backing) = prepare(
                base,
                meta.tick,
                &inputs,
                (base.next_event_id, base.next_event_id_era),
                TickClockDelta::ordinary_after(base.state.time).time(),
                preparation_maximum,
                ctx,
            )?
            .map_err(|_| PagedActionError::Invalid("repeated Stage S1 authority original"))?;
            drop(inputs);
            drop(originals_fee);
            for ((expected, staged), (event, retained)) in meta
                .operations
                .iter()
                .zip(&prefix.operations)
                .zip(events.iter().zip(original.events()))
            {
                ctx.charge_work(5, (expected.original.len().saturating_mul(2) + 128) as u64)?;
                let receipt = match &expected.receipt {
                    StageS1OriginalReceipt::Register(receipt)
                    | StageS1OriginalReceipt::Revoke(receipt) => receipt,
                    StageS1OriginalReceipt::Intent(_) => unreachable!("authority-only receipt"),
                };
                if &staged.receipt != receipt || event.value() != retained {
                    return Err(PagedActionError::Invalid(
                        "Stage S1 replayed authority original",
                    ));
                }
            }
            let (steps, _step_fee) = step_refs(&prefix.steps, ctx)?;
            let registry = ctx
                .prepare_stage_s1_session_install(
                    SessionAuthorityPrefix {
                        spends: &[],
                        registry: &base.capability_revocation_state.session_delegations,
                        earlier: &steps,
                        world: wire,
                        host_tick: meta.tick,
                    },
                    maximum,
                )?
                .ok_or(PagedActionError::Invalid(
                    "Stage S1 authority replay made no change",
                ))?;
            PreparedStageS1SessionWrite::prepare(
                registry,
                &state.stage_s1_session_allocations,
                &state.roots,
                maximum,
                ctx,
            )
        })
    }
}
