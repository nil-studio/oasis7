//! Ordinary indexed recipe events share the original action cause.
use super::*;

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_indexed_recipe_start_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        stocks: PreparedNativeActorStocks,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let id = self.append_owned_module_event(
            io,
            event,
            Domain::RecipeStart(action_id),
            |stage, event| stocks.qualify(stage, io, action_id, event),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary Recipe start body"));
                };
                apply(body)
            },
        )?;
        stocks.install(self);
        Ok(id)
    }

    pub(in crate::world) fn append_indexed_production_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::Production(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid(
                        "ordinary production followup body",
                    ));
                };
                apply(body)
            },
        )
    }
}
