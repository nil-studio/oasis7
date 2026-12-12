//! Restore namespace pages from one retained physical checkpoint export.
use oasis7_cas::{CheckpointReadBudget, LocalCasStore, PinnedCheckpoint};
use oasis7_formal_protocol::{
    incremental_execution::RootSetV1, incremental_value::ValueNodeWriter,
};
use oasis7_proto::{memory_budget::ReservedValue, world_error::WorldError};
use oasis7_world_state::{
    control_page_cbor::ControlPageContext, snapshot_view::CheckpointNamespacePrefix,
};
use std::{fs::File, io, io::Seek};

/// The selected checkpoint manifest and image bound by the archive owner.
pub struct ArchivedNamespaceCheckpoint<'a> {
    pub pin_scope: &'a str,
    pub pin_shard: &'a str,
    pub checkpoint: PinnedCheckpoint<'a>,
    pub image: &'a CheckpointNamespacePrefix,
}

/// Load the direct namespace pages into a private staging sink. The returned
/// typed roots describe those pages for a later isolated owner restore.
/// A failed restore can leave provisional pages but clears the private file.
// dark: #8601
pub fn restore_archived_checkpoint_namespace<C: FnMut() -> bool>(
    store: &LocalCasStore,
    selected: ArchivedNamespaceCheckpoint<'_>,
    scratch: &mut File,
    pages: &mut impl ValueNodeWriter,
    physical_bytes: &mut u64,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<ReservedValue<RootSetV1>, WorldError> {
    let ArchivedNamespaceCheckpoint {
        pin_scope,
        pin_shard,
        mut checkpoint,
        image,
    } = selected;
    ctx.charge_work(3, 64).map_err(io::Error::other)?;
    if !(1..=checkpoint.max_bytes).contains(&image.byte_len) {
        return Err(invalid("retained namespace image length").into());
    }
    checkpoint.max_bytes = image.byte_len;
    let world = checkpoint.world_id;
    let memory = ctx.memory_budget().clone();
    let restored = store.restore_paid_checkpoint_file(
        pin_scope,
        pin_shard,
        checkpoint,
        scratch,
        &memory,
        CheckpointReadBudget {
            physical_bytes,
            charge_work: &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            },
        },
    )?;
    let roots = (|| {
        if restored.byte_len != image.byte_len || restored.blake3 != image.blake3 {
            return Err(invalid("retained namespace image differs from its checkpoint").into());
        }
        let roots = image.restore_pages(scratch, pages, &memory, &mut |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(io::Error::other)
        })?;
        ctx.charge_work(1, world.len() as u64)
            .map_err(io::Error::other)?;
        if roots.world_id != world {
            return Err(invalid("retained namespace RootSet world").into());
        }
        Ok(roots)
    })();
    if roots.is_err() {
        scratch.set_len(0)?;
        scratch.rewind()?;
    }
    roots
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
