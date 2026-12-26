//! The flock owner alone seals a committed cut. All pins and the restored
//! archive are checked before publishing either head. INVENTORY commits
//! both projections before the first raw segment can be unlinked.
use super::{
    AnchorRecoveryWork, ControlPageContext, FactoryHost, FactoryPages, MemoryClass,
    RetainedPageSource, RootSetV1, StageS1OriginalLimits, WalFence,
};
use oasis7_cas::{
    CheckpointExport, LocalCasStore,
    archive_manifest::{ArchiveManifestV1, ArchiveSegmentV1, WalOriginalV1},
    cold_wal_bundle::seal_wal_segment_to_cas,
};
use oasis7_formal_protocol::incremental_execution::ExecutionError;
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use oasis7_runtime::stage_s1::local_archive::{self, MAX_CHUNKS, MAX_SEGMENTS, PIN_SCOPE};
use oasis7_world_state::{
    control_page_cbor::StageS1OriginalExpectation, snapshot_view::SnapshotView,
};
use std::{io, sync::Arc};

const CHECKPOINT_INTERVAL: u64 = 1000;

fn invalid() -> io::Error {
    io::Error::other("invalid local factory checkpoint")
}

fn historical_roots<C: FnMut() -> bool>(
    canonical: &[u8],
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<ReservedValue<RootSetV1>> {
    let memory = ctx.memory_budget().clone();
    RootSetV1::from_canonical_bytes_bounded_with_work(
        canonical,
        &memory,
        MemoryClass::Ordinary,
        &mut |v, b| ctx.charge_work(v, b).map_err(|_| ExecutionError::Aborted),
    )
    .map_err(io::Error::other)
}

// The codec's reservation owns only the decoded RootSet and its strings.
// A bounded snapshot needs its own immutable copy, including the charge
// handle and Arc allocation, for the whole lifetime of the view.
fn snapshot_root_bytes(roots: &RootSetV1) -> io::Result<usize> {
    size_of::<ReservedValue<RootSetV1>>()
        .checked_add(2 * size_of::<usize>())
        .and_then(|n| n.checked_add(align_of::<ReservedValue<RootSetV1>>() - 1))
        .and_then(|n| n.checked_add(roots.heap_bytes()))
        .ok_or_else(invalid)
}

fn retain_root(
    roots: &RootSetV1,
    memory: &MemoryBudget,
) -> io::Result<Arc<ReservedValue<RootSetV1>>> {
    let fee = memory
        .reserve(snapshot_root_bytes(roots)?, MemoryClass::Ordinary)
        .map_err(io::Error::other)?;
    let owner = fee.retain(roots.clone());
    if owner.reserved_bytes() < snapshot_root_bytes(&owner)? {
        return Err(invalid());
    }
    Ok(Arc::new(owner))
}

fn historical_view<C: FnMut() -> bool>(
    roots: &ReservedValue<RootSetV1>,
    pages: &FactoryPages,
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<SnapshotView<RetainedPageSource>> {
    if !roots.uses_budget(ctx.memory_budget()) {
        return Err(invalid());
    }
    ctx.charge_work(
        4 + roots.state.len() as u64,
        snapshot_root_bytes(roots)? as u64,
    )
    .map_err(io::Error::other)?;
    let roots = retain_root(roots, ctx.memory_budget())?;
    let source = RetainedPageSource::new(pages.store.clone(), pages.reads.clone())
        .map_err(io::Error::other)?;
    SnapshotView::new_bounded(roots, Arc::new(source), ctx).map_err(io::Error::other)
}

fn pin_view<C: FnMut() -> bool>(
    store: &LocalCasStore,
    view: &SnapshotView<RetainedPageSource>,
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<[u8; 32]> {
    let mut file = local_archive::scratch(store)?;
    let memory = ctx.memory_budget().clone();
    let image = view.export_checkpoint_namespace_prefix(
        &mut file,
        &memory,
        &mut local_archive::allowance(),
        || false,
    )?;
    let roots = view.roots();
    let manifest = store
        .stage_checkpoint_file(
            PIN_SCOPE,
            &local_archive::shard(roots.height),
            &mut file,
            CheckpointExport {
                world_id: &roots.world_id,
                epoch: roots.height,
                byte_len: image.byte_len,
                blake3: image.blake3,
                max_chunks: MAX_CHUNKS,
            },
            &memory,
        )
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    let cid = *blake3::Hash::from_hex(&manifest)
        .map_err(io::Error::other)?
        .as_bytes();
    local_archive::verify_checkpoint(store, cid, roots, ctx)?;
    Ok(cid)
}

impl FactoryHost<'_> {
    pub(crate) fn local_checkpoint_due(&self) -> bool {
        let last = self
            .owner
            .writer
            .archive_selection()
            .map_or(0, |s| s.checkpoint_tick());
        self.owner.writer.last_tick().saturating_sub(last) >= CHECKPOINT_INTERVAL
            || self.owner.writer.has_pending_local_seal()
    }

    pub(crate) fn checkpoint_local<C: FnMut() -> bool>(
        &mut self,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<()> {
        let result = self.publish_local(work, limits, ctx);
        if result.is_err() {
            self.owner.writer.require_recovery();
        }
        result
    }

    fn publish_local<C: FnMut() -> bool>(
        &mut self,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<()> {
        let WalFence::Local(lock) = self.reborrow_fence() else {
            return Err(invalid());
        };
        let binding = self.owner.checkpoint_binding();
        let previous = self.owner.writer.archive_selection();
        if binding.tick == previous.map_or(0, |s| s.checkpoint_tick()) {
            return Ok(());
        }
        if self
            .qualify_local_gateway(ctx)
            .map_err(|_| invalid())?
            .tick()
            != binding.tick
        {
            return Err(invalid());
        }
        let retained = self
            .runtime
            .capture_stage_s1_checkpoint_view(ctx)
            .map_err(|_| invalid())?;
        let memory = ctx.memory_budget().clone();
        let writer = &mut self.owner.writer;
        let directory = writer.wal_directory().to_owned();
        let store = local_archive::archive_store(&directory, true)?;
        let last =
            writer.seal_at_checkpoint(binding.tick, binding.ledger, work, WalFence::Local(lock))?;
        if last == 0 || last > MAX_SEGMENTS as u64 {
            return Err(invalid());
        }
        let count = last as usize;
        let _fee = memory
            .reserve(count * size_of::<ArchiveSegmentV1>(), MemoryClass::Ordinary)
            .map_err(io::Error::other)?;
        let mut rows = Vec::with_capacity(count);
        if let Some(selected) = previous {
            let prior =
                local_archive::retained_manifest(&store, binding.scope, selected, &memory, work)?;
            if prior.segments().len() >= count {
                return Err(invalid());
            }
            rows.extend_from_slice(prior.segments());
        }
        let mut base = previous.map(|p| p.latest_checkpoint_cid());
        let mut start = rows.last().map(|r| r.end_root);
        let mut boundary = None;
        for index in rows.len() as u64 + 1..=last {
            let mut end = None;
            let mut sealed = writer.open_sealed_segment(
                index,
                &memory,
                work,
                WalFence::Local(lock),
                |parent_ledger, frame| {
                    let record = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            limits,
                        )
                        .map_err(io::Error::other)?;
                    let meta = record.metadata();
                    if end.is_none() {
                        let parent = historical_roots(meta.parent_roots, ctx)?;
                        match base {
                            None => {
                                if frame.tick != 1 {
                                    return Err(invalid());
                                }
                                // Genesis has no preceding state commitment. Bind
                                // its full canonical RootSet to the first segment.
                                start = Some(ctx.root_digest(&parent).map_err(io::Error::other)?);
                                let view = historical_view(&parent, &self.pages, ctx)?;
                                base = Some(pin_view(&store, &view, ctx)?);
                            }
                            Some(cid) => {
                                local_archive::verify_checkpoint(&store, cid, &parent, ctx)?
                            }
                        }
                    }
                    let next = historical_roots(meta.next_roots, ctx)?;
                    end = Some((
                        next,
                        local_archive::root(meta.state_root)?,
                        local_archive::root(meta.receipts_root)?,
                    ));
                    Ok(meta.ledger)
                },
            )?;
            let info = sealed.info();
            let (next, end_root, end_receipts_root) = end.ok_or_else(invalid)?;
            let bundle = seal_wal_segment_to_cas(
                &store,
                PIN_SCOPE,
                WalOriginalV1 {
                    byte_len: info.byte_len,
                    hash: info.byte_digest,
                },
                &mut sealed,
            )
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
            rows.push(ArchiveSegmentV1 {
                first_tick: info.first_tick,
                last_tick: info.last_tick,
                start_root: start.ok_or_else(invalid)?,
                end_root,
                wal_segment_index: index,
                base_checkpoint_cid: base.ok_or_else(invalid)?,
                end_receipts_root,
                bundle,
            });
            start = Some(end_root);
            if index == last {
                if info.last_tick != binding.tick
                    || info.last_ledger != binding.ledger
                    || &*next != retained.roots()
                {
                    return Err(invalid());
                }
                base = Some(pin_view(&store, &retained, ctx)?);
                boundary = Some(sealed);
            } else {
                let view = historical_view(&next, &self.pages, ctx)?;
                base = Some(pin_view(&store, &view, ctx)?);
            }
        }
        let genesis = rows.first().ok_or_else(invalid)?.start_root;
        let manifest = ArchiveManifestV1::new(
            binding.scope.scope_digest(),
            genesis,
            previous.map(|p| p.archive_manifest_digest()),
            rows,
        )
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
        let digest = store
            .persist_archive_manifest(PIN_SCOPE, &manifest, MAX_SEGMENTS, &memory)
            .map_err(|e| io::Error::other(format!("{e:?}")))?;
        let selected = boundary.ok_or_else(invalid)?.prepare_archive_inventory(
            digest,
            base.ok_or_else(invalid)?,
            work,
        )?;
        local_archive::scan_prefix(
            &directory,
            binding.scope,
            selected,
            &memory,
            work,
            |frame, parent_ledger, row| {
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger,
                        },
                        limits,
                    )
                    .map_err(io::Error::other)?;
                let meta = original.metadata();
                if frame.tick == row.first_tick {
                    let parent = historical_roots(meta.parent_roots, ctx)?;
                    local_archive::verify_checkpoint(
                        &store,
                        row.base_checkpoint_cid,
                        &parent,
                        ctx,
                    )?;
                }
                Ok(meta.ledger)
            },
        )?;
        writer.publish_archive_with_checkpoint_heads(selected, work, WalFence::Local(lock))?;
        self.finish_local_retirement(work, ctx)
    }

    /// Replay already proved all pins and physical links. Re-read the
    /// selected manifest under the same fence to finish a killed cleanup.
    pub(super) fn finish_local_retirement<C: FnMut() -> bool>(
        &mut self,
        work: &mut AnchorRecoveryWork,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<()> {
        let WalFence::Local(lock) = self.reborrow_fence() else {
            return Err(invalid());
        };
        let scope = self.owner.checkpoint_binding().scope;
        let writer = &mut self.owner.writer;
        let selected = writer.check_archive_checkpoint_heads(work, WalFence::Local(lock))?;
        let store = local_archive::archive_store(writer.wal_directory(), false)?;
        let manifest =
            local_archive::retained_manifest(&store, scope, selected, ctx.memory_budget(), work)?;
        for row in manifest.segments() {
            writer.retire_local_segment(
                selected,
                row.wal_segment_index,
                row.bundle.original.hash,
                work,
                lock,
            )?;
        }
        // The archive owns its own CAS. Neither game assets nor any
        // pinned checkpoint, manifest or compressed original are GC targets.
        let required = [
            selected.archive_manifest_digest(),
            selected.latest_checkpoint_cid(),
        ]
        .into_iter()
        .chain(
            manifest
                .segments()
                .iter()
                .flat_map(|r| [r.base_checkpoint_cid, r.bundle.cid]),
        );
        // Maintenance is optional under pressure. Never consume recovery's
        // remaining work budget or poison a healthy recovered control page.
        let mut gc = oasis7_cas::ArchiveGcWork {
            operations: 256_000_000,
            bytes: 1 << 30,
        };
        if store
            .prune_archive_orphans(
                PIN_SCOPE,
                MAX_CHUNKS,
                required,
                ctx.memory_budget(),
                &mut gc,
            )?
            .is_none()
        {
            eprintln!(
                "Stage S1 archive GC deferred by budget at checkpoint {}, retrying on next checkpoint or restart",
                selected.checkpoint_tick()
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn historical_snapshot_prepays_complete_root_owner_until_last_reader() {
        let roots = RootSetV1::empty("archive-owner".into(), [9; 32]).unwrap();
        let charge = snapshot_root_bytes(&roots).unwrap();
        let short = MemoryBudget::new(charge - 1, 0).unwrap();
        assert!(retain_root(&roots, &short).is_err());
        assert_eq!(short.used(), 0);
        let exact = MemoryBudget::new(charge, 0).unwrap();
        let owner = retain_root(&roots, &exact).unwrap();
        let reader = Arc::clone(&owner);
        drop(owner);
        assert_eq!(**reader, roots);
        assert!(reader.uses_budget(&exact));
        assert_eq!(reader.reserved_bytes(), charge);
        assert_eq!(exact.used(), charge);
        drop(reader);
        assert_eq!(exact.used(), 0);
    }
}
