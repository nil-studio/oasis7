//! Private field/publication segment of the complete depreciation prologue.
//! Selection and the pre-batch snapshot belong to the full batch producer.
use super::TickFrame;
use crate::WorldEventBody;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_world_state::control_page_cbor::OwnedTickDomainEvent;
use std::cell::RefCell;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Publish a prebuilt DATA body using this Stage's actual allocator.
    /// This private segment never routes: the complete prologue must publish
    /// its entire prepared batch before invoking any module subscriber.
    /// Every failure discards the enclosing Frame and produces no Ready.
    pub(super) fn publish_factory_depreciation_body(
        &mut self,
        body: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(stage) = self.commands.stage.as_ref() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid(
                            "factory publication Stage missing",
                        ))
                    })
                })
            });
        };
        stage.check_indexed_control(control)?;
        let meta = stage.current_event_metadata(None);
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    Ok::<_, PagedActionError>(ctx.wrap_tick_domain_event(meta, body, maximum)?)
                })
            })
        })?;
        // Wrapping above ends its context loan before Stage publication.
        let mut stage = self.commands.stage.take().expect("checked factory Stage");
        let materials = &mut self.materials;
        let factories = &mut self.factories;
        let plan = RefCell::new(None);
        let result = stage.append_indexed_factory_depreciation_using(
            control,
            event,
            |_, event| {
                let target = materials;
                let WorldEventBody::Domain(body) = &event.body else {
                    return Err(PagedActionError::Invalid("factory publication domain"));
                };
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            // Industry normalizes materials even for a missing
                            // Factory; its outer-key lookup follows normalization.
                            *plan.borrow_mut() =
                                Some(target.prepare_factory_depreciation_body(body, maximum, ctx)?);
                            factories.contribute_durability_event(body, ctx)?;
                            Ok(())
                        })
                    })
                })
            },
            |_, _| {
                plan.borrow_mut()
                    .take()
                    .expect("prepared factory materials")
                    .apply();
                Ok(())
            },
        );
        self.commands.stage = Some(stage);
        result
    }
}

#[cfg(test)]
#[path = "paged_tick_factory_publication_tests.rs"]
mod tests;
