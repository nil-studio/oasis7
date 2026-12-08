//! Bounded Host encoding of the real prepared Runtime owner's borrowed DATA.
use oasis7_formal_protocol::incremental_execution::{ExecutionError, RootSetV1};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_runtime::stage_s1::{
    command_wal::{HEADER_BYTES, MAX_PAYLOAD, WalFrame},
    prepared_batch::{StageS1OperationReceipt, StageS1OriginalCommitView, StageS1OriginalKind},
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use serde::{Serialize, ser::SerializeSeq};
use std::io;

enum HostPhaseFailure {
    Control(ControlPageError),
    Io(io::Error),
}
impl From<ControlPageError> for HostPhaseFailure {
    fn from(e: ControlPageError) -> Self {
        Self::Control(e)
    }
}
/// Keep the original I/O/typed cause while the actual shared context latches any
/// fatal allocation/work/profile failure across the complete Host DATA phase.
pub(crate) fn contribute_io<C: FnMut() -> bool, T>(
    ctx: &mut ControlPageContext<'_, C>,
    f: impl FnOnce(&mut ControlPageContext<'_, C>) -> io::Result<T>,
) -> io::Result<T> {
    ctx.contribute(|ctx| f(ctx).map_err(HostPhaseFailure::Io))
        .map_err(|error| match error {
            HostPhaseFailure::Control(error) => io::Error::other(error),
            HostPhaseFailure::Io(error) => error,
        })
}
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
    pub(crate) ledger_hash: [u8; 32],
    _payload: MemoryReservation,
    _writer_copy: MemoryReservation,
}
fn root_bytes<C: FnMut() -> bool>(
    root: &RootSetV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<ReservedValue<Vec<u8>>> {
    let memory = ctx.memory_budget().clone();
    let mut cause = None;
    let result = root.canonical_bytes_bounded_with_work(
        &memory,
        MemoryClass::Ordinary,
        &mut |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(|error| {
                cause = Some(error);
                ExecutionError::Aborted
            })
        },
    );
    if let Some(cause) = cause {
        return Err(io::Error::other(cause));
    }
    result.map_err(io::Error::other)
}
struct Bytes<'a>(&'a [u8]);
impl Serialize for Bytes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_bytes(self.0)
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
    pub(crate) fn encode<C: FnMut() -> bool>(
        view: &StageS1OriginalCommitView<'_>,
        parent_ledger: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<Self> {
        contribute_io(ctx, |ctx| Self::encode_inner(view, parent_ledger, ctx))
    }
    fn encode_inner<C: FnMut() -> bool>(
        view: &StageS1OriginalCommitView<'_>,
        parent_ledger: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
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
            ctx.charge_work(1, op.original.bytes.len() as u64)
                .map_err(io::Error::other)?;
            let receipt_ok = match (op.original.kind, op.receipt) {
                (StageS1OriginalKind::Intent, StageS1OperationReceipt::Intent(r)) => {
                    r.actor_pubkey == op.actor_pubkey
                        && r.session_epoch == op.session_epoch
                        && r.client_seq.get() == op.sequence_or_nonce
                        && r.commit_tick.get() == view.commit_tick
                        && r.original_intent_digest == op.original_digest
                }
                (StageS1OriginalKind::Register, StageS1OperationReceipt::Register(r)) => {
                    r.actor_pubkey == op.actor_pubkey
                        && r.session_epoch == op.session_epoch
                        && r.commit_tick.get() == view.commit_tick
                        && !r.repeated
                }
                (StageS1OriginalKind::Revoke, StageS1OperationReceipt::Revoke(r)) => {
                    r.actor_pubkey == op.actor_pubkey
                        && Some(r.session_epoch) == op.session_epoch.checked_add(1)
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
        let parent = root_bytes(view.parent_roots, ctx)?;
        let next = root_bytes(view.next_roots, ctx)?;
        let mut consumed = [None; 8];
        for (slot, item) in consumed.iter_mut().zip(view.consumed.iter()) {
            *slot = Some((item.cid, item.byte_len, item.kind as u8));
        }
        // The shared canonical serializer funds collect_str and every temporary
        // from the same continuing context, through both measurement and output.
        let inner = ctx
            .canonical_bytes(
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
                    view.events,
                    Operations(view),
                    (view.tail_range.start, view.tail_range.end),
                    consumed,
                ),
                MAX_PAYLOAD,
            )
            .map_err(io::Error::other)?;
        ctx.charge_work(1, inner.len() as u64)
            .map_err(io::Error::other)?;
        let ledger_hash = *blake3::hash(&inner).as_bytes();
        // The sealed envelope binds the complete canonical original, including
        // every event/root, into the continuing Host ledger chain. Borrowed
        // CBOR bytes also let the cold reader hash the real original directly.
        let canonical = ctx
            .canonical_bytes(
                &("oasis7.host.sealed-original.v1", Bytes(&inner), ledger_hash),
                MAX_PAYLOAD,
            )
            .map_err(io::Error::other)?;
        drop(inner);
        let memory = ctx.memory_budget();
        let length = canonical.len();
        let payload = memory
            .reserve(length, MemoryClass::Ordinary)
            .map_err(io::Error::other)?;
        // Internal WAL growth may coexist with its old 32-byte header. Charge
        // both requested allocations while the original payload stays live.
        let writer_copy = memory
            .reserve(
                (length + HEADER_BYTES).max(2 * HEADER_BYTES) + HEADER_BYTES,
                MemoryClass::Ordinary,
            )
            .map_err(io::Error::other)?;
        ctx.charge_work(1, length as u64)
            .map_err(io::Error::other)?;
        let mut bytes = Vec::with_capacity(length);
        if bytes.capacity() != length {
            return Err(invalid());
        }
        bytes.extend_from_slice(&canonical);
        drop(canonical);
        drop((parent, next));
        Ok(Self {
            frame: WalFrame {
                tick: view.commit_tick,
                epoch: view.leader_epoch,
                payload: bytes,
            },
            ledger_hash,
            _payload: payload,
            _writer_copy: writer_copy,
        })
    }
}
