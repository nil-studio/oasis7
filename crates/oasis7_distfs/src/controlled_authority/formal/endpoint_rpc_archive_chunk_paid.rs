//! A real bounded, charged source for the protected ArchiveChunk RPC.
//! The resulting range is still just DATA: its original complete content hash
//! does not confer a qualified Index, GEN, accepted commit or live authority.
use super::*;
use std::mem::size_of;

/// All source and output fees survive until the signed response is consumed.
pub(super) struct PaidArchiveChunkRetention {
    _physical_original: super::FormalArchiveReadOwnerV1,
    _response_copy: MemoryReservation,
}

/// The protected server uses its original caller's continuing Work, Ordinary
/// pool and cancellation, not the legacy uncharged range provider. A legacy
/// provider without a bounded original read fails closed rather than acquiring
/// new authority or allocating through an unbounded fallback.
pub(super) fn paid_archive_chunk(
    store: &Store,
    id: &str,
    offset: u64,
    limit: u32,
    budget: &mut RpcReadBudget<'_>,
) -> Result<
    (
        Option<FormalArchiveChunkV1>,
        Option<PaidArchiveChunkRetention>,
    ),
    FormalError,
> {
    // The legacy range contract rejects invalid input. Do so before touching
    // a physical source or creating any response bytes.
    if limit == 0 || limit > FORMAL_ARCHIVE_CHUNK_LIMIT || offset > FORMAL_ARCHIVE_OBJECT_LIMIT {
        return Err(invalid("formal CAS range identity/offset/length"));
    }
    let Some(original) =
        budget.archive_original(store, id, FORMAL_ARCHIVE_OBJECT_LIMIT as usize)?
    else {
        return Ok((None, None));
    };
    let bytes = original.as_slice();
    let start =
        usize::try_from(offset).map_err(|_| invalid("formal RPC archive chunk offset layout"))?;
    if start > bytes.len() {
        return Err(invalid("formal CAS full object range request/checksum"));
    }
    let wire_len = (limit as usize).min(bytes.len() - start);
    // from_verified_bytes hashes the entire original again and copies the
    // requested range + digest into the actual wire DATA. Admit this work
    // before that function begins. The physical source already charged its
    // real read/decompression/hash through the same continuing caller.
    let work = bytes
        .len()
        .checked_add(wire_len)
        .and_then(|n| n.checked_add(id.len()))
        .ok_or_else(|| invalid("formal RPC archive chunk work layout"))?;
    let allocation = size_of::<FormalArchiveChunkV1>()
        .checked_add(wire_len)
        .and_then(|n| n.checked_add(id.len()))
        .ok_or_else(|| invalid("formal RPC archive chunk heap layout"))?;
    let fee = {
        let mut ctx = budget.context();
        ctx.consume_steps(0)?;
        if !original.uses_budget(ctx.memory()) {
            return Err(invalid("formal RPC archive chunk original pool"));
        }
        ctx.charge(
            3,
            u64::try_from(work).map_err(|_| invalid("formal RPC archive chunk work layout"))?,
        )?;
        ctx.memory()
            .reserve(allocation, MemoryClass::Ordinary)
            .map_err(|_| invalid("formal RPC archive chunk wire admission"))?
    };
    // Reuse the canonical whole-object hash, offset, length and exact wire
    // response contract, not a separately invented range proof.
    let chunk = FormalArchiveChunkV1::from_verified_bytes(id, bytes, offset, limit)?;
    if chunk.bytes.capacity() > wire_len || chunk.object_id.capacity() > id.len() {
        return Err(invalid("formal RPC archive chunk wire capacity"));
    }
    Ok((
        Some(chunk),
        Some(PaidArchiveChunkRetention {
            _physical_original: original,
            _response_copy: fee,
        }),
    ))
}

#[cfg(all(test, unix))]
#[path = "endpoint_rpc_archive_chunk_paid_tests.rs"]
mod tests;
