//! Bounded warm exact proofs plus fixed session watermarks. Historical proofs
//! remain in actual WAL and must pass scan_committed plus canonical ledger checks.
use crate::stage_s1_original_frame::{PreparedOriginalFrame, contribute_io};
use oasis7_client_api::orthogonal_response::{AuthorityOperation, IntentReceipt};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, ReservedValue};
use oasis7_runtime::stage_s1::{
    command_wal::WalFrame,
    dedup_table::{DedupSlot64, DedupTable, PreparedDedupBatch, SequenceDecision},
    host_contract::actor_key_digest,
    prepared_batch::{StageS1OperationReceipt, StageS1OriginalCommitView, StageS1OriginalKind},
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use std::{io, mem::size_of};
const WARM_SLOTS: usize = 1024;
const WARM_ORIGINAL: usize = 4096;
fn original_mismatch() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "original differs from committed sequence",
    )
}
fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "Host ledger preparation binding",
    )
}
#[derive(Clone)]
pub(crate) enum OwnedReceipt {
    Intent(IntentReceipt),
    Register(AuthorityOperation),
    Revoke(AuthorityOperation),
}
struct WarmProof {
    kind: StageS1OriginalKind,
    actor: [u8; 32],
    epoch: u32,
    sequence: u64,
    original: ReservedValue<Vec<u8>>,
    receipt: OwnedReceipt,
}
struct WarmRing {
    entries: Vec<Option<WarmProof>>,
    next: usize,
    _slots: MemoryReservation,
}
/// This cache never rejects a legitimate original for exceeding its cache limit.
/// Such an original is absent here and must be proven from the real cold WAL.
pub(crate) struct HostLedger {
    table: DedupTable,
    warm: WarmRing,
    hash: [u8; 32],
    world: [u8; 16],
}
/// One authenticated original identity and exact bytes, never a watermark proof.
pub(crate) struct OriginalQuery<'a> {
    pub(crate) kind: StageS1OriginalKind,
    pub(crate) actor: [u8; 32],
    pub(crate) epoch: u32,
    pub(crate) sequence: u64,
    pub(crate) original: &'a [u8],
}
pub(crate) enum IntentLookup {
    Fresh,
    Cached(IntentReceipt),
    ColdRequired,
    Sequence(SequenceDecision),
}
struct PaidAdditions {
    entries: Vec<Option<WarmProof>>,
    _allocation: MemoryReservation,
}
pub(crate) struct PreparedHostLedger<'a> {
    frame: PreparedOriginalFrame,
    state: PreparedHostLedgerState<'a>,
}
pub(crate) struct PreparedHostLedgerState<'a> {
    table: PreparedDedupBatch<'a>,
    warm: &'a mut WarmRing,
    root: &'a mut [u8; 32],
    additions: PaidAdditions,
    hash: [u8; 32],
}
impl HostLedger {
    pub(crate) fn new<C: FnMut() -> bool>(
        world: [u8; 16],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<Self> {
        contribute_io(ctx, |ctx| {
            ctx.qualify_owned_control_allocations()
                .map_err(io::Error::other)?;
            ctx.charge_work(
                WARM_SLOTS as u64 + 1,
                2 * (DedupTable::allocation_bytes() + WARM_SLOTS * size_of::<Option<WarmProof>>())
                    as u64,
            )
            .map_err(io::Error::other)?;
            Self::new_inner(world, ctx)
        })
    }
    fn new_inner<C: FnMut() -> bool>(
        world: [u8; 16],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<Self> {
        let memory = ctx.memory_budget();
        let slots = memory
            .reserve(
                WARM_SLOTS * size_of::<Option<WarmProof>>(),
                MemoryClass::Ordinary,
            )
            .map_err(io::Error::other)?;
        let mut entries = Vec::with_capacity(WARM_SLOTS);
        if entries.capacity() != WARM_SLOTS {
            return Err(invalid());
        }
        entries.resize_with(WARM_SLOTS, || None);
        Ok(Self {
            table: DedupTable::new_paid(memory)?,
            warm: WarmRing {
                entries,
                next: 0,
                _slots: slots,
            },
            hash: [0; 32],
            world,
        })
    }
    pub(crate) fn lookup_intent<C: FnMut() -> bool>(
        &self,
        actor: [u8; 32],
        epoch: u32,
        seq: u64,
        original: &[u8],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<IntentLookup> {
        // The actual signed original/live registry must already be rechecked by
        // the sole writer. A watermark alone is never a historical ACK proof.
        ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)
            .map_err(io::Error::other)?;
        let decision = self.table.classify_metered(
            &actor_key_digest(self.world, actor),
            epoch,
            seq,
            &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
        )?;
        if decision == SequenceDecision::Execute {
            return Ok(IntentLookup::Fresh);
        }
        if matches!(
            decision,
            SequenceDecision::Cached(_) | SequenceDecision::StaleSequence
        ) {
            for proof in self.warm.entries.iter().flatten() {
                ctx.charge_work(1, 0).map_err(io::Error::other)?;
                if proof.kind == StageS1OriginalKind::Intent
                    && proof.actor == actor
                    && proof.epoch == epoch
                    && proof.sequence == seq
                {
                    ctx.charge_work(1, original.len() as u64)
                        .map_err(io::Error::other)?;
                    if proof.original.as_slice() != original {
                        return Err(original_mismatch());
                    }
                    if let OwnedReceipt::Intent(receipt) = &proof.receipt {
                        return Ok(IntentLookup::Cached(receipt.clone()));
                    }
                    return Err(invalid());
                }
            }
            return Ok(IntentLookup::ColdRequired);
        }
        Ok(IntentLookup::Sequence(decision))
    }
    /// Read a historical exact proof from actual committed WAL. A found record
    /// remains private until every frame/guard and the live ledger endpoint pass.
    pub(crate) fn lookup_cold<C: FnMut() -> bool>(
        &self,
        writer: &mut oasis7_runtime::stage_s1::anchored_writer::AnchoredWriter,
        work: &mut oasis7_runtime::stage_s1::anchored_writer::AnchorRecoveryWork,
        fence: oasis7_runtime::stage_s1::anchored_writer::WalFence<'_>,
        query: OriginalQuery<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<Option<OwnedReceipt>> {
        let OriginalQuery {
            kind,
            actor,
            epoch,
            sequence,
            original,
        } = query;
        use crate::stage_s1_cold_proof::{ColdOperation, SealedOriginal, build};
        let memory = ctx.memory_budget().clone();
        // Actual owned layout: inner bytes <= frame; all decoded original
        // byte sequences together <= inner bytes; at most 128 fixed metadata
        // records. No WorldEvent/RootSet graph or arbitrary T is constructed.
        let maximum = 2 * oasis7_runtime::stage_s1::command_wal::MAX_PAYLOAD
            + 128 * size_of::<ColdOperation>()
            + size_of::<SealedOriginal>();
        let mut previous = [0; 32];
        let mut found = None;
        let mut seen_target = false;
        let mut mismatched = false;
        writer.scan_committed(&memory, work, fence, |frame| {
            let paid = ctx
                .decode_host_original(&frame.payload, maximum, build)
                .map_err(|error| {
                    if matches!(
                        &error,
                        oasis7_world_state::control_page_cbor::ControlPageError::Invalid(_)
                    ) {
                        io::Error::new(io::ErrorKind::InvalidData, error)
                    } else {
                        io::Error::other(error)
                    }
                })?;
            let record = paid.value();
            if record.parent != previous || record.tick != frame.tick || record.epoch != frame.epoch
            {
                return Err(invalid());
            }
            previous = record.hash;
            for op in &record.operations {
                ctx.charge_work(1, 0).map_err(io::Error::other)?;
                if op.kind == kind
                    && op.actor == actor
                    && op.epoch == epoch
                    && op.sequence == sequence
                {
                    ctx.charge_work(1, original.len() as u64)
                        .map_err(io::Error::other)?;
                    if seen_target {
                        return Err(invalid());
                    }
                    seen_target = true;
                    if op.original.as_slice() != original {
                        mismatched = true;
                    } else {
                        found = Some(op.receipt.clone());
                    }
                }
            }
            Ok(record.hash)
        })?;
        if previous != self.hash {
            writer.require_recovery();
            return Err(invalid());
        }
        // A changed caller original is a request rejection, not storage damage.
        // It still waits for complete chain and live endpoint validation.
        if mismatched {
            return Err(original_mismatch());
        }
        Ok(found)
    }
    pub(crate) fn prepare<'a, C: FnMut() -> bool>(
        &'a mut self,
        view: &StageS1OriginalCommitView<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<PreparedHostLedger<'a>> {
        contribute_io(ctx, move |ctx| {
            let frame = PreparedOriginalFrame::encode(view, self.hash, ctx)?;
            let state = self.prepare_state(view, frame.ledger_hash, ctx)?;
            Ok(PreparedHostLedger { frame, state })
        })
    }

    pub(crate) fn prepare_replay<'a, C: FnMut() -> bool>(
        &'a mut self,
        record: &crate::stage_s1_replay_record::OriginalReplayRecord,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedHostLedgerState<'a>, crate::stage_s1_replay_record::ReplayRecordError> {
        use crate::stage_s1_replay_record::ReplayRecordError;
        let sealed = record.projection.value();
        record.with_view(ctx, move |view, ctx| {
            if self.hash != sealed.sealed.parent {
                return Err(ReplayRecordError::Invalid("replay ledger parent"));
            }
            self.prepare_state(&view, sealed.sealed.hash, ctx)
                .map_err(ReplayRecordError::Ledger)
        })
    }
    fn prepare_state<'a, C: FnMut() -> bool>(
        &'a mut self,
        view: &StageS1OriginalCommitView<'_>,
        hash: [u8; 32],
        ctx: &mut ControlPageContext<'_, C>,
    ) -> io::Result<PreparedHostLedgerState<'a>> {
        if view.operations.len() > 128 {
            return Err(invalid());
        }
        let memory = ctx.memory_budget().clone();
        let count = view.operations.len();
        let additions_fee = memory
            .reserve(
                count * size_of::<Option<WarmProof>>(),
                MemoryClass::Ordinary,
            )
            .map_err(io::Error::other)?;
        let mut additions = Vec::with_capacity(count);
        if additions.capacity() != count {
            return Err(invalid());
        }
        // Fixed stack input is bounded by the producer's real 128-op contract.
        let mut slots = [DedupSlot64 {
            last_seq: 0,
            session_epoch: 0,
            outcome_code: 0,
            last_active_window: 0,
            actor_key_digest: [0; 16],
            receipt_hash: [0; 32],
        }; 128];
        let mut slot_count = 0;
        for op in view.operations {
            let receipt = match op.receipt {
                StageS1OperationReceipt::Intent(r) => {
                    ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)
                        .map_err(io::Error::other)?;
                    slots[slot_count] = DedupSlot64 {
                        last_seq: r.client_seq.get(),
                        session_epoch: r.session_epoch,
                        outcome_code: r.outcome_code,
                        last_active_window: 0,
                        actor_key_digest: actor_key_digest(self.world, r.actor_pubkey),
                        receipt_hash: r.receipt_hash,
                    };
                    slot_count += 1;
                    OwnedReceipt::Intent(r.clone())
                }
                StageS1OperationReceipt::Register(r) => OwnedReceipt::Register(r.clone()),
                StageS1OperationReceipt::Revoke(r) => OwnedReceipt::Revoke(r.clone()),
            };
            if op.original.bytes.len() > WARM_ORIGINAL {
                additions.push(None);
                continue;
            }
            ctx.charge_work(1, op.original.bytes.len() as u64)
                .map_err(io::Error::other)?;
            let fee = memory
                .reserve(op.original.bytes.len(), MemoryClass::Ordinary)
                .map_err(io::Error::other)?;
            let mut original = Vec::with_capacity(op.original.bytes.len());
            if original.capacity() != op.original.bytes.len() {
                return Err(invalid());
            }
            original.extend_from_slice(op.original.bytes);
            additions.push(Some(WarmProof {
                kind: op.original.kind,
                actor: op.actor_pubkey,
                epoch: op.session_epoch,
                sequence: op.sequence_or_nonce,
                original: fee.retain(original),
                receipt,
            }));
        }
        let additions = PaidAdditions {
            entries: additions,
            _allocation: additions_fee,
        };
        let table = self.table.prepare_publish_batch(
            &slots[..slot_count],
            &memory,
            &mut |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
        )?;
        Ok(PreparedHostLedgerState {
            table,
            warm: &mut self.warm,
            root: &mut self.hash,
            additions,
            hash,
        })
    }
}
impl PreparedHostLedger<'_> {
    pub(crate) fn frame(&self) -> &WalFrame {
        &self.frame.frame
    }
    pub(crate) fn ledger_hash(&self) -> [u8; 32] {
        self.state.hash
    }
    pub(crate) fn install(self) {
        self.state.install();
    }
}
impl PreparedHostLedgerState<'_> {
    /// Called only after the real Runtime candidate and WAL commit succeed.
    /// All Vec capacity and physical original allocations were prepared above.
    pub(crate) fn install(mut self) {
        self.table.install();
        for proof in self.additions.entries.iter_mut() {
            self.warm.entries[self.warm.next] = proof.take();
            self.warm.next = (self.warm.next + 1) % WARM_SLOTS;
        }
        *self.root = self.hash;
    }
}

#[cfg(all(test, unix))]
#[path = "stage_s1_host_ledger_tests.rs"]
mod tests;
