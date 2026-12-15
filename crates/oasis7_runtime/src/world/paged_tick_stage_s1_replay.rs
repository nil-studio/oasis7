//! Re-execute signed originals without a live writer or a CAS admission lease.
//! The physical reader still owns fencing, stream watermarks and comparison
//! of the independently sealed successor RootSet before publication.
use super::*;
use oasis7_proto::orthogonal_intent::BlobRefList;
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalExpectation as Identity, StageS1OriginalImage, StageS1OriginalKind as Kind,
    StageS1OriginalLimits as Limits, StageS1OriginalReadError, StageS1OriginalRecord,
    StageS1OriginalWrite,
};

impl<R, W, C> Executed<'_, '_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn replay_image(
        &self,
        identity: Identity,
        parent_roots: &[u8],
        next_roots: &[u8],
        limits: Limits,
    ) -> Result<StageS1OriginalImage, PagedActionError> {
        let frame = &self.frame;
        let operations = frame.stage_s1_batch_operations(&self.batch)?;
        let events = frame
            .commands
            .stage
            .as_ref()
            .ok_or_else(invalid)?
            .private_batch_events(frame.control)?;
        frame.contribute(|ctx| {
            if identity.tick != self.roots.tick {
                return Err(invalid());
            }
            ctx.encode_stage_s1_original_record(
                &StageS1OriginalWrite {
                    identity,
                    deterministic_time_ms: frame.clock.time().saturating_mul(1000),
                    parent_roots,
                    next_roots,
                    state_root: &self.roots.state,
                    authorization_root: &self.roots.authorization,
                    receipts_root: &self.roots.receipts,
                    operations,
                    events,
                    tail: self.roots.tail.clone(),
                    consumed: &BlobRefList::default(),
                },
                limits,
            )
            .map_err(|e| match e {
                StageS1OriginalReadError::Control(c) => c.into(),
                _ => invalid(),
            })
        })
    }
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // dark: #8600
    pub(in super::super::super::super) fn reexecute_stage_s1_original<'wire>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        input: (ParentStreams<'_>, &'wire StageS1OriginalRecord),
        identity: Identity,
        limits: Limits,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> Result<Executed<'wire, 'frame, 'io, 'parent, 'ctx, R, W, C>, QueueFailure> {
        let result = (|| {
            let fatal = |e| QueueFailure::Execution(NativeBuildFifoFailure::Control(e));
            let (watermarks, original) = input;
            let meta = original.metadata();
            let (authority, wires) = control
                .with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            let count = meta.operations.len();
                            if !original.uses_budget(ctx.memory_budget())
                                || count == 0
                                || count > 128
                                || meta.tick != identity.tick
                                || meta.leader_epoch != identity.leader_epoch
                                || meta.parent_ledger != identity.parent_ledger
                            {
                                return Err(invalid());
                            }
                            let a = count * std::mem::size_of::<SessionAuthorityOriginal<'_>>();
                            let b = count * std::mem::size_of::<&[u8]>();
                            // The two index vectors have their own bounded reservation.
                            // The shared execution phase has the same cap as live admission.
                            if a + b > maximum {
                                return Err(invalid());
                            }
                            ctx.charge_work(count as u64, (a + b) as u64)?;
                            let af = ctx.memory_budget().reserve(a, MemoryClass::Ordinary)?;
                            let bf = ctx.memory_budget().reserve(b, MemoryClass::Ordinary)?;
                            let mut authority = Vec::new();
                            let mut wires = Vec::new();
                            authority.try_reserve_exact(count).map_err(|_| invalid())?;
                            wires.try_reserve_exact(count).map_err(|_| invalid())?;
                            if authority.capacity() != count || wires.capacity() != count {
                                return Err(invalid());
                            }
                            for op in meta.operations {
                                match op.kind {
                                    Kind::Register if wires.is_empty() => authority
                                        .push(SessionAuthorityOriginal::Register(&op.original)),
                                    Kind::Revoke if wires.is_empty() => authority
                                        .push(SessionAuthorityOriginal::Revoke(&op.original)),
                                    Kind::Intent => wires.push(op.original.as_slice()),
                                    _ => return Err(invalid()),
                                }
                            }
                            Ok((af.retain(authority), bf.retain(wires)))
                        })
                    })
                })
                .map_err(fatal)?;
            let done = Self::execute_originals(
                owner,
                control,
                (watermarks, BatchSource::Replay(original)),
                &authority,
                &wires,
                worker,
                maximum,
            )?;
            // Re-encode from the private frame, including the real event partition,
            // spends and receipts. The next root bytes are still untrusted at this point.
            let image = done
                .replay_image(identity, meta.parent_roots, meta.next_roots, limits)
                .map_err(fatal)?;
            if image.ledger() != meta.ledger {
                return Err(fatal(invalid()));
            }
            Ok(done)
        })();
        if result.is_err() {
            Self::abort_batch(control)
        }
        result
    }
}
