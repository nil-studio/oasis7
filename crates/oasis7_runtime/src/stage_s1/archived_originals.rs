//! Authenticate sealed original records before isolated archive replay.
use super::{
    anchored_writer::{AnchorRecoveryWork, WalScope},
    archived_wal_scan::{ArchivedWalSegment, scan_archived_wal_segment},
};
use oasis7_cas::{LocalCasStore, cold_wal_bundle::stream_retained_cold_wal_bundle};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, RootSetV1};
use oasis7_proto::{memory_budget::MemoryClass, world_error::WorldError};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalLimits, StageS1OriginalRecord,
};
use std::io;

/// The exact manifest selected by the caller's trusted archive authority.
pub struct ArchivedOriginalSelection<'a> {
    pub pin_scope: &'a str,
    pub wal_scope: WalScope,
    pub manifest_cid: [u8; 32],
    pub maximum_segments: usize,
    pub segment_index: u64,
}

/// The authenticated state preceding the selected archive segment.
#[derive(Clone, Copy)]
pub struct ArchivedOriginalParent {
    pub checkpoint_cid: [u8; 32],
    pub durable_tick: u64,
    pub ledger: [u8; 32],
    pub canonical_roots_digest: [u8; 32],
    pub state_root: [u8; 32],
}

pub struct ArchivedOriginalWork<'a> {
    pub physical_bytes: &'a mut u64,
    pub frame_work: &'a mut AnchorRecoveryWork,
    pub original_limits: StageS1OriginalLimits,
}

/// Verified wire commitments for the last original. Native replay separately
/// proves the materialized state and its receipts before any installation.
#[derive(Debug, PartialEq, Eq)]
pub struct ArchivedOriginalEndpoint {
    pub tick: u64,
    pub ledger: [u8; 32],
    pub canonical_roots_digest: [u8; 32],
    pub state_root: [u8; 32],
    pub receipts_root: [u8; 32],
}

/// Read an authenticated archive manifest entry from the original retained CAS
/// bundle. The caller brings the authenticated base and keeps visitor effects
/// private until the whole segment and any later native replay both succeed.
pub fn scan_archived_originals<C: FnMut() -> bool>(
    store: &LocalCasStore,
    selection: ArchivedOriginalSelection<'_>,
    parent: ArchivedOriginalParent,
    work: ArchivedOriginalWork<'_>,
    ctx: &mut ControlPageContext<'_, C>,
    mut visit: impl FnMut(&StageS1OriginalRecord, &mut ControlPageContext<'_, C>) -> io::Result<()>,
) -> Result<ArchivedOriginalEndpoint, WorldError> {
    ctx.charge_work(5, 4 * 32).map_err(io::Error::other)?;
    let ordinal = selection
        .segment_index
        .checked_sub(1)
        .and_then(|value| usize::try_from(value).ok())
        .ok_or_else(|| invalid("archive original segment index"))?;
    let memory = ctx.memory_budget().clone();
    let manifest = store.read_paid_retained_archive_manifest(
        selection.pin_scope,
        selection.wal_scope.scope_digest(),
        selection.manifest_cid,
        selection.maximum_segments,
        &memory,
        work.physical_bytes,
    )?;
    let selected = manifest
        .segments()
        .get(ordinal)
        .ok_or_else(|| invalid("archive original segment index"))?;
    if parent.durable_tick.checked_add(1) != Some(selected.first_tick)
        || parent.checkpoint_cid != selected.base_checkpoint_cid
        || parent.state_root != selected.start_root
    {
        return Err(invalid("archive original checkpoint anchor").into());
    }
    let expected = ArchivedWalSegment {
        segment_index: selected.wal_segment_index,
        first_tick: selected.first_tick,
        last_tick: selected.last_tick,
        byte_len: selected.bundle.original.byte_len,
        byte_digest: selected.bundle.original.hash,
        previous_ledger: parent.ledger,
    };
    let mut preceding_roots = parent.canonical_roots_digest;
    let mut endpoint = None;
    let guard_ledger = stream_retained_cold_wal_bundle(
        store,
        selection.pin_scope,
        selected.bundle,
        &memory,
        work.physical_bytes,
        |reader| {
            scan_archived_wal_segment(
                reader,
                selection.wal_scope,
                expected,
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
                    ctx.charge_work(
                        5,
                        (commit.parent_roots.len() + commit.next_roots.len() + 3 * 64) as u64,
                    )
                    .map_err(io::Error::other)?;
                    if blake3::hash(commit.parent_roots).as_bytes() != &preceding_roots {
                        return Err(invalid("archive original RootSet continuity"));
                    }
                    RootSetV1::from_canonical_bytes_bounded_with_work(
                        commit.next_roots,
                        &memory,
                        MemoryClass::Ordinary,
                        &mut |visits, bytes| {
                            ctx.charge_work(visits, bytes)
                                .map_err(|_| ExecutionError::Aborted)
                        },
                    )
                    .map_err(io::Error::other)?;
                    preceding_roots = *blake3::hash(commit.next_roots).as_bytes();
                    let state_root = root(commit.state_root)?;
                    root(commit.authorization_root)?;
                    let receipts_root = root(commit.receipts_root)?;
                    if frame.tick == selected.last_tick {
                        if state_root != selected.end_root
                            || receipts_root != selected.end_receipts_root
                        {
                            return Err(invalid("archive original end commitments"));
                        }
                        endpoint = Some(ArchivedOriginalEndpoint {
                            tick: frame.tick,
                            ledger: commit.ledger,
                            canonical_roots_digest: preceding_roots,
                            state_root,
                            receipts_root,
                        });
                    }
                    visit(&original, ctx)?;
                    Ok(commit.ledger)
                },
            )
        },
    )?;
    endpoint
        .filter(|end| end.ledger == guard_ledger)
        .ok_or_else(|| invalid("archive original ledger endpoint").into())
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
