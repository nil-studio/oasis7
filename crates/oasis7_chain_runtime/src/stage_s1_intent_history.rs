//! Exact original receipt readback from the writer that classified the intent.
use super::{
    ClassifiedIntent, ControlPageContext, ControlPageError, HostAdmissionError, IntentPath,
};
use oasis7_client_api::orthogonal_response::IntentReceipt;
use oasis7_runtime::stage_s1::anchored_writer::{AnchorRecoveryWork, WalFence};
use oasis7_world_state::control_page_cbor::{
    StageS1OriginalExpectation, StageS1OriginalKind, StageS1OriginalLimits,
    StageS1OriginalReadError, StageS1OriginalReceipt,
};
use std::{io, mem::size_of};

enum MatchedOriginal {
    Exact(IntentReceipt),
    Changed,
}

impl ClassifiedIntent<'_, '_> {
    /// A match is provisional until every later frame and the live writer
    /// endpoint have passed. The watermark never supplies a receipt.
    // dark: #8601
    pub(crate) fn read_retained_original<C: FnMut() -> bool>(
        self,
        fence: WalFence<'_>,
        anchor_work: &mut AnchorRecoveryWork,
        limits: StageS1OriginalLimits,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<IntentReceipt>, HostAdmissionError> {
        if !matches!(self.path, IntentPath::HistoryRequired) {
            return Err(HostAdmissionError::Invalid(
                "Stage S1 original history path",
            ));
        }
        let memory = ctx.memory_budget().clone();
        let mut found = None;
        ctx.contribute(|ctx| -> Result<(), super::PreflightError> {
            if !self.parent.watermarks.uses_paid_budget(&memory) {
                return Err(ControlPageError::Invalid("Stage S1 original history pool").into());
            }
            self.parent
                .append
                .scan_committed_linked(&memory, anchor_work, fence, |frame, parent_ledger| {
                    let decoded = ctx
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
                    let record = decoded.metadata();
                    for operation in record.operations {
                        ctx.charge_work(1, 1 + 32 + 4 + 8)
                            .map_err(io::Error::other)?;
                        if (
                            operation.kind,
                            operation.actor,
                            operation.epoch,
                            operation.sequence,
                        ) != (
                            StageS1OriginalKind::Intent,
                            self.original.actor_pubkey,
                            self.original.session_epoch,
                            self.original.client_seq,
                        ) {
                            continue;
                        }
                        if found.is_some() {
                            return Err(corrupt("duplicate Stage S1 retained original"));
                        }
                        let StageS1OriginalReceipt::Intent(receipt) = &operation.receipt else {
                            return Err(corrupt("Stage S1 retained receipt kind"));
                        };
                        let bytes = self.original.signed_bytes;
                        ctx.charge_work(1, bytes.len() as u64)
                            .map_err(io::Error::other)?;
                        found = Some(if operation.original.as_slice() == bytes {
                            ctx.charge_work(1, size_of::<IntentReceipt>() as u64)
                                .map_err(io::Error::other)?;
                            MatchedOriginal::Exact(receipt.clone())
                        } else {
                            MatchedOriginal::Changed
                        });
                    }
                    Ok(record.ledger)
                })
                .map_err(super::PreflightError::Io)
        })
        .map_err(super::PreflightError::into_host)?;
        match found {
            Some(MatchedOriginal::Exact(receipt)) => Ok(Some(receipt)),
            Some(MatchedOriginal::Changed) => Err(HostAdmissionError::Invalid(
                "different signed Stage S1 original for committed sequence",
            )),
            None => Ok(None),
        }
    }
}

pub(super) fn data_error(error: StageS1OriginalReadError) -> io::Error {
    match error {
        StageS1OriginalReadError::Control(error) => io::Error::other(error),
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

fn corrupt(reason: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, reason)
}
