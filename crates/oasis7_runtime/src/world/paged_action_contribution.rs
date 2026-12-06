//! One queue DATA contribution on the caller's existing transaction.
use super::*;

pub(super) struct ActionContributionIo<'a, 'tx, 'ctx, R: MerkleNodeReader, W, C> {
    pub(super) tx: &'a mut ExecutionTransaction<'tx, R>,
    pub(super) source: &'a R,
    pub(super) sink: &'a mut W,
    pub(super) ctx: &'a mut ControlPageContext<'ctx, C>,
    pub(super) metadata: &'a mut ActionOwnerMetadata,
    pub(super) maximum_pending: u64,
    pub(super) maximum_original: usize,
}
impl<R: MerkleNodeReader + ValueNodeReader, W: ValueNodeWriter, C: FnMut() -> bool>
    ActionContributionIo<'_, '_, '_, R, W, C>
{
    /// Both callers prepay their bounded outcome carrier, including a consumed
    /// ReservedValue Box, before calling this shared queue contribution.
    pub(super) fn apply(
        &mut self,
        request: PagedActionRequest,
    ) -> Result<PagedActionOutcome, PagedActionError> {
        let tx = &mut *self.tx;
        let sink = &mut *self.sink;
        let ctx = &mut *self.ctx;
        let metadata = &mut *self.metadata;
        match request {
            PagedActionRequest::ConsumeFront => {
                let value = consume_indexed_action_front(
                    tx,
                    self.source,
                    sink,
                    ctx,
                    self.maximum_original,
                )?;
                Ok(PagedActionOutcome::Consumed(value.map(Box::new)))
            }
            PagedActionRequest::RemoveId(id) => {
                let n = edit_indexed_actions(
                    tx,
                    self.source,
                    sink,
                    ctx,
                    IndexedActionEdit::RemoveId(id),
                    self.maximum_original,
                )?;
                Ok(PagedActionOutcome::Removed(n))
            }
            submit => {
                let (action, authorization, origin) = match submit {
                    PagedActionRequest::Submit(a) => (a, None, None),
                    PagedActionRequest::Governance(a, g) => (a, Some(g), None),
                    PagedActionRequest::Recipe(a, o) => {
                        match &a {
                            Action::ScheduleRecipe {
                                requester_agent_id,
                                factory_id,
                                recipe_id,
                                ..
                            } if o.matches_recipe(requester_agent_id, factory_id, recipe_id) => {}
                            _ => {
                                return Err(PagedActionError::Invalid(
                                    "committed recipe origin action mismatch",
                                ));
                            }
                        }
                        (a, None, Some(o))
                    }
                    _ => unreachable!(),
                };
                let (id, next, era) =
                    World::preview_rolling_sequence_id(metadata.next_id, metadata.era);
                let original = ActionEnvelope {
                    id,
                    action,
                    governance_authorization: authorization,
                    committed_recipe_origin: origin,
                };
                edit_indexed_actions(
                    tx,
                    self.source,
                    sink,
                    ctx,
                    IndexedActionEdit::Append(&original),
                    self.maximum_original,
                )?;
                metadata.next_id = next;
                metadata.era = era;
                let maximum = self.maximum_pending;
                while indexed_action_count(tx, self.source, ctx)? > maximum {
                    edit_indexed_actions(
                        tx,
                        self.source,
                        sink,
                        ctx,
                        IndexedActionEdit::PopFront,
                        self.maximum_original,
                    )?;
                    metadata.evicted = metadata.evicted.saturating_add(1);
                }
                Ok(PagedActionOutcome::Submitted(id))
            }
        }
    }
}
