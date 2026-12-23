//! Actual provisional ActionEnvelope original storage on the native ObjectStore
//! stream-writer capability. This does not qualify a FIFO entry, commit or GEN.
//! Canonical output is temporarily bounded and charged because the physical
//! stream writer consumes Read while the source produces Write.
use super::incremental_action_original::{
    ActionOriginalReceiptV1, ActionOriginalStreamV1, persist_action_original_v1,
};
use super::incremental_body::BodyMutationError;
use oasis7_formal_protocol::incremental_material::OriginalObjectStreamReader;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::CanonicalCborWorkV1;
use oasis7_world_state::ActionEnvelope;
use std::io::{self, Write};

struct ReadbackDigest<'a> {
    hasher: blake3::Hasher,
    bytes: u64,
    limit: u64,
    cancelled: &'a mut dyn FnMut() -> bool,
    cancelled_during_readback: bool,
}
impl Write for ReadbackDigest<'_> {
    fn write(&mut self, input: &[u8]) -> io::Result<usize> {
        // ObjectStore checks its own atomic cancellation; this is the actual
        // caller's live cancellation source, which can change during readback.
        // Abort before hashing/copying another byte or returning a receipt.
        if (self.cancelled)() {
            self.cancelled_during_readback = true;
            return Err(io::Error::other("Action original readback cancelled"));
        }
        let next = self
            .bytes
            .checked_add(input.len() as u64)
            .filter(|n| *n <= self.limit)
            .ok_or_else(|| io::Error::other("Action original readback bound"))?;
        self.hasher.update(input);
        self.bytes = next;
        Ok(input.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Consume the actual canonical Action producer, publish its physical original
/// through a writable ObjectStore session and re-read the whole original under
/// the same Ordinary pool and physical IO budget. A callback ACK, external ID,
/// read-only session or unchecked locator can never yield a successful receipt.
///
/// This proves only provisional original byte persistence, *not* accepted input,
/// pending queue selection, signature qualification or a durable GEN certificate.
pub fn persist_action_original_to_physical_v1<O>(
    action: &ActionEnvelope,
    memory: &MemoryBudget,
    work: &mut CanonicalCborWorkV1,
    cancelled: &mut impl FnMut() -> bool,
    max_action_bytes: usize,
    originals: &mut O,
) -> Result<ActionOriginalReceiptV1, BodyMutationError>
where
    O: OriginalObjectStreamReader,
    O::Error: std::error::Error + Send + Sync + 'static,
{
    if !originals.allocation_budget().same_pool(memory)
        || originals.allocation_class() != MemoryClass::Ordinary
    {
        return Err(BodyMutationError::Invalid(
            "Action original source pool/class",
        ));
    }
    if originals.original_writer().is_none() {
        return Err(BodyMutationError::Invalid(
            "Action original writable session required",
        ));
    }
    persist_action_original_v1(
        action,
        memory,
        work,
        cancelled,
        max_action_bytes,
        &mut |stream: &mut dyn ActionOriginalStreamV1, stop: &mut dyn FnMut() -> bool| {
            if stop() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            let length = usize::try_from(stream.original_bytes())
                .map_err(|_| BodyMutationError::Invalid("Action original byte layout"))?;
            if length == 0 || length > max_action_bytes {
                return Err(BodyMutationError::Invalid("Action original byte bound"));
            }
            // This is the *selected action only*, not World or history. Hold the
            // full transient buffer fee until the actual store readback ends.
            let _buffer_fee = memory
                .reserve(length, MemoryClass::Ordinary)
                .map_err(oasis7_formal_protocol::incremental_execution::ExecutionError::Memory)?;
            let mut raw = Vec::new();
            raw.try_reserve_exact(length)
                .map_err(|error| BodyMutationError::Original(Box::new(error)))?;
            if raw.capacity() > length {
                return Err(BodyMutationError::Invalid(
                    "Action original allocation capacity",
                ));
            }
            stream.write_to(&mut raw)?;
            if raw.len() != length {
                return Err(BodyMutationError::Invalid(
                    "Action original incomplete stream",
                ));
            }
            if stop() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            let id = stream.original_id();
            let written = originals
                .original_writer()
                .ok_or(BodyMutationError::Invalid(
                    "Action original writer disappeared",
                ))?
                .write_original(&mut raw.as_slice(), length as u64, id, memory)
                .map_err(|error| BodyMutationError::Original(Box::new(error)))?;
            if written != id {
                return Err(BodyMutationError::Invalid(
                    "Action original physical write identity",
                ));
            }
            if stop() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            let mut readback = ReadbackDigest {
                hasher: blake3::Hasher::new(),
                bytes: 0,
                limit: length as u64,
                cancelled: stop,
                cancelled_during_readback: false,
            };
            let read_result = originals.stream_original(&id, length as u64, memory, &mut readback);
            // Preserve cancellation as cancellation, not an arbitrary I/O
            // error from the sink. Any written provisional CAS remains only
            // provisional and cannot yield an accepted Action receipt.
            if readback.cancelled_during_readback {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            let claimed =
                read_result.map_err(|error| BodyMutationError::Original(Box::new(error)))?;
            if claimed != length as u64
                || readback.bytes != claimed
                || readback.hasher.finalize().as_bytes() != &id
            {
                return Err(BodyMutationError::Invalid(
                    "Action original physical readback",
                ));
            }
            if stop() {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::Cancelled.into(),
                );
            }
            Ok(())
        },
    )
}

#[path = "incremental_action_physical_reader.rs"]
mod reader;
pub use reader::{PendingActionOriginalDataV1, read_pending_action_original_data_v1};
#[path = "incremental_action_rooted_reader.rs"]
mod rooted_reader;
pub use rooted_reader::{
    RootedPendingActionOriginalDataV1, RootedPendingActionRecordDataV1,
    read_rooted_pending_action_original_data_v1, read_rooted_pending_action_record_data_v1,
};

#[cfg(all(test, unix))]
#[path = "incremental_action_physical_tests.rs"]
mod tests;
