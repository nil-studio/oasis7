//! One paid transaction and one durable decision for the entire queue.
use super::*;
use crate::stage_s1::{dedup_table::DedupSlot64, host_contract::actor_key_digest};
use crate::world::stage_s1_batch::{
    FactoryError as Error, FactoryInput, FactoryParent, FactoryProfile,
};
use install::BatchFailure;
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_formal_protocol::incremental_execution::{
    AuthorityBinding, ExecutionParent, ExecutionTransaction,
};
use oasis7_world_state::control_page_cbor::StageS1OriginalReceipt;
use std::io;

impl From<BatchFailure> for Error {
    fn from(e: BatchFailure) -> Self {
        match e {
            BatchFailure::Append(e) => Self::Append(e),
            BatchFailure::Prepare(e) => Self::Runtime(e),
            BatchFailure::History(e) => Self::History(e),
        }
    }
}

fn execution(e: QueueFailure) -> Error {
    match e {
        QueueFailure::Admission(StageS1AuthorityFailure::Sequence {
            business_index,
            decision,
        }) => Error::Sequence(business_index, decision),
        QueueFailure::Admission(StageS1AuthorityFailure::Runtime(e))
        | QueueFailure::Execution(NativeBuildFifoFailure::Control(e)) => Error::Runtime(e),
        _ => Error::Runtime(PagedActionError::Unsupported(
            "Stage S1 factory batch execution",
        )),
    }
}

impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    /// The Host must lend the table reconstructed with this physical writer.
    /// Only return receipts after the Runtime owner and streams both advance.
    // dark: #8601
    pub fn prepare_stage_s1_batch<W: ValueNodeWriter, C: FnMut() -> bool>(
        &mut self,
        parent: FactoryParent<'_, '_>,
        input: FactoryInput<'_, '_>,
        profile: FactoryProfile<'_>,
        mut sink: W,
        finish: impl FnOnce(W) -> io::Result<()>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Error> {
        let FactoryParent {
            append,
            fence,
            binding,
            table,
        } = parent;
        let tip = append.tip();
        let tick = binding.tick.checked_add(1).ok_or_else(invalid)?;
        if tip.dedup_binding().scope != binding.scope
            || self.roots().height != binding.tick
            || !self.state().memory.same_pool(ctx.memory_budget())
            || !table.uses_paid_budget(ctx.memory_budget())
        {
            return Err(invalid().into());
        }
        let identity = match &input {
            FactoryInput::Live { .. } if tip.dedup_binding() == *binding => Identity {
                tick,
                leader_epoch: tip.fence_epoch().unwrap_or(tip.committed_epoch()),
                parent_ledger: binding.ledger,
            },
            FactoryInput::Replay { identity, .. }
                if identity.tick == tick && identity.parent_ledger == binding.ledger =>
            {
                *identity
            }
            _ => return Err(invalid().into()),
        };
        let world = tip.world();
        let streams = ParentStreams {
            world,
            tick: binding.tick,
            ledger: binding.ledger,
            table,
        };
        let memory = self.state().memory.clone();
        let source = Arc::clone(&self.state().source);
        let maximum = profile.maximum_owned;
        let limits = profile.original;
        let mut worker = RawCommandWorker {
            executable: profile.executable,
            limits: profile.worker,
            cancelled: profile.cancelled,
            maximum_owned: maximum,
        };
        let mut recovery = None;
        let (cut, sealed) = {
            // RootSetV1 has six fixed digests and the bounded world identifier.
            let bytes = 4096 + self.roots().world_id.len();
            let _roots = memory
                .reserve(bytes, MemoryClass::Ordinary)
                .map_err(PagedActionError::from)?;
            ctx.charge_work(16, bytes as u64)
                .map_err(PagedActionError::from)?;
            let parent = ExecutionParent {
                commit: binding.ledger,
                roots: self.roots().clone(),
                authority: AuthorityBinding {
                    token: binding.scope.scope_digest(),
                    epoch: identity.leader_epoch,
                },
            };
            let guard = parent.fence().map_err(PagedActionError::from)?;
            let mut hash = blake3::Hasher::new_derive_key("oasis7.stage_s1.factory.indexed.v1");
            hash.update(&binding.ledger);
            hash.update(&tick.to_le_bytes());
            let mut tx = ExecutionTransaction::begin(
                parent,
                *hash.finalize().as_bytes(),
                source.as_ref(),
                &memory,
                profile.transaction,
            )
            .map_err(PagedActionError::from)?;
            let cut = {
                let control = IndexedCommandControl::new(
                    &mut tx,
                    source.as_ref(),
                    &mut sink,
                    ctx,
                    8192,
                    maximum,
                )
                .map_err(PagedActionError::from)?;
                let done = match input {
                    FactoryInput::Live {
                        authority,
                        wires,
                        assets,
                    } => TickFrame::execute_stage_s1_fifo(
                        self,
                        &control,
                        QueueInput {
                            watermarks: streams,
                            writer: &append,
                            authority,
                            wires,
                            assets,
                        },
                        &mut worker,
                        maximum,
                    ),
                    FactoryInput::Replay { original, work, .. } => {
                        recovery = Some(work);
                        TickFrame::reexecute_stage_s1_original(
                            self,
                            &control,
                            (streams, original),
                            identity,
                            limits,
                            &mut worker,
                            maximum,
                        )
                    }
                }
                .map_err(execution)?;
                done.detach_original()?
            };
            let expected = tx.guard();
            let sealed = tx
                .seal_with_binding(&expected, &guard, cut.time)
                .map_err(PagedActionError::from)?;
            (cut, sealed)
        };
        // Immutable content may be orphaned on rejection. Never expose its
        // new roots until the frame is durable or matched in physical history.
        for node in &sealed.transition().new_nodes {
            let n = node.bytes.len();
            ctx.charge_work(2, 2 * n as u64)
                .map_err(PagedActionError::from)?;
            let fee = memory
                .reserve(n, MemoryClass::Ordinary)
                .map_err(PagedActionError::from)?;
            sink.put_node(
                *blake3::hash(&node.bytes).as_bytes(),
                fee.retain(node.bytes.clone()),
            )
            .map_err(|_| PagedActionError::Invalid("Stage S1 immutable node publication"))?;
        }
        finish(sink).map_err(Error::History)?;
        let operations = cut.ledger.originals();
        let count = operations.len();
        let fee = memory
            .reserve(count * size_of::<IntentReceipt>(), MemoryClass::Ordinary)
            .map_err(PagedActionError::from)?;
        let _slots = memory
            .reserve(count * size_of::<DedupSlot64>(), MemoryClass::Ordinary)
            .map_err(PagedActionError::from)?;
        let mut receipts = Vec::with_capacity(count);
        let mut slots = Vec::with_capacity(count);
        for op in operations {
            ctx.charge_work(2, 384).map_err(PagedActionError::from)?;
            if let StageS1OriginalReceipt::Intent(receipt) = &op.receipt {
                slots.push(DedupSlot64 {
                    last_seq: receipt.client_seq.get(),
                    session_epoch: receipt.session_epoch,
                    outcome_code: receipt.outcome_code,
                    last_active_window: 0,
                    actor_key_digest: actor_key_digest(world, receipt.actor_pubkey),
                    receipt_hash: receipt.receipt_hash,
                });
                receipts.push(receipt.clone());
            }
        }
        let receipts = fee.retain(receipts);
        let updates = table
            .prepare_publish_batch(&slots, &memory, &mut |v, b| {
                ctx.charge_work(v, b).map_err(io::Error::other)
            })
            .map_err(Error::History)?;
        let seal = (sealed.binding(), &sealed.transition().record.after);
        let ledger = if let Some(work) = recovery {
            let BatchSource::Replay(original) = cut.batch.source else {
                return Err(invalid().into());
            };
            let ledger = original.metadata().ledger;
            cut.install_factory_replay(self, identity, seal, limits, ctx, (append, fence, work))?;
            ledger
        } else {
            cut.commit_factory_batch(
                self,
                (identity, limits),
                seal,
                ctx,
                append,
                |writer, frame, ledger, ctx| {
                    let confirmed =
                        writer.commit_prepared_confirmed(frame, ledger, fence, |v, b| {
                            ctx.charge_work(v, b).map_err(io::Error::other)
                        })?;
                    Ok((confirmed, ledger))
                },
            )?
        };
        updates.install();
        binding.tick = tick;
        binding.ledger = ledger;
        Ok(receipts)
    }
}
