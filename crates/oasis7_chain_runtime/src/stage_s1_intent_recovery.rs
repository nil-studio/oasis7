//! Rebuild the private Host watermark owner from actual guarded originals.
use super::{
    PreflightError, StageS1IntentOwner, actor_key_digest, history::data_error,
    prepare_intent_watermarks,
};
use crate::stage_s1_intent_verification::retained_intent_has_identity;
use oasis7_formal_protocol::incremental_execution::RootSetV1;
use oasis7_proto::memory_budget::MemoryClass;
use oasis7_runtime::stage_s1::{
    anchored_writer::{AnchorRecoveryWork, AnchoredWriter, WalFence, WalScope},
    archived_originals::check_stage_s1_original_root_transition,
    dedup_table::{DedupSlot64, DedupTable, PreparedDedupBatch},
    host_contract::HostAdmissionError,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, StageS1OriginalExpectation, StageS1OriginalLimits,
    StageS1OriginalOperation, StageS1OriginalReceipt, StageS1OriginalRecord,
};
use std::{io, mem::size_of, path::Path};

/// Both sides of the Host's owned writer have been recovered together. A later
/// Runtime replay must still qualify its original session and RootSet state
/// against this exact endpoint before enabling admission.
// dark: #8601
pub(super) struct RecoveredIntentLedger {
    owner: StageS1IntentOwner,
    final_ledger: [u8; 32],
    final_roots: [u8; 32],
}

// dark: #8601
pub(super) struct IntentRecoveryGenesis<'a> {
    pub(super) roots: &'a RootSetV1,
    pub(super) genesis_ref: &'a str,
    pub(super) ledger: [u8; 32],
}

#[cfg(test)]
impl RecoveredIntentLedger {
    pub(super) fn observed(&self) -> (&StageS1IntentOwner, [u8; 32]) {
        (&self.owner, self.final_ledger)
    }

    pub(super) fn observed_roots(&self) -> [u8; 32] {
        self.final_roots
    }
}

impl RecoveredIntentLedger {
    #[cfg(test)]
    pub(super) fn recover<C: FnMut() -> bool>(
        directory: &Path,
        genesis: IntentRecoveryGenesis<'_>,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Self, HostAdmissionError> {
        Self::recover_with_originals(directory, genesis, work, fence, limits, ctx, |_, _, _| {
            Ok(())
        })
    }

    /// Rebuild the Runtime candidate from the same original frames as the writer.
    /// The replay consumer remains provisional until the writer confirms the endpoint.
    // dark: #8601
    pub(super) fn recover_with_originals<C: FnMut() -> bool>(
        directory: &Path,
        genesis: IntentRecoveryGenesis<'_>,
        work: &mut AnchorRecoveryWork,
        fence: WalFence<'_>,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
        mut replay: impl FnMut(
            super::StreamParent<'_>,
            &StageS1OriginalRecord,
            &mut ControlPageContext<'_, C>,
        ) -> io::Result<()>,
    ) -> Result<Self, HostAdmissionError> {
        ctx.contribute(|ctx| -> Result<Self, PreflightError> {
            let mut final_roots = ctx.root_digest(genesis.roots)?;
            ctx.charge_work(
                6,
                (2 * (genesis.roots.world_id.len() + genesis.genesis_ref.len()) + 96) as u64,
            )?;
            let scope = WalScope::new(&genesis.roots.world_id, genesis.genesis_ref)
                .map_err(PreflightError::Io)?;
            let mut watermarks = super::BoundStreams {
                binding: super::DedupCheckpointBinding {
                    scope,
                    tick: 0,
                    ledger: genesis.ledger,
                },
                table: prepare_intent_watermarks(ctx)?,
            };
            let memory = ctx.memory_budget().clone();

            let (writer, final_ledger) = AnchoredWriter::recover_genesis_paid_linked(
                directory,
                scope,
                genesis.ledger,
                &memory,
                work,
                fence,
                |world, parent_ledger, frame| {
                    ctx.charge_work(4, 96).map_err(io::Error::other)?;
                    if Some(frame.tick) != watermarks.binding.tick.checked_add(1)
                        || parent_ledger != watermarks.binding.ledger
                    {
                        return Err(invalid("Stage S1 recovered watermark parent"));
                    }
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
                    ctx.check_stage_s1_original_authority_events(&original, world)
                        .map_err(data_error)?;
                    let metadata = original.metadata();
                    final_roots = check_stage_s1_original_root_transition(
                        ctx,
                        &memory,
                        &metadata,
                        final_roots,
                        genesis.roots,
                    )?;
                    // Check every stream before replay can touch even the private
                    // Runtime candidate. A failed replay drops the whole loan.
                    let next = plan_intent_watermarks(
                        &mut watermarks.table,
                        world,
                        metadata.operations,
                        ctx,
                    )?;
                    replay(
                        super::StreamParent {
                            binding: watermarks.binding,
                            table: next.parent_table(),
                        },
                        &original,
                        ctx,
                    )?;
                    next.install();
                    watermarks.binding.tick = frame.tick;
                    watermarks.binding.ledger = metadata.ledger;
                    Ok(metadata.ledger)
                },
            )
            .map_err(PreflightError::Io)?;
            if (watermarks.binding.tick, watermarks.binding.ledger)
                != (writer.last_tick(), final_ledger)
            {
                return Err(PreflightError::Io(invalid(
                    "Stage S1 recovered ledger endpoint",
                )));
            }
            Ok(Self {
                owner: StageS1IntentOwner { writer, watermarks },
                final_ledger,
                final_roots,
            })
        })
        .map_err(PreflightError::into_host)
    }

    // dark: #8601
    pub(super) fn into_replayed_owner(
        self,
        final_roots: [u8; 32],
    ) -> Result<StageS1IntentOwner, HostAdmissionError> {
        if self.final_roots != final_roots {
            return Err(HostAdmissionError::RecoveryRequired);
        }
        Ok(self.owner)
    }
}

fn plan_intent_watermarks<'a, C: FnMut() -> bool>(
    table: &'a mut DedupTable,
    world: [u8; 16],
    operations: &[StageS1OriginalOperation],
    ctx: &mut ControlPageContext<'_, C>,
) -> io::Result<PreparedDedupBatch<'a>> {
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
    table.prepare_publish_batch(&slots, &memory, &mut |visits, bytes| {
        ctx.charge_work(visits, bytes).map_err(io::Error::other)
    })
}

fn invalid(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
