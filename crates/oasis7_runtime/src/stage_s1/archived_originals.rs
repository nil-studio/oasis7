//! Authenticate sealed original records before isolated archive replay.
use super::{
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
    archive_inventory::ArchiveInventoryV2,
    archived_checkpoint_namespace::{
        ArchivedNamespaceCheckpoint, restore_archived_checkpoint_namespace,
    },
    archived_wal_scan::{ArchivedWalLink, ArchivedWalSegment, scan_archived_wal_segment_linked},
};
use oasis7_cas::{
    CheckpointReadBudget, LocalCasStore, archive_manifest::ArchiveSegmentV1,
    cold_wal_bundle::stream_retained_cold_wal_bundle,
};
use oasis7_formal_protocol::{
    incremental_execution::{ExecutionError, RootSetV1},
    incremental_value::ValueNodeWriter,
};
use oasis7_proto::{
    memory_budget::{MemoryBudget, MemoryClass, ReservedValue},
    world_error::WorldError,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalMetadata,
    StageS1OriginalRecord,
};
use std::{fs::File, io, ops::RangeInclusive};

#[path = "cold_archive_cut.rs"]
mod cold_archive_cut;
pub use cold_archive_cut::{
    ColdArchiveCut, ColdArchiveCutError, ColdArchiveSource, ColdArchiveStaging,
    recover_cold_archive_cut,
};

#[path = "retired_archive_original.rs"]
mod retired_archive_original;
pub use retired_archive_original::{RetiredOriginalSelection, verify_retired_archive_original};

/// The exact manifest selected by the caller's trusted archive authority.
pub struct ArchivedOriginalSelection<'a> {
    pub pin_scope: &'a str,
    pub wal_scope: WalScope,
    pub manifest_cid: [u8; 32],
    pub maximum_segments: usize,
    pub segments: RangeInclusive<u64>,
}

/// The authenticated state preceding the selected archive segment.
#[derive(Clone, Copy)]
pub struct ArchivedOriginalParent<'a> {
    pub checkpoint_cid: [u8; 32],
    pub durable_tick: u64,
    pub ledger: [u8; 32],
    pub wal_link: ArchivedWalLink,
    pub roots: &'a RootSetV1,
    pub state_root: [u8; 32],
}

pub struct ArchivedOriginalWork<'a> {
    pub physical_bytes: &'a mut u64,
    pub frame_work: &'a mut AnchorRecoveryWork,
    pub original_limits: StageS1OriginalLimits,
}

/// Local proposal to compare with the same physical history retained in CAS.
// dark: #8601
pub struct LiveArchiveBoundary<'writer, 'fence> {
    pub writer: &'writer mut AnchoredWriter,
    pub inventory: &'writer ArchiveInventoryV2,
    pub fence: WalFence<'fence>,
}

/// Verified wire commitments for the last original. Native replay separately
/// proves the materialized state and its receipts before any installation.
#[derive(Debug, PartialEq, Eq)]
pub struct ArchivedOriginalEndpoint {
    pub tick: u64,
    pub ledger: [u8; 32],
    pub wal_link: ArchivedWalLink,
    pub canonical_roots_digest: [u8; 32],
    pub state_root: [u8; 32],
    pub receipts_root: [u8; 32],
}

/// One archive selection checked against its actual live WAL boundary.
// dark: #8601
pub struct CheckedRetainedArchive<'archive, 'writer> {
    store: &'archive LocalCasStore,
    pin_scope: &'archive str,
    world: &'archive str,
    writer: &'writer mut AnchoredWriter,
    inventory: ArchiveInventoryV2,
    endpoint: ArchivedOriginalEndpoint,
}

impl<'archive, 'writer> CheckedRetainedArchive<'archive, 'writer> {
    pub fn endpoint(&self) -> &ArchivedOriginalEndpoint {
        &self.endpoint
    }

    /// Restore the same archive's terminal namespace to private staging. The
    /// checked WAL RootSet binds the original image before pages reach the sink.
    pub fn restore_latest_namespace<'restored, C: FnMut() -> bool>(
        &'restored mut self,
        selected: ArchivedNamespaceCheckpoint<'_>,
        scratch: &mut File,
        pages: &mut impl ValueNodeWriter,
        physical_bytes: &mut u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RestoredArchiveNamespace<'restored, 'archive, 'writer>, WorldError> {
        let bytes = 4 * 32
            + 2 * (self.pin_scope.len() + self.world.len())
            + size_of::<RestoredArchiveNamespace<'_, '_, '_>>();
        ctx.charge_work(5, bytes as u64).map_err(io::Error::other)?;
        if selected.pin_scope != self.pin_scope
            || selected.checkpoint.world_id != self.world
            || selected.checkpoint.manifest_cid.as_bytes()
                != &self.inventory.latest_checkpoint_cid()
            || selected.image.root_set_digest.as_bytes() != &self.endpoint.canonical_roots_digest
        {
            return Err(
                invalid("latest checkpoint disagrees with the retained WAL endpoint").into(),
            );
        }
        let roots = restore_archived_checkpoint_namespace(
            self.store,
            selected,
            scratch,
            pages,
            physical_bytes,
            ctx,
        )?;
        Ok(RestoredArchiveNamespace {
            archive: self,
            roots,
        })
    }
}

/// The actual retained namespace roots and the checked archive they came from.
// dark: #8601
pub struct RestoredArchiveNamespace<'restored, 'archive, 'writer> {
    archive: &'restored mut CheckedRetainedArchive<'archive, 'writer>,
    roots: ReservedValue<RootSetV1>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct WarmOriginalEndpoint {
    pub tick: u64,
    pub ledger: [u8; 32],
    pub canonical_roots_digest: [u8; 32],
    pub state_root: [u8; 32],
    pub authorization_root: [u8; 32],
    pub receipts_root: [u8; 32],
}

impl RestoredArchiveNamespace<'_, '_, '_> {
    pub fn roots(&self) -> &RootSetV1 {
        &self.roots
    }

    /// Validate warm originals from the restored namespace under the actual
    /// writer fence. Visitor changes stay private through the final WAL check.
    pub fn scan_committed_suffix<C: FnMut() -> bool>(
        &mut self,
        fence: WalFence<'_>,
        work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
        mut visit: impl FnMut(&StageS1OriginalRecord, &mut ControlPageContext<'_, C>) -> io::Result<()>,
    ) -> Result<Option<WarmOriginalEndpoint>, WorldError> {
        let memory = ctx.memory_budget().clone();
        if !self.roots.uses_budget(&memory) {
            return Err(invalid("restored archive roots use a different memory pool").into());
        }
        ctx.charge_work(1, 32).map_err(io::Error::other)?;
        let mut roots_digest = self.archive.endpoint.canonical_roots_digest;
        let mut endpoint = None;
        let roots = &self.roots;
        self.archive.writer.scan_after_archive_boundary(
            &self.archive.inventory,
            &memory,
            work,
            fence,
            |frame, ledger| {
                let original = ctx
                    .decode_stage_s1_original_record(
                        &frame.payload,
                        StageS1OriginalExpectation {
                            tick: frame.tick,
                            leader_epoch: frame.epoch,
                            parent_ledger: ledger,
                        },
                        limits,
                    )
                    .map_err(io::Error::other)?;
                let commit = original.metadata();
                roots_digest = check_stage_s1_original_root_transition(
                    ctx,
                    &memory,
                    &commit,
                    roots_digest,
                    roots,
                )?;
                ctx.charge_work(1, size_of::<WarmOriginalEndpoint>() as u64)
                    .map_err(io::Error::other)?;
                endpoint = Some(WarmOriginalEndpoint {
                    tick: commit.tick,
                    ledger: commit.ledger,
                    canonical_roots_digest: roots_digest,
                    state_root: root(commit.state_root)?,
                    authorization_root: root(commit.authorization_root)?,
                    receipts_root: root(commit.receipts_root)?,
                });
                visit(&original, ctx)?;
                Ok(commit.ledger)
            },
        )?;
        Ok(endpoint)
    }
}

struct ArchiveBoundary<'a> {
    ledger: [u8; 32],
    wal_link: ArchivedWalLink,
    roots_digest: [u8; 32],
    root_identity: &'a RootSetV1,
}

/// Verify an archive proposal against both the retained native originals and
/// the live writer. This only reads evidence. The caller must still qualify the
/// latest checkpoint and recheck the fence in any publication operation.
// dark: #8601
pub fn check_retained_archive_boundary<'archive, 'writer, C: FnMut() -> bool>(
    store: &'archive LocalCasStore,
    selection: ArchivedOriginalSelection<'archive>,
    parent: ArchivedOriginalParent<'archive>,
    live: LiveArchiveBoundary<'writer, '_>,
    work: ArchivedOriginalWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<CheckedRetainedArchive<'archive, 'writer>, WorldError> {
    let index = *selection.segments.end();
    let scope = selection.wal_scope;
    let pin_scope = selection.pin_scope;
    ctx.charge_work(2, 2 * 32 + 2 * 8)
        .map_err(io::Error::other)?;
    if live.inventory.archive_manifest_digest() != selection.manifest_cid
        || live.inventory.retired_up_to_index() != index
    {
        return Err(invalid("archive inventory selects different originals").into());
    }
    let endpoint = scan_archived_originals(
        store,
        selection,
        parent,
        ArchivedOriginalWork {
            physical_bytes: work.physical_bytes,
            frame_work: &mut *work.frame_work,
            original_limits: work.original_limits,
        },
        ctx,
        |_, _| Ok(()),
    )?;
    ctx.charge_work(
        6,
        8 * 32 + 6 * 8 + size_of::<CheckedRetainedArchive<'_, '_>>() as u64,
    )
    .map_err(io::Error::other)?;
    if !live.inventory.matches_replayed_prefix(
        scope,
        index,
        endpoint.tick,
        endpoint.ledger,
        endpoint.wal_link,
    ) {
        return Err(invalid("archive replay disagrees with the WAL prefix").into());
    }
    live.writer
        .check_archive_boundary(live.inventory, work.frame_work, live.fence)?;
    Ok(CheckedRetainedArchive {
        store,
        pin_scope,
        world: &parent.roots.world_id,
        writer: live.writer,
        inventory: *live.inventory,
        endpoint,
    })
}

/// Read whole original segments selected by one authenticated retained manifest.
/// Start from the actual checkpoint and preserve its physical WAL seal, ledger
/// and canonical RootSet continuity. Visitor effects stay private until the
/// last segment and any later native replay both succeed.
pub fn scan_archived_originals<C: FnMut() -> bool>(
    store: &LocalCasStore,
    selection: ArchivedOriginalSelection<'_>,
    parent: ArchivedOriginalParent<'_>,
    mut work: ArchivedOriginalWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
    mut visit: impl FnMut(&StageS1OriginalRecord, &mut ControlPageContext<'_, C>) -> io::Result<()>,
) -> Result<ArchivedOriginalEndpoint, WorldError> {
    ctx.charge_work(5, 4 * 32).map_err(io::Error::other)?;
    let first = selection
        .segments
        .start()
        .checked_sub(1)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| invalid("archive original segment index"))?;
    let end = usize::try_from(*selection.segments.end())
        .map_err(|_| invalid("archive original segment index"))?;
    let memory = ctx.memory_budget().clone();
    let manifest = store.read_metered_retained_archive_manifest(
        selection.pin_scope,
        selection.wal_scope.scope_digest(),
        selection.manifest_cid,
        selection.maximum_segments,
        &memory,
        CheckpointReadBudget {
            physical_bytes: work.physical_bytes,
            charge_work: &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            },
        },
    )?;
    let segments = manifest
        .segments()
        .get(first..end)
        .ok_or_else(|| invalid("archive original segment index"))?;
    let initial = segments
        .first()
        .ok_or_else(|| invalid("archive original segment index"))?;
    if parent.durable_tick.checked_add(1) != Some(initial.first_tick)
        || parent.checkpoint_cid != initial.base_checkpoint_cid
        || parent.state_root != initial.start_root
    {
        return Err(invalid("archive original checkpoint anchor").into());
    }
    let mut boundary = ArchiveBoundary {
        ledger: parent.ledger,
        wal_link: parent.wal_link,
        roots_digest: ctx.root_digest(parent.roots).map_err(io::Error::other)?,
        root_identity: parent.roots,
    };
    let mut endpoint = None;
    for segment in segments {
        ctx.charge_work(1, 0).map_err(io::Error::other)?;
        let verified = scan_segment(
            store,
            &selection,
            segment,
            &mut work,
            &mut boundary,
            ctx,
            &mut visit,
        )?;
        boundary.ledger = verified.ledger;
        boundary.wal_link = verified.wal_link;
        endpoint = Some(verified);
    }
    endpoint.ok_or_else(|| invalid("archive original ledger endpoint").into())
}

fn scan_segment<C: FnMut() -> bool>(
    store: &LocalCasStore,
    selection: &ArchivedOriginalSelection<'_>,
    selected: &ArchiveSegmentV1,
    work: &mut ArchivedOriginalWork<'_>,
    boundary: &mut ArchiveBoundary<'_>,
    ctx: &mut ControlPageContext<'_, C>,
    visit: &mut impl FnMut(&StageS1OriginalRecord, &mut ControlPageContext<'_, C>) -> io::Result<()>,
) -> Result<ArchivedOriginalEndpoint, WorldError> {
    let expected = ArchivedWalSegment {
        segment_index: selected.wal_segment_index,
        first_tick: selected.first_tick,
        last_tick: selected.last_tick,
        byte_len: selected.bundle.original.byte_len,
        byte_digest: selected.bundle.original.hash,
        previous_ledger: boundary.ledger,
    };
    let memory = ctx.memory_budget().clone();
    let mut endpoint = None;
    let (guard_ledger, wal_link) = stream_retained_cold_wal_bundle(
        store,
        selection.pin_scope,
        selected.bundle,
        &memory,
        work.physical_bytes,
        |reader| {
            scan_archived_wal_segment_linked(
                reader,
                selection.wal_scope,
                expected,
                boundary.wal_link,
                &memory,
                work.frame_work,
                |ledger, frame| {
                    let original = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger: ledger,
                            },
                            work.original_limits,
                        )
                        .map_err(io::Error::other)?;
                    let commit = original.metadata();
                    boundary.roots_digest = check_stage_s1_original_root_transition(
                        ctx,
                        &memory,
                        &commit,
                        boundary.roots_digest,
                        boundary.root_identity,
                    )?;
                    let state_root = root(commit.state_root)?;
                    root(commit.authorization_root)?;
                    let receipts_root = root(commit.receipts_root)?;
                    if frame.tick == selected.last_tick {
                        if state_root != selected.end_root
                            || receipts_root != selected.end_receipts_root
                        {
                            return Err(invalid("archive original end commitments"));
                        }
                        endpoint = Some((frame.tick, commit.ledger, state_root, receipts_root));
                    }
                    visit(&original, ctx)?;
                    Ok(commit.ledger)
                },
            )
        },
    )?;
    let (tick, ledger, state_root, receipts_root) = endpoint
        .filter(|(_, ledger, _, _)| *ledger == guard_ledger)
        .ok_or_else(|| invalid("archive original ledger endpoint"))?;
    Ok(ArchivedOriginalEndpoint {
        tick,
        ledger,
        wal_link,
        canonical_roots_digest: boundary.roots_digest,
        state_root,
        receipts_root,
    })
}

/// Check canonical RootSet data continuity for an authenticated original.
/// Semantic replay must still produce the same after-image independently.
// dark: #8601
pub fn check_stage_s1_original_root_transition<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    memory: &MemoryBudget,
    commit: &StageS1OriginalMetadata<'_>,
    previous: [u8; 32],
    identity: &RootSetV1,
) -> io::Result<[u8; 32]> {
    ctx.charge_work(5, (3 * 64 + identity.world_id.len() + 32) as u64)
        .map_err(io::Error::other)?;
    if hash_roots(ctx, commit.parent_roots)? != previous {
        return Err(invalid("Stage S1 original RootSet continuity"));
    }
    let next = RootSetV1::from_canonical_bytes_bounded_with_work(
        commit.next_roots,
        memory,
        MemoryClass::Ordinary,
        &mut |visits, bytes| {
            ctx.charge_work(visits, bytes)
                .map_err(|_| ExecutionError::Aborted)
        },
    )
    .map_err(io::Error::other)?;
    if next.world_id != identity.world_id || next.genesis_config != identity.genesis_config {
        return Err(invalid("Stage S1 original RootSet identity"));
    }
    hash_roots(ctx, commit.next_roots)
}

fn hash_roots<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    bytes: &[u8],
) -> io::Result<[u8; 32]> {
    ctx.charge_work(1 + bytes.len().div_ceil(64) as u64, bytes.len() as u64)
        .map_err(io::Error::other)?;
    Ok(*blake3::hash(bytes).as_bytes())
}

fn root(text: &str) -> io::Result<[u8; 32]> {
    let mut root = [0; 32];
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
    {
        return Err(invalid("archive original root encoding"));
    }
    hex::decode_to_slice(text, &mut root).map_err(io::Error::other)?;
    Ok(root)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(all(test, unix))]
#[path = "archived_originals_tests.rs"]
mod tests;
