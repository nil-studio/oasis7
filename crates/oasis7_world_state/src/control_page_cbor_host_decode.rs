//! Trusted closed Host schemas only. This bridge does not qualify arbitrary T.
use super::*;
use oasis7_proto::{
    budgeted_cbor::{CborSpan, DecodeFrame, DecodeResult, decode_budgeted_cbor_root},
    memory_budget::PaidValue,
};
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// The closed caller must use DecodeFrame's actual paid construction for
    /// every owned child. Existing objects or aggregate MR adoption do not
    /// satisfy that contract. Canonical comparison uses the same original core.
    pub fn decode_host_original<T: Serialize>(
        &mut self,
        bytes: &[u8],
        maximum: usize,
        build: fn(&mut DecodeFrame<'_, '_>, CborSpan) -> DecodeResult<T>,
    ) -> Result<PaidValue<T>> {
        self.run(|ctx| {
            action_reader::qualify_allocations()?;
            decode_budgeted_cbor_root(
                bytes,
                ctx.memory,
                ctx.work.as_mut().ok_or(ControlPageError::Poisoned)?,
                &mut || (ctx.cancelled.borrow_mut())(),
                maximum,
                build,
            )
            .map_err(action_reader::frame_error)
        })
    }
}
