//! Independent cold original DATA consumption for a future authenticated
//! pending Action FIFO. A content ID and bytes alone never mint Selected,
//! Accepted, a business actor, root qualification, GEN or durable authority.
use super::*;
use oasis7_formal_protocol::{
    incremental_artifacts::OriginalArtifactRefV1, incremental_value::ValueTreeError,
};
use oasis7_proto::memory_budget::ReservedValue;

/// Charged original bytes. The FIFO owner must separately authenticate the
/// exact pending row, era/ordinal/actor and root before decoding or executing.
pub struct PendingActionOriginalDataV1 {
    original: OriginalArtifactRefV1,
    bytes: ReservedValue<Vec<u8>>,
}
impl PendingActionOriginalDataV1 {
    pub fn original(&self) -> OriginalArtifactRefV1 {
        self.original
    }

    pub fn as_bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }

    pub fn uses_budget(&self, budget: &MemoryBudget) -> bool {
        self.bytes.uses_budget(budget)
    }
}

struct BoundedOriginal<'a> {
    bytes: &'a mut Vec<u8>,
    maximum: usize,
    digest: blake3::Hasher,
    stop: &'a mut dyn FnMut() -> bool,
    cancelled: bool,
}
impl Write for BoundedOriginal<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        if (self.stop)() {
            self.cancelled = true;
            return Err(io::Error::other("pending Action original read cancelled"));
        }
        let remaining = self
            .maximum
            .checked_sub(self.bytes.len())
            .ok_or_else(|| io::Error::other("pending Action original size"))?;
        if input.len() > remaining {
            return Err(io::Error::other("pending Action original size"));
        }
        self.digest.update(input);
        self.bytes.extend_from_slice(input);
        Ok(input.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Reopen one real physical ObjectStore original through its independent
/// reader, with the source pool, caller's continuing Work and live cancellation.
/// The original length/hash are checked a second time; no in-memory writer
/// receipt or caller-supplied bytes can substitute for physical stream output.
///
/// The result is **only data**; it cannot select a queued Action or bypass the
/// future WorldState rooted pending record and sole Runtime FIFO consumer.
pub fn read_pending_action_original_data_v1<O>(
    reference: OriginalArtifactRefV1,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    originals: &mut O,
) -> Result<PendingActionOriginalDataV1, BodyMutationError>
where
    O: OriginalObjectStreamReader,
    O::Error: std::error::Error + Send + Sync + 'static,
{
    if !originals.allocation_budget().same_pool(memory)
        || originals.allocation_class() != MemoryClass::Ordinary
    {
        return Err(BodyMutationError::Invalid(
            "pending Action original source pool/class",
        ));
    }
    let length = usize::try_from(reference.byte_len)
        .map_err(|_| BodyMutationError::Invalid("pending Action original length layout"))?;
    if length == 0 || length > max_action_bytes {
        return Err(BodyMutationError::Invalid(
            "pending Action original length bound",
        ));
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    // Debit *this caller's* existing finite Work before streaming. The
    // physical ObjectIo debits its separate real page/value IO allowances.
    let work_bytes = reference
        .byte_len
        .checked_mul(2)
        .ok_or(BodyMutationError::Invalid(
            "pending Action original work layout",
        ))?;
    if work.visits_remaining < 3 || work.bytes_remaining < work_bytes {
        return Err(BodyMutationError::Invalid(
            "pending Action original Work allowance",
        ));
    }
    work.visits_remaining -= 3;
    work.bytes_remaining -= work_bytes;
    let allocation =
        length
            .checked_add(std::mem::size_of::<Vec<u8>>())
            .ok_or(BodyMutationError::Invalid(
                "pending Action original allocation layout",
            ))?;
    let fee = memory
        .reserve(allocation, MemoryClass::Ordinary)
        .map_err(oasis7_formal_protocol::incremental_execution::ExecutionError::Memory)?;
    let mut raw = Vec::new();
    raw.try_reserve_exact(length)
        .map_err(|error| BodyMutationError::Original(Box::new(error)))?;
    if raw.capacity() > length {
        return Err(BodyMutationError::Invalid(
            "pending Action original buffer capacity",
        ));
    }
    let (read_result, actual, hash, was_cancelled) = {
        let mut sink = BoundedOriginal {
            bytes: &mut raw,
            maximum: length,
            digest: blake3::Hasher::new(),
            stop: cancelled,
            cancelled: false,
        };
        let result =
            originals.stream_original(&reference.id, reference.byte_len, memory, &mut sink);
        (
            result,
            sink.bytes.len(),
            sink.digest.finalize(),
            sink.cancelled,
        )
    };
    if was_cancelled {
        return Err(ValueTreeError::Cancelled.into());
    }
    let reported = read_result.map_err(|error| BodyMutationError::Original(Box::new(error)))?;
    if reported != reference.byte_len || actual != length || hash.as_bytes() != &reference.id {
        return Err(BodyMutationError::Invalid(
            "pending Action original physical identity",
        ));
    }
    if cancelled() {
        return Err(ValueTreeError::Cancelled.into());
    }
    Ok(PendingActionOriginalDataV1 {
        original: reference,
        bytes: fee.retain(raw),
    })
}
