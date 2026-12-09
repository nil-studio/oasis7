//! Bind one staged fresh original to the authenticated writer and leased inputs.
use super::{AssetAdmittedIntent, IntentParent, IntentPath};
use oasis7_cas::verified_retention::{MeteredAssetLeaseError, PreparedConsumedAssetLease};
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_runtime::stage_s1::{
    anchored_writer::QualifiedIntentAppend,
    command_wal::PreparedWalFrame,
    dedup_table::{DedupSlot64, PreparedDedupBatch},
    host_contract::actor_key_digest,
    prepared_original::prepare_stage_s1_original_frame,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, StageS1OriginalExpectation, StageS1OriginalKind,
    StageS1OriginalLimits, StageS1OriginalReadError, StageS1OriginalReceipt, StageS1OriginalWrite,
};
use std::io;

/// The original frame, same writer, next watermark and previously leased CAS
/// subset stay together while the actual Runtime candidate is still private.
pub(super) struct PreparedFreshIntent<'owner, 'cas, 'staged> {
    append: QualifiedIntentAppend<'owner>,
    frame: PreparedWalFrame,
    ledger: [u8; 32],
    receipt: &'staged IntentReceipt,
    watermarks: PreparedDedupBatch<'owner>,
    watermark_tick: &'owner mut u64,
    consumed: PreparedConsumedAssetLease<'cas, 'staged>,
}

#[cfg(test)]
impl PreparedFreshIntent<'_, '_, '_> {
    pub(super) fn observations(&self) -> (&[u8], [u8; 32], [u8; 32], u64, &IntentReceipt) {
        (
            self.frame.encoded(),
            self.ledger,
            self.append.tip().ledger(),
            *self.watermark_tick,
            self.receipt,
        )
    }
}

#[derive(Debug)]
pub(super) enum PrepareFreshIntentError {
    ForeignOriginal,
    Control(ControlPageError),
    Original(StageS1OriginalReadError),
    Assets(MeteredAssetLeaseError<ControlPageError>),
    Watermarks(io::Error),
}

impl<'owner, 'wire, 'cas> AssetAdmittedIntent<'owner, 'wire, 'cas> {
    /// Prepare this already-classified fresh original against the actual WAL
    /// parent. This wire descriptor does not attest a native World candidate.
    pub(super) fn prepare_fresh_original<'staged, C: FnMut() -> bool>(
        self,
        staged: &StageS1OriginalWrite<'staged>,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedFreshIntent<'owner, 'cas, 'staged>, PrepareFreshIntentError> {
        let (
            IntentParent {
                append,
                watermarks,
                watermark_tick,
            },
            original,
            path,
            lease,
        ) = self.into_inputs();
        let (IntentPath::Fresh { commit_tick }, Some(lease), [operation]) =
            (path, lease, staged.operations)
        else {
            return Err(PrepareFreshIntentError::ForeignOriginal);
        };
        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
            return Err(PrepareFreshIntentError::ForeignOriginal);
        };
        let tip = append.tip();
        let identity = &staged.identity;
        let bound = 2 * original.signed_bytes.len()
            + size_of::<PreparedFreshIntent<'_, '_, '_>>()
            + size_of::<StageS1OriginalExpectation>()
            + size_of::<IntentReceipt>();
        ctx.charge_work(12, bound as u64)
            .map_err(PrepareFreshIntentError::Control)?;
        if !watermarks.uses_paid_budget(ctx.memory_budget()) {
            return Err(PrepareFreshIntentError::Control(ControlPageError::Invalid(
                "Stage S1 watermark source pool",
            )));
        }
        if identity.tick != commit_tick
            || identity.parent_ledger != tip.ledger()
            || identity.leader_epoch < tip.committed_epoch()
            || tip
                .fence_epoch()
                .is_some_and(|epoch| epoch != identity.leader_epoch)
            || operation.kind != StageS1OriginalKind::Intent
            || operation.actor != original.actor_pubkey
            || operation.epoch != original.session_epoch
            || operation.sequence != original.client_seq
            || operation.original.as_slice() != original.signed_bytes
        {
            return Err(PrepareFreshIntentError::ForeignOriginal);
        }

        let consumed = lease
            .prepare_consumed(staged.consumed, |visits, bytes| {
                ctx.charge_work(visits, bytes)
            })
            .map_err(PrepareFreshIntentError::Assets)?;
        let (frame, ledger) = prepare_stage_s1_original_frame(ctx, staged, limits)
            .map_err(PrepareFreshIntentError::Original)?;
        ctx.charge_work(1, (2 * (16 + 32 + 32) + "oasis7.dedup.key.v1".len()) as u64)
            .map_err(PrepareFreshIntentError::Control)?;
        let slot = DedupSlot64 {
            last_seq: receipt.client_seq.get(),
            session_epoch: receipt.session_epoch,
            outcome_code: receipt.outcome_code,
            last_active_window: 0,
            actor_key_digest: actor_key_digest(tip.world(), receipt.actor_pubkey),
            receipt_hash: receipt.receipt_hash,
        };
        let memory = ctx.memory_budget().clone();
        let watermarks = watermarks
            .prepare_publish_batch(&[slot], &memory, &mut |visits, bytes| {
                ctx.charge_work(visits, bytes).map_err(io::Error::other)
            })
            .map_err(PrepareFreshIntentError::Watermarks)?;
        Ok(PreparedFreshIntent {
            append,
            frame,
            ledger,
            receipt,
            watermarks,
            watermark_tick,
            consumed,
        })
    }
}
