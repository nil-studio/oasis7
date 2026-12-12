//! Read-only preflight for one still-present retired WAL original.
use super::{LiveArchiveBoundary, invalid};
use crate::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, WalFence, WalScope},
    archive_inventory::{ARCHIVE_INVENTORY_LEN, ArchiveInventoryV2},
};
use oasis7_cas::{
    CheckpointReadBudget, LocalCasStore, cold_wal_bundle::stream_retained_cold_wal_bundle,
};
use oasis7_proto::world_error::WorldError;
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::io::{self, Read};

/// One segment of the manifest already selected by the committed Inventory.
// dark: #8601
pub struct RetiredOriginalSelection<'a> {
    pub pin_scope: &'a str,
    pub wal_scope: WalScope,
    pub maximum_segments: usize,
    pub index: u64,
}

/// Check exact retained CAS data and its still-present physical WAL original.
/// The result is an observation, not permission to unlink or run GC. A
/// future retirement operation must requalify its own durable selection.
// dark: #8601
pub fn verify_retired_archive_original<C: FnMut() -> bool>(
    store: &LocalCasStore,
    selection: RetiredOriginalSelection<'_>,
    live: LiveArchiveBoundary<'_, '_>,
    physical_bytes: &mut u64,
    wal_work: &mut AnchorRecoveryWork,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(), WorldError> {
    ctx.charge_work(2, 32).map_err(io::Error::other)?;
    let index = selection.index;
    let retired = live.inventory.retired_up_to_index();
    if index == 0 || index > retired {
        return Err(invalid("retired original index").into());
    }
    let position = usize::try_from(index - 1).map_err(io::Error::other)?;
    let preflight_fence = match &live.fence {
        WalFence::Local(lock) => WalFence::Local(lock),
        WalFence::Fenced(sequencer, now) => WalFence::Fenced(sequencer, *now),
    };
    let inventory = live
        .writer
        .check_archive_checkpoint_heads(wal_work, preflight_fence)?;
    if &inventory != live.inventory {
        return Err(invalid("retired original Inventory changed").into());
    }
    // Bind the caller's CAS scope to the same qualified Inventory before
    // opening CAS. Reuse its fixed O7I2 codec, not an independently parsed ID.
    let scope_bytes = 2 * ARCHIVE_INVENTORY_LEN as u64;
    ctx.charge_work(2 + scope_bytes.div_ceil(64), scope_bytes)
        .map_err(io::Error::other)?;
    if ArchiveInventoryV2::decode(inventory.encode(), selection.wal_scope).ok() != Some(inventory) {
        return Err(invalid("retired original WAL scope").into());
    }

    let memory = ctx.memory_budget().clone();
    let manifest = store.read_metered_retained_archive_manifest(
        selection.pin_scope,
        selection.wal_scope.scope_digest(),
        inventory.archive_manifest_digest(),
        selection.maximum_segments,
        &memory,
        CheckpointReadBudget {
            physical_bytes,
            charge_work: &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            },
        },
    )?;
    if manifest
        .segments()
        .last()
        .map(|entry| entry.wal_segment_index)
        != Some(retired)
        || manifest.head_end_tick() != inventory.checkpoint_tick()
    {
        return Err(invalid("retired original manifest boundary").into());
    }
    let bundle = manifest
        .segments()
        .get(position)
        .filter(|entry| entry.wal_segment_index == index)
        .ok_or_else(|| invalid("retired original manifest index"))?
        .bundle;
    let length = u64::from(bundle.original.byte_len);
    // Decode outside the writer fence. The retained bundle verifies both
    // digests and exact lengths after the entire paid extent is consumed.
    stream_retained_cold_wal_bundle(
        store,
        selection.pin_scope,
        bundle,
        &memory,
        physical_bytes,
        |source| read_extent(source, length, ctx, |_| {}),
    )?;

    // The reader rechecks the same Inventory and both names under the fence.
    // Its presence/length/identity checks and final EOF are part of success.
    live.writer
        .read_retired_archive_original(inventory, index, wal_work, live.fence, |len, source| {
            if len != length {
                return Err(invalid("retired original WAL length"));
            }
            let mut hash = blake3::Hasher::new();
            read_extent(source, len, ctx, |bytes| {
                hash.update(bytes);
            })?;
            if hash.finalize().as_bytes() != &bundle.original.hash {
                return Err(invalid("retired original WAL digest"));
            }
            Ok(())
        })?
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "retired original WAL absent"))?;
    // The guarded reader's final identity checks and fence release can occur
    // after the last streaming poll. Do not hand back success if cancelled.
    ctx.charge_work(1, 0).map_err(io::Error::other)?;
    Ok(())
}

pub(super) fn read_extent<C: FnMut() -> bool>(
    source: &mut dyn Read,
    mut remaining: u64,
    ctx: &mut ControlPageContext<'_, C>,
    mut consume: impl FnMut(&[u8]),
) -> io::Result<()> {
    const CHUNK: usize = 4096;
    ctx.charge_work(1, CHUNK as u64).map_err(io::Error::other)?;
    let mut buffer = [0; CHUNK];
    while remaining != 0 {
        let length = remaining.min(CHUNK as u64);
        ctx.charge_work(1 + length.div_ceil(64), length)
            .map_err(io::Error::other)?;
        let bytes = &mut buffer[..length as usize];
        source.read_exact(bytes)?;
        consume(bytes);
        remaining -= length;
    }
    ctx.charge_work(1, 1).map_err(io::Error::other)?;
    if source.read(&mut [0])? != 0 {
        return Err(invalid("archive original extent changed"));
    }
    Ok(())
}
