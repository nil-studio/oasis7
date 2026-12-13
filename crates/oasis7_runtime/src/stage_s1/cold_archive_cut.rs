//! Bind a private checkpoint prefix and its original suffix to one reopened writer.
use super::{super::sequencer::LocalFlockSequencer, retired_archive_original::read_extent, *};
use oasis7_cas::archive_manifest::{
    ArchiveManifestPrefixSelection, ArchiveManifestV1, RetainedArchivePrefix,
};
use oasis7_cas::{PinnedCheckpoint, archive_manifest::ArchiveBundleV1};
use oasis7_world_state::{
    control_page_cbor::ControlPageError, snapshot_view::CheckpointNamespacePrefix,
};
use std::ffi::OsStr;

/// Owner configuration and bounds: neither the checkpoint CID nor the epoch.
pub struct ColdArchiveSource<'a> {
    pub genesis_ref: &'a str,
    pub pin_scope: &'a str,
    pub checkpoint_shard: &'a str,
    pub first_segment: u64,
    pub maximum_segments: usize,
    pub max_checkpoint_bytes: u64,
    pub max_checkpoint_chunks: usize,
}

/// Both outputs are isolated staging and must not be attached to a live World.
pub struct ColdArchiveStaging<'a, P> {
    pub scratch: &'a mut File,
    pub pages: &'a mut P,
}

/// Preserve retryable WAL publication errors without flattening them to text.
#[derive(Debug)]
pub enum ColdArchiveCutError {
    Wal(io::Error),
    Archive(WorldError),
    Control(ControlPageError),
}

impl From<io::Error> for ColdArchiveCutError {
    fn from(error: io::Error) -> Self {
        Self::Wal(error)
    }
}

impl From<WorldError> for ColdArchiveCutError {
    fn from(error: WorldError) -> Self {
        Self::Archive(error)
    }
}

impl From<ControlPageError> for ColdArchiveCutError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

/// Selected C image identity and T's committed original evidence. Staging
/// authenticates only included records (possibly none), not reachable closure.
/// The typed C roots and writer remain private; neither grants live authority.
// dark: #8601
pub struct ColdArchiveCut<'lock, 'archive> {
    selected: ArchivedOriginalEndpoint,
    selected_roots: ReservedValue<RootSetV1>,
    committed: WarmOriginalEndpoint,
    inventory: ArchiveInventoryV2,
    scope: WalScope,
    writer: AnchoredWriter,
    lock: &'lock LocalFlockSequencer,
    store: &'archive LocalCasStore,
    pin_scope: &'archive str,
}

impl ColdArchiveCut<'_, '_> {
    pub fn selected_root_digest(&self) -> [u8; 32] {
        self.selected.canonical_roots_digest
    }

    pub fn committed_original(&self) -> &WarmOriginalEndpoint {
        &self.committed
    }

    pub fn observed_wal_tick(&self) -> u64 {
        self.writer.last_tick()
    }

    /// The worker observes the retained prefix before acquiring the writer.
    /// Only the reopened inventory can select that prefix. The caller cannot
    /// supply the next row, its ledger boundary, or the previous manifest CID.
    /// A prepared manifest neither renews pins nor authorizes retirement.
    // dark: #8601
    pub fn prepare_next_archive_manifest<C: FnMut() -> bool>(
        &mut self,
        prefix: &RetainedArchivePrefix<'_>,
        bundle: ArchiveBundleV1,
        maximum_segments: usize,
        work: ArchivedOriginalWork<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<ArchiveManifestV1>, ColdArchiveCutError> {
        let entry = self.prepare_next_sealed_entry(bundle, work, ctx)?;
        ctx.contribute(|ctx| {
            let memory = ctx.memory_budget().clone();
            let proposal = prefix.prepare_successor(
                self.store,
                ArchiveManifestPrefixSelection {
                    pin_scope: self.pin_scope,
                    wal_scope: self.scope.scope_digest(),
                    manifest_cid: self.inventory.archive_manifest_digest(),
                },
                entry,
                maximum_segments,
                &memory,
                &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
            )?;
            ctx.charge_work(1, 0)?;
            Ok(proposal)
        })
    }

    /// Derive data for the next O7AM index entry, not permission to publish it.
    /// The retained bundle must be the immediate physically sealed successor of C.
    pub fn prepare_next_sealed_entry<C: FnMut() -> bool>(
        &mut self,
        bundle: ArchiveBundleV1,
        work: ArchivedOriginalWork<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ArchiveSegmentV1, ColdArchiveCutError> {
        ctx.contribute(|ctx| {
            let memory = ctx.memory_budget().clone();
            ctx.charge_work(3, (size_of::<ArchiveSegmentV1>() + 8 * 32) as u64)?;
            let selected_roots = &self.selected_roots;
            if !selected_roots.uses_budget(&memory) {
                return Err(invalid("successor archive RootSet budget").into());
            }
            let lock = self.lock;
            let inventory = self.inventory;
            let check_selection = |writer: &mut AnchoredWriter, work: &mut AnchorRecoveryWork| {
                if writer.check_archive_checkpoint_heads(work, WalFence::Local(lock))? != inventory
                {
                    return Err(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "committed archive selection changed",
                    ));
                }
                Ok(())
            };
            // Bind the physical successor to the selected tick, ledger, epoch and seal.
            check_selection(&mut self.writer, work.frame_work)?;
            let index = inventory
                .retired_up_to_index()
                .checked_add(1)
                .ok_or_else(|| invalid("archive successor segment index"))?;
            let mut roots_digest = self.selected.canonical_roots_digest;
            let mut terminal = None;
            let sealed = self.writer.open_sealed_segment(
                index,
                &memory,
                work.frame_work,
                WalFence::Local(lock),
                |parent_ledger, frame| {
                    let original = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            work.original_limits,
                        )
                        .map_err(io::Error::other)?;
                    let meta = original.metadata();
                    roots_digest = check_stage_s1_original_root_transition(
                        ctx,
                        &memory,
                        &meta,
                        roots_digest,
                        selected_roots,
                    )?;
                    let (_, observed) = original_tip(ctx, &meta, roots_digest)?;
                    let ledger = observed.ledger;
                    terminal = Some(observed);
                    Ok(ledger)
                },
            )?;
            let info = sealed.info();
            drop(sealed);
            ctx.charge_work(4, 5 * 32)?;
            let terminal = terminal.ok_or_else(|| invalid("archive successor has no original"))?;
            if info.segment_index != index
                || info.scope_digest != self.scope.scope_digest()
                || self.selected.tick.checked_add(1) != Some(info.first_tick)
                || self.selected.ledger != info.previous_ledger
                || terminal.tick != info.last_tick
                || terminal.ledger != info.last_ledger
                || bundle.original.byte_len != info.byte_len
                || bundle.original.hash != info.byte_digest
            {
                return Err(invalid("archive successor bundle or boundary differs").into());
            }
            // Both physical CAS identities and full original EOF must pass.
            stream_retained_cold_wal_bundle(
                self.store,
                self.pin_scope,
                bundle,
                &memory,
                work.physical_bytes,
                |source| read_extent(source, u64::from(info.byte_len), ctx, |_| {}),
            )?;
            ctx.charge_work(1, 0)?;
            check_selection(&mut self.writer, work.frame_work)?;
            ctx.charge_work(1, 0)?;
            Ok(ArchiveSegmentV1 {
                first_tick: info.first_tick,
                last_tick: info.last_tick,
                start_root: self.selected.state_root,
                end_root: terminal.state_root,
                wal_segment_index: index,
                base_checkpoint_cid: inventory.latest_checkpoint_cid(),
                end_receipts_root: terminal.receipts_root,
                bundle,
            })
        })
    }
}

/// Read the committed selection, authenticate the archived originals from
/// the already authenticated parent, and stage its contained records before
/// strictly reopening the physical WAL under one process-held local lock.
/// Scratch/pages are provisional; failure cannot undo authorized tail repair.
// dark: #8601
pub fn recover_cold_archive_cut<'lock, 'archive, C: FnMut() -> bool>(
    store: &'archive LocalCasStore,
    source: ColdArchiveSource<'archive>,
    parent: ArchivedOriginalParent<'_>,
    lock: &'lock LocalFlockSequencer,
    staging: ColdArchiveStaging<'_, impl ValueNodeWriter>,
    work: ArchivedOriginalWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ColdArchiveCut<'lock, 'archive>, ColdArchiveCutError> {
    ctx.contribute(|ctx| {
        ctx.charge_work(
            6,
            (4 * (source.genesis_ref.len() + parent.roots.world_id.len())
                + size_of::<ColdArchiveCut<'_, '_>>()) as u64,
        )?;
        let scope = WalScope::new(&parent.roots.world_id, source.genesis_ref)?;
        let directory = OsStr::new("wal");
        let inventory = ArchiveInventoryV2::read_selected_checkpoint(
            directory,
            scope,
            work.frame_work,
            WalFence::Local(lock),
        )?;
        let index = inventory.retired_up_to_index();
        let tick = inventory.checkpoint_tick();
        let memory = ctx.memory_budget().clone();
        let mut checkpoint = None;
        let archived = scan_archived_originals(
            store,
            ArchivedOriginalSelection {
                pin_scope: source.pin_scope,
                wal_scope: scope,
                manifest_cid: inventory.archive_manifest_digest(),
                maximum_segments: source.maximum_segments,
                segments: source.first_segment..=index,
            },
            parent,
            ArchivedOriginalWork {
                physical_bytes: work.physical_bytes,
                frame_work: work.frame_work,
                original_limits: work.original_limits,
            },
            ctx,
            |original, ctx| {
                let meta = original.metadata();
                if meta.tick == tick {
                    let roots = RootSetV1::from_canonical_bytes_bounded_with_work(
                        meta.next_roots,
                        &memory,
                        MemoryClass::Ordinary,
                        &mut |visits, bytes| {
                            ctx.charge_work(visits, bytes)
                                .map_err(|_| ExecutionError::Aborted)
                        },
                    )
                    .map_err(io::Error::other)?;
                    let digest = hash_roots(ctx, meta.next_roots)?;
                    checkpoint = Some((roots.height, original_tip(ctx, &meta, digest)?));
                }
                Ok(())
            },
        )?;
        let (checkpoint_height, (mut leader_epoch, mut committed)) =
            checkpoint.ok_or_else(|| invalid("selected checkpoint original absent"))?;
        if !inventory.matches_replayed_prefix(
            scope,
            index,
            archived.tick,
            archived.ledger,
            archived.wal_link,
        ) || committed.tick != archived.tick
            || committed.ledger != archived.ledger
            || committed.canonical_roots_digest != archived.canonical_roots_digest
            || leader_epoch != archived.wal_link.epoch
        {
            return Err(invalid("selected checkpoint and original archive disagree").into());
        }

        let observed = store.restore_paid_checkpoint_file(
            source.pin_scope,
            source.checkpoint_shard,
            PinnedCheckpoint {
                world_id: &parent.roots.world_id,
                // This CAS file format calls the RootSet's height its epoch.
                // The WAL leader epoch is independently checked above/below.
                epoch: checkpoint_height,
                manifest_cid: blake3::Hash::from_bytes(inventory.latest_checkpoint_cid()),
                max_bytes: source.max_checkpoint_bytes,
                max_chunks: source.max_checkpoint_chunks,
            },
            staging.scratch,
            &memory,
            CheckpointReadBudget {
                physical_bytes: work.physical_bytes,
                charge_work: &mut |visits, bytes| {
                    ctx.charge_work(visits, bytes).map_err(io::Error::other)
                },
            },
        )?;
        let roots = CheckpointNamespacePrefix {
            byte_len: observed.byte_len,
            blake3: observed.blake3,
            root_set_digest: blake3::Hash::from_bytes(archived.canonical_roots_digest),
        }
        .restore_pages(
            staging.scratch,
            staging.pages,
            &memory,
            &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
        )?;
        // The root digest authenticates logical time; WAL commit tick is separate.
        if roots.height != checkpoint_height {
            return Err(invalid("selected checkpoint original identity").into());
        }
        ctx.charge_work(1, 0)?;

        let (mut writer, ledger) = AnchoredWriter::recover_selected_checkpoint_paid_linked(
            directory,
            scope,
            inventory,
            &memory,
            work.frame_work,
            WalFence::Local(lock),
            |_, parent_ledger, frame| {
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger,
                        },
                        work.original_limits,
                    )
                    .map_err(io::Error::other)?;
                let meta = original.metadata();
                let digest = check_stage_s1_original_root_transition(
                    ctx,
                    &memory,
                    &meta,
                    committed.canonical_roots_digest,
                    &roots,
                )?;
                (leader_epoch, committed) = original_tip(ctx, &meta, digest)?;
                Ok(committed.ledger)
            },
        )?;
        let tip = writer.qualify_intent_tip(WalFence::Local(lock), |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(io::Error::other)
        })?;
        if tip.tick() != committed.tick
            || tip.committed_epoch() != leader_epoch
            || tip.ledger() != ledger
            || ledger != committed.ledger
        {
            return Err(invalid("recovered writer and original cut disagree").into());
        }
        Ok(ColdArchiveCut {
            selected: archived,
            selected_roots: roots,
            committed,
            inventory,
            scope,
            writer,
            lock,
            store,
            pin_scope: source.pin_scope,
        })
    })
}

fn original_tip<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    original: &StageS1OriginalMetadata<'_>,
    digest: [u8; 32],
) -> io::Result<(u64, WarmOriginalEndpoint)> {
    ctx.charge_work(2, (size_of::<WarmOriginalEndpoint>() + 3 * 64) as u64)
        .map_err(io::Error::other)?;
    Ok((
        original.leader_epoch,
        WarmOriginalEndpoint {
            tick: original.tick,
            ledger: original.ledger,
            canonical_roots_digest: digest,
            state_root: root(original.state_root)?,
            authorization_root: root(original.authorization_root)?,
            receipts_root: root(original.receipts_root)?,
        },
    ))
}
