//! Original manifest DATA in the private complete-tick candidate.
//! The enclosing governance producer must prepare its complete atomic group;
//! this port does not admit a proposal or publish a partial canonical result.
#[cfg(test)]
#[path = "paged_tick_manifest_publication_tests.rs"]
mod tests;
use super::TickFrame;
use crate::WorldEventBody;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::OwnedTickEvent;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn publish_manifest_update_event(
        &mut self,
        event: OwnedTickEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "manifest publication Stage missing",
                        ))
                    })
                })
            });
        };
        stage.check_indexed_control(control)?;
        let mut stage = self.commands.stage.take().expect("checked manifest Stage");
        let governance = &mut self.governance;
        let result = stage.append_indexed_manifest_update_using(control, event, |_, event| {
            let WorldEventBody::ManifestUpdated(update) = &event.body else {
                return Err(PagedActionError::Invalid("manifest publication domain"));
            };
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|ctx| {
                        let manifest =
                            ctx.clone_tick_world_manifest_graph(&update.manifest, maximum)?;
                        governance.contribute_manifest(manifest, ctx)
                    })
                })
            })
        });
        // The failed complete candidate remains private and poisoned. Preserve
        // the Stage for error observation and the enclosing Frame's cleanup.
        self.commands.stage = Some(stage);
        result
    }
}
