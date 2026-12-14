//! Reserve IDs and execute admitted originals in the same indexed transaction.
//! The returned continuation retains the asset lease and pending allocator.
//! Neither can be installed or acknowledged here.
use super::super::super::industry_output::IndustryOutput;
use super::super::super::{
    IndexedCommandControl, PagedActionWorld,
    stage_s1_authority::{Admitted, BatchSource, ParentStreams, StageS1AuthorityFailure},
};
use super::super::FactoryDepreciationRoute;
use super::*;
use crate::stage_s1::anchored_writer::QualifiedIntentAppend;
use crate::world::paged_actions::stage_s1_session_owner::PreparedStageS1SessionWrite;
use crate::world::{
    paged_actions::{
        PagedActionOutcome, PagedActionRequest, action_contribution::ActionContributionIo,
    },
    stage_s1_paid_gameplay::factory_action,
};
use oasis7_cas::verified_retention::VerifiedAssetScope;
use oasis7_proto::memory_budget::ReservedValue;
#[path = "paged_tick_stage_s1_output.rs"]
mod output;
#[path = "paged_tick_stage_s1_replay.rs"]
mod replay;
#[path = "paged_tick_stage_s1_seal.rs"]
mod seal;
use oasis7_proto::{memory_budget::MemoryClass, orthogonal_intent::MAX_INTENT_BYTES};
use oasis7_world_state::{
    control_page_cbor::{
        ActionOwnerMetadata, EffectOwnerMetadata, indexed_action_count, read_action_owner_metadata,
        write_action_owner_metadata,
    },
    session_delegation::SessionAuthorityOriginal,
};
use output::Commitments;

pub(in super::super::super) enum QueueFailure {
    Admission(StageS1AuthorityFailure),
    Tail(epochs::TailError),
    Execution(NativeBuildFifoFailure),
}

pub(in super::super::super) struct QueueInput<'a, 'wire, 'lock> {
    pub(in super::super::super) watermarks: ParentStreams<'a>,
    pub(in super::super::super) writer: &'wire QualifiedIntentAppend<'lock>,
    pub(in super::super::super) authority: &'a [SessionAuthorityOriginal<'a>],
    pub(in super::super::super) wires: &'a [&'wire [u8]],
    pub(in super::super::super) assets: &'wire VerifiedAssetScope,
}

pub(in super::super::super) struct Executed<
    'wire,
    'frame,
    'io,
    'parent,
    'ctx,
    R: MerkleNodeReader,
    W,
    C,
> {
    pub(in super::super::super) frame: TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    pub(in super::super::super) consensus: Option<ReservedValue<crate::TickConsensusRecord>>,
    pub(in super::super::super) roots: Commitments,
    pub(in super::super::super) sessions: Option<PreparedStageS1SessionWrite>,
    pub(in super::super::super) batch: Admitted<'wire>,
    maximum: usize,
    industry: Option<IndustryOutput>,
    pub(in super::super::super) effects: EffectOwnerMetadata,
    guard: oasis7_formal_protocol::incremental_execution::PreparedGuard,
    pub(in super::super::super) allocator: ActionOwnerMetadata,
}

fn invalid() -> PagedActionError {
    PagedActionError::Invalid("Stage S1 indexed queue binding")
}

struct BoundQueue {
    ids: [Option<u64>; 128],
    cursor: usize,
    allocator: ActionOwnerMetadata,
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super::super) fn execute_stage_s1_fifo<'wire>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        input: QueueInput<'_, 'wire, '_>,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<Executed<'wire, 'frame, 'io, 'parent, 'ctx, R, W, C>, QueueFailure> {
        Self::execute_originals(
            owner,
            control,
            (
                input.watermarks,
                BatchSource::Live {
                    parent: input.writer.tip(),
                    assets: input.assets,
                },
            ),
            input.authority,
            input.wires,
            worker,
            maximum,
        )
    }
    fn execute_originals<'wire>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        input: (ParentStreams<'_>, BatchSource<'wire>),
        authority: &[SessionAuthorityOriginal<'_>],
        wires: &[&'wire [u8]],
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<Executed<'wire, 'frame, 'io, 'parent, 'ctx, R, W, C>, QueueFailure> {
        let result = (|| {
            let fatal = |e| QueueFailure::Execution(NativeBuildFifoFailure::Control(e));
            let mut frame = Self::begin(owner, control).map_err(fatal)?;
            let advance = frame
                .select_batch_clock(authority, wires, maximum)
                .map_err(fatal)?;
            let batch = frame
                .admit_originals(input.0, input.1, authority, wires, maximum)
                .map_err(QueueFailure::Admission)?;
            let mut queue = frame
                .enqueue_business(&batch, owner.metadata(), maximum)
                .map_err(fatal)?;
            let (frame, consensus) = if advance {
                let phase = frame
                    .depreciate_before_fifo(FactoryDepreciationRoute::WithModules(worker), maximum)
                    .map_err(|e| QueueFailure::Execution(NativeBuildFifoFailure::Event(e)))?;
                let mut drained = phase
                    .publish_native_fifo(worker, maximum, |frame, id, result| {
                        frame.skip_expired(&mut queue, &batch, maximum)?;
                        if queue.ids.get(queue.cursor) != Some(&Some(id)) {
                            return Err(invalid());
                        }
                        frame.record_stage_s1_build(&batch, Some((id, result)), maximum)?;
                        queue.cursor += 1;
                        Ok(())
                    })
                    .map_err(QueueFailure::Execution)?;
                drained
                    .frame
                    .skip_expired(&mut queue, &batch, maximum)
                    .map_err(fatal)?;
                let done = drained
                    .settle_economy(worker, maximum, |_| {
                        Err(PagedActionError::Invalid(
                            "Stage S1 requires validation checkpoint",
                        ))
                    })
                    .and_then(|phase| phase.settle_world_rules(worker, maximum))
                    .and_then(|phase| phase.settle_builtin_gameplay(worker, maximum))
                    .map_err(QueueFailure::Execution)?
                    .settle_organization(worker, maximum)
                    .map_err(QueueFailure::Tail)?
                    .settle_epochs(worker, maximum)
                    .map_err(|e| QueueFailure::Execution(NativeBuildFifoFailure::Event(e)))?;
                (done.frame, Some(done.consensus))
            } else {
                frame
                    .skip_expired(&mut queue, &batch, maximum)
                    .map_err(fatal)?;
                (frame, None)
            };
            if queue.cursor != batch.ordered.len() {
                return Err(fatal(invalid()));
            }
            let mut frame = frame;
            let roots = frame.batch_commitments(&batch, maximum).map_err(fatal)?;
            let sessions = frame
                .prepare_stage_s1_session_write(roots.tick, maximum)
                .map_err(fatal)?;
            let industry = advance
                .then(|| frame.prepare_industry_output(maximum))
                .transpose()
                .map_err(fatal)?;
            let (guard, effects) = frame.write_batch_effects().map_err(fatal)?;
            Ok(Executed {
                maximum,
                industry,
                guard,
                effects,
                frame,
                consensus,
                roots,
                sessions,
                batch,
                allocator: queue.allocator,
            })
        })();
        if result.is_err() {
            Self::abort_batch(control)
        }
        result
    }
    fn abort_batch(control: &IndexedCommandControl<'_, '_, '_, R, W, C>) {
        control.with_io(|tx, _, _, ctx| {
            let failed = || ControlPageError::Invalid("Stage S1 FIFO aborted");
            let _ = tx.contribute::<(), _>(|_| Err(failed()));
            let _ = ctx.contribute::<(), _>(|_| Err(failed()));
        });
    }

    fn skip_expired(
        &mut self,
        queue: &mut BoundQueue,
        batch: &Admitted<'_>,
        maximum: usize,
    ) -> Result<(), PagedActionError> {
        while queue.cursor < batch.ordered.len() && queue.ids[queue.cursor].is_none() {
            self.record_stage_s1_build(batch, None, maximum)?;
            queue.cursor += 1;
        }
        Ok(())
    }

    fn enqueue_business(
        &self,
        batch: &Admitted<'_>,
        mut allocator: ActionOwnerMetadata,
        maximum: usize,
    ) -> Result<BoundQueue, PagedActionError> {
        self.control.with_io(|tx, source, sink, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    let tick = batch.tick;
                    let count = batch.ordered.len();
                    ctx.charge_work(count as u64, std::mem::size_of::<BoundQueue>() as u64)?;
                    // No unrelated front may be attributed to a new signed original.
                    // Expiry-only batches do not advance simulation time.
                    // The legacy paid group replay has no module sandbox, so
                    // never export a subscriber-extended range to that profile.
                    let modules = self.modules.view();
                    let module_profile =
                        || PagedActionError::Unsupported("Stage S1 FIFO module replay");
                    if modules.iter_active(ctx)?.next(ctx)?.is_some() {
                        return Err(module_profile());
                    }
                    let mut instances = modules.iter_instances(ctx)?;
                    while let Some((_, instance)) = instances.next(ctx)? {
                        if instance.active {
                            return Err(module_profile());
                        }
                    }
                    if count > 128
                        || !batch.ordered.uses_budget(ctx.memory_budget())
                        || indexed_action_count(tx, source, ctx)? != 0
                        || read_action_owner_metadata(tx, source, ctx)? != allocator
                    {
                        return Err(invalid());
                    }
                    let cap = self.base.runtime_memory_limits.max_pending_actions.max(1) as u64;
                    let mut ids = [None; 128];
                    let mut submitted = 0;
                    for (index, row) in batch.ordered.iter().enumerate() {
                        if row.intent.max_tick_expiry < tick {
                            continue;
                        }
                        if submitted >= cap {
                            return Err(invalid());
                        }
                        // One bounded wire, its built-in specification and a Submitted
                        // outcome. The queue writer pays its own serialized DATA.
                        let bytes =
                            MAX_INTENT_BYTES * 16 + std::mem::size_of::<PagedActionOutcome>();
                        if bytes > maximum {
                            return Err(invalid());
                        }
                        ctx.charge_work(bytes as u64, bytes as u64)?;
                        let _scratch = ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?;
                        let action = factory_action(&row.envelope).map_err(|_| invalid())?;
                        let mut io = ActionContributionIo {
                            tx,
                            source,
                            sink,
                            ctx,
                            metadata: &mut allocator,
                            maximum_pending: cap,
                            maximum_original: maximum,
                        };
                        let PagedActionOutcome::Submitted(id) =
                            io.apply(PagedActionRequest::Submit(action))?
                        else {
                            return Err(invalid());
                        };
                        ids[index] = Some(id);
                        submitted += 1;
                    }
                    if indexed_action_count(tx, source, ctx)? != submitted {
                        return Err(invalid());
                    }
                    if submitted != 0 {
                        write_action_owner_metadata(tx, source, sink, ctx, allocator)?;
                    }
                    Ok(BoundQueue {
                        ids,
                        cursor: 0,
                        allocator,
                    })
                })
            })
        })
    }
}
