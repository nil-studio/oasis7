//! Bind a private checkpoint prefix and its original suffix to one reopened writer.
use super::{super::sequencer::LocalFlockSequencer, *};
use oasis7_cas::PinnedCheckpoint;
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
/// There is no typed RootSet, writer extraction, or live authority.
// dark: #8601
pub struct ColdArchiveCut<'lock> {
    selected_root_digest: [u8; 32],
    committed: WarmOriginalEndpoint,
    writer: AnchoredWriter,
    _lock: &'lock LocalFlockSequencer,
}

impl ColdArchiveCut<'_> {
    pub fn selected_root_digest(&self) -> [u8; 32] {
        self.selected_root_digest
    }

    pub fn committed_original(&self) -> &WarmOriginalEndpoint {
        &self.committed
    }

    pub fn observed_wal_tick(&self) -> u64 {
        self.writer.last_tick()
    }
}

/// Read the committed selection, authenticate the archived originals from
/// the already authenticated parent, and stage its contained records before
/// strictly reopening the physical WAL under one process-held local lock.
/// Scratch/pages are provisional; failure cannot undo authorized tail repair.
// dark: #8601
pub fn recover_cold_archive_cut<'lock, C: FnMut() -> bool>(
    store: &LocalCasStore,
    source: ColdArchiveSource<'_>,
    parent: ArchivedOriginalParent<'_>,
    lock: &'lock LocalFlockSequencer,
    staging: ColdArchiveStaging<'_, impl ValueNodeWriter>,
    work: ArchivedOriginalWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ColdArchiveCut<'lock>, ColdArchiveCutError> {
    ctx.contribute(|ctx| {
        ctx.charge_work(
            6,
            (4 * (source.genesis_ref.len() + parent.roots.world_id.len())
                + size_of::<ColdArchiveCut<'_>>()) as u64,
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
            selected_root_digest: archived.canonical_roots_digest,
            committed,
            writer,
            _lock: lock,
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
