//! Only the validated command handler calls this late list contribution.
use super::*;

impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    IndexedCommandControl<'_, '_, '_, R, W, C>
{
    pub(in crate::world) fn finalize_links(
        &self,
        audit: &crate::CapabilityAuthorizationAuditReceipt,
        links: &std::collections::BTreeMap<String, crate::CapabilityEffectReceiptLink>,
    ) -> Result<(), ControlPageError> {
        self.with_control(|tx, source, sink, ctx| {
            oasis7_world_state::control_page_cbor::finalize_indexed_command_effects(
                tx,
                source,
                sink,
                ctx,
                audit,
                links,
                self.maximum_original,
            )
        })
    }
}
