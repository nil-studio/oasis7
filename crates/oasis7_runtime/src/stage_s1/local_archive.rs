//! Local, sole-writer CAS. The namespace image authenticates a replay
//! boundary. Only the complete original sequence reconstructs the factory,
//! including its per-stream sequences, receipts, assets and authority.
use super::{
    anchored_writer::{AnchorRecoveryWork, WalScope},
    archive_inventory::ArchiveInventoryV2,
    archived_wal_scan::{ArchivedWalLink, ArchivedWalSegment, scan_archived_wal_segment_linked},
    command_wal::WalFrame,
};
use oasis7_cas::{
    CheckpointReadBudget, LocalCasStore, PinnedCheckpoint,
    archive_manifest::{ArchiveManifestV1, ArchiveSegmentV1},
    cold_wal_bundle::stream_retained_cold_wal_bundle,
};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1, incremental_state::StateScanBudget,
    incremental_value::ValueIoBudget,
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext,
    snapshot_view::{CheckpointNamespacePrefix, CheckpointNamespacePrefixWork},
};
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::OpenOptionsExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

pub const PIN_SCOPE: &str = "archive";
pub const MAX_SEGMENTS: usize = 65_536;
pub const MAX_CHUNKS: usize = 1024;
const MAX_NAMESPACE: u64 = 256 << 20;

pub fn archive_store(directory: &Path, create: bool) -> io::Result<LocalCasStore> {
    let parent = directory
        .parent()
        .ok_or_else(|| io::Error::other("missing WAL parent"))?;
    let path = parent.join("archive");
    if create {
        match fs::create_dir(&path) {
            Ok(()) => (),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e),
        }
    }
    if !path.symlink_metadata()?.is_dir() {
        return Err(io::Error::other("invalid archive directory"));
    }
    if create {
        File::open(parent)?.sync_all()?;
    }
    Ok(LocalCasStore::new(path))
}

/// Unlinked private scratch cannot be mistaken for a retained checkpoint.
pub fn scratch(store: &LocalCasStore) -> io::Result<File> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = store.root().join(format!(
        ".export-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&name)?;
    fs::remove_file(name)?;
    Ok(file)
}

pub fn shard(tick: u64) -> String {
    format!("namespace-{tick}")
}

pub fn allowance() -> CheckpointNamespacePrefixWork {
    CheckpointNamespacePrefixWork {
        root_visits_remaining: 100_000,
        root_bytes_remaining: 16 << 20,
        state: StateScanBudget {
            nodes_remaining: 1 << 20,
            read_bytes_remaining: MAX_NAMESPACE,
            leaves_remaining: 1 << 20,
        },
        values: ValueIoBudget {
            nodes_remaining: 1 << 20,
            read_bytes_remaining: MAX_NAMESPACE,
            write_bytes_remaining: 0,
        },
        max_logical_value_bytes: 8 << 20,
        output_bytes_remaining: MAX_NAMESPACE,
    }
}

pub fn verify_checkpoint<C: FnMut() -> bool>(
    store: &LocalCasStore,
    cid: [u8; 32],
    roots: &RootSetV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<()> {
    let mut file = scratch(store)?;
    let memory = ctx.memory_budget().clone();
    let mut physical = 2 * MAX_NAMESPACE;
    let image = store
        .restore_paid_checkpoint_file(
            PIN_SCOPE,
            &shard(roots.height),
            PinnedCheckpoint {
                world_id: &roots.world_id,
                epoch: roots.height,
                manifest_cid: blake3::Hash::from_bytes(cid),
                max_bytes: MAX_NAMESPACE,
                max_chunks: MAX_CHUNKS,
            },
            &mut file,
            &memory,
            CheckpointReadBudget {
                physical_bytes: &mut physical,
                charge_work: &mut |v, b| ctx.charge_work(v, b).map_err(io::Error::other),
            },
        )
        .map_err(io::Error::other)?;
    CheckpointNamespacePrefix {
        byte_len: image.byte_len,
        blake3: image.blake3,
        root_set_digest: blake3::Hash::from_bytes(
            ctx.root_digest(roots).map_err(io::Error::other)?,
        ),
    }
    .verify_direct_closure(&mut file, &mut allowance(), ctx, || false)
}

/// The exact segment count is authenticated by INVENTORY. Avoid
/// allocating the maximum allowed manifest for an ordinary history read.
pub fn retained_manifest(
    store: &LocalCasStore,
    scope: WalScope,
    selected: ArchiveInventoryV2,
    memory: &MemoryBudget,
    work: &mut AnchorRecoveryWork,
) -> io::Result<ReservedValue<ArchiveManifestV1>> {
    let count = selected.retired_up_to_index();
    if count == 0 || count > MAX_SEGMENTS as u64 {
        return Err(io::Error::other("archive count"));
    }
    let mut physical = work.bytes / 2;
    work.bytes -= physical;
    let manifest = store
        .read_metered_retained_archive_manifest(
            PIN_SCOPE,
            scope.scope_digest(),
            selected.archive_manifest_digest(),
            count as usize,
            memory,
            CheckpointReadBudget {
                physical_bytes: &mut physical,
                charge_work: &mut |visits, bytes| {
                    work.metadata_ops = work
                        .metadata_ops
                        .checked_sub(visits)
                        .ok_or_else(|| io::Error::other("archive metadata budget"))?;
                    work.bytes = work
                        .bytes
                        .checked_sub(bytes)
                        .ok_or_else(|| io::Error::other("archive byte budget"))?;
                    Ok(())
                },
            },
        )
        .map_err(io::Error::other)?;
    work.bytes += physical;
    if manifest.segments().len() as u64 != count
        || manifest.head_end_tick() != selected.checkpoint_tick()
    {
        return Err(io::Error::other("archive cut mismatch"));
    }
    Ok(manifest)
}

/// Check every retained segment in order, including the raw segment seal
/// and the global ledger link from genesis into the first retained WAL.
pub fn scan_prefix(
    directory: &Path,
    scope: WalScope,
    selected: ArchiveInventoryV2,
    memory: &MemoryBudget,
    work: &mut AnchorRecoveryWork,
    mut visit: impl FnMut(&WalFrame, [u8; 32], &ArchiveSegmentV1) -> io::Result<[u8; 32]>,
) -> io::Result<()> {
    let store = archive_store(directory, false)?;
    let manifest = retained_manifest(&store, scope, selected, memory, work)?;
    let mut physical = work.bytes / 2;
    work.bytes -= physical;
    let mut ledger = [0; 32];
    let mut link = ArchivedWalLink::default();
    for row in manifest.segments() {
        let expected = ArchivedWalSegment {
            segment_index: row.wal_segment_index,
            first_tick: row.first_tick,
            last_tick: row.last_tick,
            byte_len: row.bundle.original.byte_len,
            byte_digest: row.bundle.original.hash,
            previous_ledger: ledger,
        };
        (ledger, link) = stream_retained_cold_wal_bundle(
            &store,
            PIN_SCOPE,
            row.bundle,
            memory,
            &mut physical,
            |reader| {
                scan_archived_wal_segment_linked(
                    reader,
                    scope,
                    expected,
                    link,
                    memory,
                    work,
                    |parent, frame| visit(frame, parent, row),
                )
            },
        )
        .map_err(io::Error::other)?;
    }
    work.bytes += physical;
    if !selected.matches_replayed_prefix(
        scope,
        selected.retired_up_to_index(),
        selected.checkpoint_tick(),
        ledger,
        link,
    ) {
        return Err(io::Error::other("archive predecessor mismatch"));
    }
    Ok(())
}

pub fn root(text: &str) -> io::Result<[u8; 32]> {
    if text.bytes().any(|b| b.is_ascii_uppercase()) {
        return Err(io::Error::other("noncanonical archive root"));
    }
    let mut root = [0; 32];
    hex::decode_to_slice(text, &mut root).map_err(io::Error::other)?;
    Ok(root)
}

/// Evidence for a single replayed frame. The endpoint and each intermediate
/// image are verified against roots produced by the actual runtime replay.
pub(crate) struct ArchiveFrame<'a> {
    pub store: &'a LocalCasStore,
    pub row: &'a ArchiveSegmentV1,
    pub selected: ArchiveInventoryV2,
}

pub(crate) fn recover_local(
    genesis: crate::world::stage_s1_batch::FactoryGenesis<'_>,
    world: [u8; 16],
    memory: &MemoryBudget,
    mut apply: impl FnMut(
        [u8; 16],
        [u8; 32],
        &WalFrame,
        Option<ArchiveFrame<'_>>,
    ) -> io::Result<[u8; 32]>,
) -> io::Result<(super::anchored_writer::AnchoredWriter, [u8; 32])> {
    use super::anchored_writer::{AnchoredWriter, WalFence};
    let crate::world::stage_s1_batch::FactoryGenesis {
        directory,
        scope,
        fence,
        work,
    } = genesis;
    if let WalFence::Local(lock) = &fence
        && let Some(selected) =
            ArchiveInventoryV2::selected_local_archive(directory, scope, work, lock)?
    {
        let store = archive_store(directory, false)?;
        scan_prefix(
            directory,
            scope,
            selected,
            memory,
            work,
            |frame, parent, row| {
                apply(
                    world,
                    parent,
                    frame,
                    Some(ArchiveFrame {
                        store: &store,
                        row,
                        selected,
                    }),
                )
            },
        )?;
        let name = directory
            .file_name()
            .ok_or_else(|| io::Error::other("invalid WAL name"))?;
        // If a newer projection reached disk before its Inventory, its
        // only legal retry is the exact sealed tip of the previous cut.
        // Never select an archive from a projection. The factory owner
        // must republish this cut before serving the first request.
        match ArchiveInventoryV2::read_selected_checkpoint(name, scope, work, WalFence::Local(lock))
        {
            Ok(observed) if observed == selected => {
                return AnchoredWriter::recover_selected_checkpoint_paid_linked(
                    name,
                    scope,
                    selected,
                    memory,
                    work,
                    fence,
                    |world, parent, frame| apply(world, parent, frame, None),
                );
            }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let cut = AnchoredWriter::recover_selected_archive_paid_linked(
                    name,
                    scope,
                    selected,
                    memory,
                    work,
                    fence,
                    |world, parent, frame| apply(world, parent, frame, None),
                )?;
                if cut.0.has_pending_local_seal() {
                    return Ok(cut);
                }
                return Err(error);
            }
            Err(error) => return Err(error),
            _ => return Err(io::Error::other("moved local archive")),
        }
    }
    AnchoredWriter::recover_genesis_paid_linked(
        directory,
        scope,
        [0; 32],
        memory,
        work,
        fence,
        |world, parent, frame| apply(world, parent, frame, None),
    )
}
