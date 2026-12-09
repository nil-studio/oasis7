//! Rebuild the private Host watermark owner from actual guarded originals.
use super::{
    PreflightError, StageS1IntentOwner, actor_key_digest, history::data_error,
    prepare_intent_watermarks,
};
use crate::stage_s1_intent_verification::retained_intent_has_identity;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
    dedup_table::{DedupSlot64, DedupTable},
    host_contract::HostAdmissionError,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalLimits,
    StageS1OriginalOperation, StageS1OriginalReceipt,
};
use std::{io, mem::size_of, path::Path};

/// Both sides of the Host's owned writer have been recovered together. A later
/// Runtime replay must still qualify its original session and RootSet state
/// against this exact endpoint before enabling admission.
// dark: #8601
pub(super) struct RecoveredIntentLedger {
    owner: StageS1IntentOwner,
    final_ledger: [u8; 32],
}

#[cfg(test)]
impl RecoveredIntentLedger {
    pub(super) fn observed(&self) -> (&StageS1IntentOwner, [u8; 32]) {
        (&self.owner, self.final_ledger)
    }
}

impl RecoveredIntentLedger {
    // dark: #8601
    pub(super) fn recover<C: FnMut() -> bool>(
        directory: &Path,
        scope: WalScope,
        initial_ledger: [u8; 32],
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        ctx.contribute(|ctx| -> Result<Self, PreflightError> {
            let mut watermarks = prepare_intent_watermarks(ctx)?;
            let memory = ctx.memory_budget().clone();
            let mut replayed = (0, initial_ledger);
            let (writer, final_ledger) = AnchoredWriter::recover_genesis_paid_linked(
                directory,
                scope,
                initial_ledger,
                &memory,
                work,
                fence,
                |world, parent_ledger, frame| {
                    let original = ctx
                        .decode_stage_s1_original_record(
                            &frame.payload,
                            StageS1OriginalExpectation {
                                tick: frame.tick,
                                leader_epoch: frame.epoch,
                                parent_ledger,
                            },
                            limits,
                        )
                        .map_err(data_error)?;
                    let original = original.metadata();
                    apply_intent_watermarks(&mut watermarks, world, original.operations, ctx)?;
                    replayed = (frame.tick, original.ledger);
                    Ok(original.ledger)
                },
            )
            .map_err(PreflightError::Io)?;
            if replayed != (writer.last_tick(), final_ledger) {
                return Err(PreflightError::Io(invalid(
                    "Stage S1 recovered ledger endpoint",
                )));
            }
            Ok(Self {
                owner: StageS1IntentOwner {
                    writer,
                    watermarks,
                    watermark_tick: replayed.0,
                },
                final_ledger,
            })
        })
        .map_err(PreflightError::into_host)
    }
}

fn apply_intent_watermarks<C: FnMut() -> bool>(
    table: &mut DedupTable,
    world: [u8; 16],
    operations: &[StageS1OriginalOperation],
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<()> {
    let memory = ctx.memory_budget().clone();
    let reserved = operations.len() * size_of::<DedupSlot64>();
    let _fee = memory
        .reserve(reserved, MemoryClass::Ordinary)
        .map_err(io::Error::other)?;
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(operations.len())
        .map_err(|_| io::Error::other("Stage S1 recovered slot allocation"))?;
    if slots.capacity() != operations.len() {
        return Err(io::Error::other("Stage S1 recovered slot capacity"));
    }
    for operation in operations {
        ctx.charge_work(1, 0).map_err(io::Error::other)?;
        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
            continue;
        };
        if !retained_intent_has_identity(
            &operation.original,
            world,
            receipt.actor_pubkey,
            receipt.session_epoch,
            receipt.client_seq.get(),
            ctx,
        )
        .map_err(io::Error::other)?
        {
            return Err(invalid("Stage S1 recovered original Intent identity"));
        }
        ctx.charge_work(
            2,
            (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len() + size_of::<DedupSlot64>()) as u64,
        )
        .map_err(io::Error::other)?;
        slots.push(DedupSlot64 {
            last_seq: receipt.client_seq.get(),
            session_epoch: receipt.session_epoch,
            outcome_code: receipt.outcome_code,
            last_active_window: 0,
            actor_key_digest: actor_key_digest(world, receipt.actor_pubkey),
            receipt_hash: receipt.receipt_hash,
        });
    }
    table
        .prepare_publish_batch(&slots, &memory, &mut |visits, bytes| {
            ctx.charge_work(visits, bytes).map_err(io::Error::other)
        })?
        .install();
    Ok(())
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
