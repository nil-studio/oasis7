//! Bounded Host encoding of the real prepared Runtime owner's borrowed DATA.
use oasis7_formal_protocol::incremental_execution::ExecutionError;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_runtime::stage_s1::{
    command_wal::{HEADER_BYTES, MAX_PAYLOAD, WalFrame},
    prepared_batch::{StageS1OperationReceipt, StageS1OriginalCommitView, StageS1OriginalKind},
};
use serde::{Serialize, ser::SerializeSeq};
use std::io::{self, Write};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Stage S1 original frame binding",
    )
}
/// Declaration order destroys the actual payload before its allocation funder.
/// The second reservation remains live across AnchoredWriter::commit's internal
/// frame Vec. That encoder initially allocates HEADER_BYTES then extend_from_slice
/// requests exactly HEADER_BYTES + payload.len() (or 2*HEADER_BYTES if larger).
/// The replacement allocation can coexist with the old header during realloc.
pub(crate) struct PreparedOriginalFrame {
    pub(crate) frame: WalFrame,
    _payload: MemoryReservation,
    _writer_copy: MemoryReservation,
}
struct Bounded<'a> {
    bytes: Vec<u8>,
    work: &'a mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    cause: Option<ExecutionError>,
}
impl Write for Bounded<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() > MAX_PAYLOAD - self.bytes.len() {
            return Err(invalid());
        }
        if self.cause.is_some() {
            return Err(invalid());
        }
        if let Err(cause) = (self.work)(1, bytes.len() as u64) {
            self.cause = Some(cause);
            return Err(invalid());
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
struct Operations<'a>(&'a StageS1OriginalCommitView<'a>);
impl Serialize for Operations<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.operations.len()))?;
        for op in self.0.operations {
            let kind = match op.original.kind {
                StageS1OriginalKind::Intent => 1u8,
                StageS1OriginalKind::Register => 2,
                StageS1OriginalKind::Revoke => 3,
            };
            // Same original ACK type and bytes; the tag is bound to original kind.
            match op.receipt {
                StageS1OperationReceipt::Intent(receipt) => seq.serialize_element(&(
                    kind,
                    op.original.bytes,
                    op.original_digest,
                    op.ordinal,
                    op.actor_pubkey,
                    op.session_epoch,
                    op.sequence_or_nonce,
                    op.event_range.start,
                    op.event_range.end,
                    op.actual_spend,
                    receipt,
                ))?,
                StageS1OperationReceipt::Register(receipt)
                | StageS1OperationReceipt::Revoke(receipt) => seq.serialize_element(&(
                    kind,
                    op.original.bytes,
                    op.original_digest,
                    op.ordinal,
                    op.actor_pubkey,
                    op.session_epoch,
                    op.sequence_or_nonce,
                    op.event_range.start,
                    op.event_range.end,
                    op.actual_spend,
                    receipt,
                ))?,
            }
        }
        seq.end()
    }
}
impl PreparedOriginalFrame {
    pub(crate) fn encode(
        view: &StageS1OriginalCommitView<'_>,
        parent_ledger: [u8; 32],
        next_ledger: [u8; 32],
        memory: &MemoryBudget,
        work: &mut dyn FnMut(u64, u64) -> Result<(), ExecutionError>,
    ) -> io::Result<Self> {
        if view.operations.len() > 128
            || view.commit_tick == 0
            || view.tail_range.end != view.events.len()
            || view.tail_range.start > view.tail_range.end
            || view.operations.is_empty() && view.tail_range.is_empty()
        {
            return Err(invalid());
        }
        let mut end = 0;
        for (ordinal, op) in view.operations.iter().enumerate() {
            work(1, op.original.bytes.len() as u64).map_err(io::Error::other)?;
            let receipt_ok = match (op.original.kind, op.receipt) {
                (StageS1OriginalKind::Intent, StageS1OperationReceipt::Intent(r)) => {
                    r.actor_pubkey == op.actor_pubkey
                        && r.session_epoch == op.session_epoch
                        && r.client_seq.get() == op.sequence_or_nonce
                        && r.commit_tick.get() == view.commit_tick
                        && r.original_intent_digest == op.original_digest
                }
                (StageS1OriginalKind::Register, StageS1OperationReceipt::Register(r))
                | (StageS1OriginalKind::Revoke, StageS1OperationReceipt::Revoke(r)) => {
                    r.actor_pubkey == op.actor_pubkey
                        && r.session_epoch == op.session_epoch
                        && r.commit_tick.get() == view.commit_tick
                        && !r.repeated
                }
                _ => false,
            };
            if op.ordinal as usize != ordinal
                || op.event_range.start != end
                || op.event_range.end < end
                || op.event_range.end > view.tail_range.start
                || op.original.bytes.is_empty()
                || *blake3::hash(op.original.bytes).as_bytes() != op.original_digest
                || !receipt_ok
            {
                return Err(invalid());
            }
            end = op.event_range.end;
        }
        if end != view.tail_range.start {
            return Err(invalid());
        }
        // Each returned original Vec carries a split fee from the existing
        // bounded codec; neither canonical pass touches global empty hashes.
        let parent = view
            .parent_roots
            .canonical_bytes_bounded_with_work(memory, MemoryClass::Ordinary, work)
            .map_err(io::Error::other)?;
        let next = view
            .next_roots
            .canonical_bytes_bounded_with_work(memory, MemoryClass::Ordinary, work)
            .map_err(io::Error::other)?;
        let payload = memory
            .reserve(MAX_PAYLOAD, MemoryClass::Ordinary)
            .map_err(io::Error::other)?;
        // Worst case old header and new grown frame both exist during realloc.
        let writer_copy = memory
            .reserve(MAX_PAYLOAD + 2 * HEADER_BYTES, MemoryClass::Ordinary)
            .map_err(io::Error::other)?;
        let mut output = Bounded {
            bytes: Vec::with_capacity(MAX_PAYLOAD),
            work,
            cause: None,
        };
        if output.bytes.capacity() != MAX_PAYLOAD {
            return Err(invalid());
        }
        let mut consumed = [None; 8];
        for (slot, item) in consumed.iter_mut().zip(view.consumed.iter()) {
            *slot = Some((item.cid, item.byte_len, item.kind as u8));
        }
        let encoded = serde_cbor::to_writer(
            &mut output,
            &(
                "oasis7.host.original.v1",
                view.commit_tick,
                view.leader_epoch,
                view.deterministic_time_ms,
                parent.as_slice(),
                next.as_slice(),
                view.legacy_state_root,
                view.legacy_authorization_root,
                view.legacy_receipts_root,
                parent_ledger,
                next_ledger,
                view.events,
                Operations(view),
                (view.tail_range.start, view.tail_range.end),
                consumed,
            ),
        );
        if let Some(cause) = output.cause.take() {
            return Err(io::Error::other(cause));
        }
        encoded.map_err(io::Error::other)?;
        drop((parent, next));
        Ok(Self {
            frame: WalFrame {
                tick: view.commit_tick,
                epoch: view.leader_epoch,
                payload: output.bytes,
            },
            _payload: payload,
            _writer_copy: writer_copy,
        })
    }
}
