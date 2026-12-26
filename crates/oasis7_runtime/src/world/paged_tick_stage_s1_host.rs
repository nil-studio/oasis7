//! One paid transaction and one durable decision for the entire queue.
use super::*;
use crate::stage_s1::{dedup_table::DedupSlot64, host_contract::actor_key_digest};
use crate::world::stage_s1_batch::{
    FactoryError as Error, FactoryGenesis, FactoryInput, FactoryParent, FactoryProfile,
    FactoryStorage, RecoveredFactory,
};
use install::BatchFailure;
use oasis7_client_api::orthogonal_response::{AuthorityOperation, IntentReceipt};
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

#[cfg(any(test, not(target_os = "linux")))]
use crate::stage_s1::anchored_writer::AnchoredWriter;
use crate::stage_s1::{
    anchored_writer::{WalFence, WalScope},
    archived_originals::check_stage_s1_original_root_transition,
    dedup_table::{DedupCheckpointBinding, DedupTable},
};
use oasis7_world_state::control_page_cbor::StageS1OriginalRecord;

// The only replay constructor is inside the physical recovery visitor.
// Never lend the provisional Runtime or table to that visitor's caller.
enum Source<'a, 'wire, 'lock> {
    Live(
        QualifiedIntentAppend<'lock>,
        WalFence<'a>,
        Option<&'a mut dyn FnMut() -> u64>,
        FactoryInput<'a, 'wire>,
    ),
    Physical(&'wire StageS1OriginalRecord, &'wire [u8]),
}
struct Frame<'a, 'wire, 'lock> {
    world: [u8; 16],
    identity: Identity,
    table: &'a mut DedupTable,
    binding: &'a mut DedupCheckpointBinding,
    source: Source<'a, 'wire, 'lock>,
}

fn intent_receipt(receipt: &StageS1OriginalReceipt) -> Option<IntentReceipt> {
    match receipt {
        StageS1OriginalReceipt::Intent(receipt) => Some(receipt.clone()),
        _ => None,
    }
}

fn resolve_live_leader_epoch(
    tip: &crate::stage_s1::anchored_writer::QualifiedIntentTip,
    fence: &WalFence<'_>,
) -> Option<u64> {
    match (fence, tip.fence_epoch()) {
        (WalFence::Fenced(sequencer, now_ms), Some(fence_epoch))
            if fence_epoch > 0
                && fence_epoch >= tip.committed_epoch()
                && sequencer.lease().world_id == tip.world()
                && sequencer.lease().active_epoch == fence_epoch
                && *now_ms <= sequencer.lease().lease_deadline_ms =>
        {
            Some(fence_epoch)
        }
        (WalFence::Local(_), None) => Some(tip.committed_epoch().max(1)),
        _ => None,
    }
}

impl<R: MerkleNodeReader + ValueNodeReader + Send + Sync> PagedActionWorld<R> {
    /// The Host must lend the table reconstructed with this physical writer.
    /// Only return receipts after the Runtime owner and streams both advance.
    // dark: #8601
    pub fn prepare_stage_s1_batch<S: FactoryStorage, C: FnMut() -> bool>(
        &mut self,
        parent: FactoryParent<'_, '_>,
        input: FactoryInput<'_, '_>,
        profile: FactoryProfile<'_>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Error> {
        if input.wires.is_empty() {
            return Err(invalid().into());
        }
        self.prepare_live_batch(parent, None, input, profile, storage, ctx, intent_receipt)
    }

    /// Execute one consensus-fenced Stage S1 batch while re-sampling `clock_ms`
    /// right before physical WAL confirmation so lease expiration during worker
    /// execution fails closed prior to durable commit.
    pub fn prepare_fenced_stage_s1_batch<S: FactoryStorage, C: FnMut() -> bool>(
        &mut self,
        parent: FactoryParent<'_, '_>,
        clock_ms: &mut dyn FnMut() -> u64,
        input: FactoryInput<'_, '_>,
        profile: FactoryProfile<'_>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<IntentReceipt>>, Error> {
        if input.wires.is_empty() || !matches!(parent.fence, WalFence::Fenced(_, _)) {
            return Err(invalid().into());
        }
        self.prepare_live_batch(
            parent,
            Some(clock_ms),
            input,
            profile,
            storage,
            ctx,
            intent_receipt,
        )
    }

    /// Commit signed authority originals without advancing simulation time.
    /// Return the native receipts only after the same WAL and Runtime install.
    // dark: #8600
    pub fn prepare_stage_s1_authority_batch<S: FactoryStorage, C: FnMut() -> bool>(
        &mut self,
        parent: FactoryParent<'_, '_>,
        input: FactoryInput<'_, '_>,
        profile: FactoryProfile<'_>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<Vec<AuthorityOperation>>, Error> {
        if input.authority.is_empty() || !input.wires.is_empty() {
            return Err(invalid().into());
        }
        self.prepare_live_batch(
            parent,
            None,
            input,
            profile,
            storage,
            ctx,
            |receipt| match receipt {
                StageS1OriginalReceipt::Register(receipt)
                | StageS1OriginalReceipt::Revoke(receipt) => Some(receipt.clone()),
                StageS1OriginalReceipt::Intent(_) => None,
            },
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "Internal live batch helper threads optional fenced lease clock callback alongside parent, input, profile, storage, budget, and receipt projection."
    )]
    fn prepare_live_batch<'a, S: FactoryStorage, C: FnMut() -> bool, T>(
        &mut self,
        parent: FactoryParent<'a, '_>,
        clock_ms: Option<&'a mut dyn FnMut() -> u64>,
        input: FactoryInput<'a, '_>,
        profile: FactoryProfile<'_>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
        collect_receipt: impl Fn(&StageS1OriginalReceipt) -> Option<T>,
    ) -> Result<ReservedValue<Vec<T>>, Error> {
        let FactoryParent {
            append,
            fence,
            binding,
            table,
        } = parent;
        let tip = append.tip();
        if tip.dedup_binding() != *binding {
            return Err(invalid().into());
        }
        let leader_epoch = resolve_live_leader_epoch(tip, &fence).ok_or_else(invalid)?;
        let identity = Identity {
            tick: binding.tick.checked_add(1).ok_or_else(invalid)?,
            leader_epoch,
            parent_ledger: binding.ledger,
        };
        self.apply_factory_frame(
            Frame {
                identity,
                world: tip.world(),
                table,
                binding,
                source: Source::Live(append, fence, clock_ms, input),
            },
            profile,
            storage,
            ctx,
            collect_receipt,
        )
    }

    /// Consume genesis. Even a bad last frame drops all provisional changes.
    // dark: #8601
    pub fn recover_stage_s1_batches<'worker, S: FactoryStorage, C: FnMut() -> bool>(
        mut self,
        genesis: FactoryGenesis<'_>,
        profile: impl Fn() -> FactoryProfile<'worker>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RecoveredFactory<R>, Error> {
        let FactoryGenesis {
            directory,
            scope,
            fence,
            work,
        } = genesis;
        let manifest = &self.state().world.chain_resource_manifest;
        let name = manifest.genesis_ref.as_deref().ok_or_else(invalid)?;
        ctx.charge_work(4, 2 * (manifest.world_id.len() + name.len()) as u64)
            .map_err(PagedActionError::from)?;
        if self.roots().height != 0
            || !self.state().memory.same_pool(ctx.memory_budget())
            || scope != WalScope::new(&manifest.world_id, name).map_err(Error::History)?
        {
            return Err(invalid().into());
        }
        let memory = ctx.memory_budget().clone();
        ctx.qualify_owned_control_allocations()
            .map_err(PagedActionError::from)?;
        ctx.charge_work(1, DedupTable::allocation_bytes() as u64)
            .map_err(PagedActionError::from)?;
        let mut table = DedupTable::new_paid(&memory).map_err(Error::History)?;
        let mut binding = DedupCheckpointBinding {
            scope,
            tick: 0,
            ledger: [0; 32],
        };
        #[cfg(target_os = "linux")]
        let wire = oasis7_proto::orthogonal_intent::world_wire_id(&manifest.world_id, name);
        #[cfg(target_os = "linux")]
        use crate::stage_s1::local_archive::{self, ArchiveFrame};
        let mut apply = |world: [u8; 16],
                         parent_ledger: [u8; 32],
                         frame: &crate::stage_s1::command_wal::WalFrame,
                         #[cfg(target_os = "linux")] archive: Option<ArchiveFrame<'_>>|
         -> io::Result<[u8; 32]> {
            let identity = Identity {
                tick: frame.tick,
                leader_epoch: frame.epoch,
                parent_ledger,
            };
            let limits = profile();
            let original = ctx
                .decode_stage_s1_original_record(&frame.payload, identity, limits.original)
                .map_err(io::Error::other)?;
            ctx.check_stage_s1_original_authority_events(&original, world)
                .map_err(io::Error::other)?;
            let previous = ctx.root_digest(self.roots()).map_err(io::Error::other)?;
            let digest = check_stage_s1_original_root_transition(
                ctx,
                &memory,
                &original.metadata(),
                previous,
                self.roots(),
            )?;
            #[cfg(target_os = "linux")]
            if let Some(ref evidence) = archive {
                let row = evidence.row;
                if frame.tick == row.first_tick {
                    if frame.tick == 1 && row.start_root != previous {
                        return Err(io::Error::other("archive genesis RootSet"));
                    }
                    local_archive::verify_checkpoint(
                        evidence.store,
                        row.base_checkpoint_cid,
                        self.roots(),
                        ctx,
                    )?;
                }
                if frame.tick == row.last_tick
                    && (local_archive::root(original.metadata().state_root)? != row.end_root
                        || local_archive::root(original.metadata().receipts_root)?
                            != row.end_receipts_root)
                {
                    return Err(io::Error::other("archive original endpoint"));
                }
            }
            self.apply_factory_frame(
                Frame {
                    world,
                    identity,
                    binding: &mut binding,
                    table: &mut table,
                    source: Source::Physical(&original, &frame.payload),
                },
                limits,
                storage,
                ctx,
                intent_receipt,
            )
            .map_err(|_| io::Error::other("factory frame reexecution"))?;
            if ctx.root_digest(self.roots()).map_err(io::Error::other)? != digest {
                return Err(io::Error::other("factory replay roots"));
            }
            #[cfg(target_os = "linux")]
            if let Some(evidence) = archive
                && frame.tick == evidence.selected.checkpoint_tick()
            {
                local_archive::verify_checkpoint(
                    evidence.store,
                    evidence.selected.latest_checkpoint_cid(),
                    self.roots(),
                    ctx,
                )?;
            }
            Ok(binding.ledger)
        };
        #[cfg(target_os = "linux")]
        let (writer, ledger) = local_archive::recover_local(
            FactoryGenesis {
                directory,
                scope,
                fence,
                work,
            },
            wire,
            &memory,
            &mut apply,
        )
        .map_err(Error::History)?;
        #[cfg(not(target_os = "linux"))]
        let (writer, ledger) = AnchoredWriter::recover_genesis_paid_linked(
            directory, scope, [0; 32], &memory, work, fence, &mut apply,
        )
        .map_err(Error::History)?;
        if writer.last_tick() != binding.tick || ledger != binding.ledger {
            return Err(invalid().into());
        }
        Ok(RecoveredFactory {
            runtime: self,
            writer,
            table,
            binding,
        })
    }

    fn apply_factory_frame<S: FactoryStorage, C: FnMut() -> bool, T>(
        &mut self,
        frame: Frame<'_, '_, '_>,
        profile: FactoryProfile<'_>,
        storage: &mut S,
        ctx: &mut ControlPageContext<'_, C>,
        collect_receipt: impl Fn(&StageS1OriginalReceipt) -> Option<T>,
    ) -> Result<ReservedValue<Vec<T>>, Error> {
        let Frame {
            world,
            identity,
            binding,
            table,
            source: input,
        } = frame;
        let tick = identity.tick;
        if binding.tick.checked_add(1) != Some(tick)
            || identity.parent_ledger != binding.ledger
            || self.roots().height != binding.tick
            || !self.state().memory.same_pool(ctx.memory_budget())
            || !table.uses_paid_budget(ctx.memory_budget())
        {
            return Err(invalid().into());
        }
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
                let mut sink = storage.visible(profile.cancelled);
                let control = IndexedCommandControl::new(
                    &mut tx,
                    source.as_ref(),
                    &mut sink,
                    ctx,
                    8192,
                    maximum,
                )
                .map_err(PagedActionError::from)?;
                let done = match &input {
                    Source::Live(
                        append,
                        _,
                        _,
                        FactoryInput {
                            authority,
                            wires,
                            assets,
                        },
                    ) => TickFrame::execute_stage_s1_fifo(
                        self,
                        &control,
                        QueueInput {
                            watermarks: streams,
                            writer: append,
                            authority,
                            wires,
                            assets,
                        },
                        &mut worker,
                        maximum,
                    ),
                    Source::Physical(original, _) => TickFrame::reexecute_stage_s1_original(
                        self,
                        &control,
                        (streams, original),
                        identity,
                        limits,
                        &mut worker,
                        maximum,
                    ),
                }
                .map_err(execution)?;
                done.detach_original()?
            };
            let expected = tx.guard();
            let sealed = tx
                .seal_with_binding_with_work(&expected, &guard, cut.time, &mut |v, b| {
                    ctx.charge_work(v, b).map_err(|_| ExecutionError::Aborted)
                })
                .map_err(PagedActionError::from)?;
            (cut, sealed)
        };
        // Immutable content may be orphaned on rejection. Never expose its
        // new roots until the frame is durable or matched in physical history.
        let mut poll = || false;
        let mut sink = storage
            .begin(profile.cancelled, &mut poll)
            .map_err(Error::History)?;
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
        S::finish(sink).map_err(Error::History)?;
        let operations = cut.ledger.originals();
        let count = operations.len();
        let fee = memory
            .reserve(count * size_of::<T>(), MemoryClass::Ordinary)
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
            }
            if let Some(receipt) = collect_receipt(&op.receipt) {
                receipts.push(receipt);
            }
        }
        let receipts = fee.retain(receipts);
        let updates = table
            .prepare_publish_batch(&slots, &memory, &mut |v, b| {
                ctx.charge_work(v, b).map_err(io::Error::other)
            })
            .map_err(Error::History)?;
        let seal: (&SealedExecutionBindingV1, &RootSetV1) =
            (sealed.binding(), &sealed.transition().record.after);
        let ledger = match input {
            Source::Physical(_, payload) => {
                cut.transfer(self, identity, seal, limits, ctx, |ready, ctx| {
                    ctx.charge_work(1, payload.len() as u64)?;
                    if ready.image.payload() != payload {
                        return Err(invalid().into());
                    }
                    Ok(ready.image.ledger())
                })?
            }
            Source::Live(append, fence, clock, _) => cut.commit_factory_batch(
                self,
                (identity, limits),
                seal,
                ctx,
                append,
                |writer, frame, ledger, ctx| {
                    let commit_fence = match (fence, clock) {
                        (WalFence::Fenced(sequencer, pre_now), Some(clock_fn)) => {
                            WalFence::Fenced(sequencer, clock_fn().max(pre_now))
                        }
                        (other, _) => other,
                    };
                    let confirmed =
                        writer.commit_prepared_confirmed(frame, ledger, commit_fence, |v, b| {
                            ctx.charge_work(v, b).map_err(io::Error::other)
                        })?;
                    Ok((confirmed, ledger))
                },
            )?,
        };
        updates.install();
        binding.tick = tick;
        binding.ledger = ledger;
        Ok(receipts)
    }
}

#[cfg(test)]
mod fenced_leader_epoch_tests {
    use super::*;
    use crate::stage_s1::sequencer::{EpochFencedSequencer, LocalFlockSequencer};

    fn temp_dir(tag: &str) -> std::path::PathBuf {
        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "o7-s1-epoch-{tag}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn resolve_live_leader_epoch_rejects_cross_mode_mismatch_expired_lease_and_binds_exact_epoch() {
        let dir = temp_dir("modes");
        let scope = WalScope::new("world-9410", "genesis-9410").unwrap();
        let wire = oasis7_proto::orthogonal_intent::world_wire_id("world-9410", "genesis-9410");
        let foreign_wire =
            oasis7_proto::orthogonal_intent::world_wire_id("other-9410", "genesis-9410");
        let local_lock = LocalFlockSequencer::acquire(&dir.join("local")).unwrap();
        let fenced_lease_dir = dir.join("fenced-lease");
        std::fs::create_dir_all(&fenced_lease_dir).unwrap();
        let foreign_lease_dir = dir.join("foreign-lease");
        std::fs::create_dir_all(&foreign_lease_dir).unwrap();
        let fenced_lock =
            EpochFencedSequencer::acquire(&fenced_lease_dir.join("LEASE"), wire, 10, 100).unwrap();
        let foreign_lock = EpochFencedSequencer::acquire(
            &foreign_lease_dir.join("FOREIGN_LEASE"),
            foreign_wire,
            10,
            100,
        )
        .unwrap();

        let local_wal = dir.join("local").join("wal");
        let mut local_writer = AnchoredWriter::create_genesis(
            &local_wal,
            scope,
            [0; 32],
            WalFence::Local(&local_lock),
        )
        .unwrap();
        let local_append = local_writer
            .qualify_intent_append(WalFence::Local(&local_lock), |_, _| Ok(()))
            .unwrap();
        assert_eq!(
            resolve_live_leader_epoch(local_append.tip(), &WalFence::Local(&local_lock)),
            Some(1)
        );
        // Never allow a local unfenced tip to satisfy a consensus-fenced batch.
        assert_eq!(
            resolve_live_leader_epoch(local_append.tip(), &WalFence::Fenced(&fenced_lock, 20)),
            None
        );

        let fenced_wal = fenced_lease_dir.join("wal");
        let mut fenced_writer = AnchoredWriter::create_genesis(
            &fenced_wal,
            scope,
            [0; 32],
            WalFence::Fenced(&fenced_lock, 20),
        )
        .unwrap();
        let fenced_append = fenced_writer
            .qualify_intent_append(WalFence::Fenced(&fenced_lock, 20), |_, _| Ok(()))
            .unwrap();
        let expected_epoch = fenced_append.tip().fence_epoch().unwrap();
        assert_eq!(
            resolve_live_leader_epoch(fenced_append.tip(), &WalFence::Fenced(&fenced_lock, 100)),
            Some(expected_epoch)
        );
        // Expired lease timestamp (> lease_deadline_ms=100) or foreign lease world must fail closed.
        assert_eq!(
            resolve_live_leader_epoch(fenced_append.tip(), &WalFence::Fenced(&fenced_lock, 101)),
            None
        );
        assert_eq!(
            resolve_live_leader_epoch(fenced_append.tip(), &WalFence::Fenced(&foreign_lock, 20)),
            None
        );
        // Never allow a fenced tip to fall back to local unfenced mode.
        assert_eq!(
            resolve_live_leader_epoch(fenced_append.tip(), &WalFence::Local(&local_lock)),
            None
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
