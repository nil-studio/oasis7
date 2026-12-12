//! Prepare exact native original bytes for the anchored writer.
use super::command_wal::{MAX_PAYLOAD, PreparedWalFrame};
use oasis7_formal_protocol::incremental_value::ValueTreeError;
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, StageS1OriginalLimits, StageS1OriginalReadError,
    StageS1OriginalWrite,
};
use std::io;

/// Produce the checked frame and its ledger under one continuing allowance.
/// The frame is data for the sole writer and conveys no install authority.
// dark: #8601
pub fn prepare_stage_s1_original_frame<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    original: &StageS1OriginalWrite<'_>,
    mut limits: StageS1OriginalLimits,
) -> Result<(PreparedWalFrame, [u8; 32]), StageS1OriginalReadError> {
    limits.payload_bytes = limits.payload_bytes.min(MAX_PAYLOAD);
    ctx.contribute(|ctx| {
        let encoded = ctx.encode_stage_s1_original_record(original, limits)?;
        let memory = ctx.memory_budget().clone();
        let frame = PreparedWalFrame::prepare_with_work(
            original.identity.tick,
            original.identity.leader_epoch,
            encoded.payload(),
            &memory,
            |visits, bytes| ctx.charge_work(visits, bytes).map_err(io::Error::other),
        )
        .map_err(|error| ControlPageError::from(ValueTreeError::Io(error)))?;
        Ok((frame, encoded.ledger()))
    })
}
