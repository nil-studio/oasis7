//! Ordinary indexed recipe events share the original action cause.
use super::*;

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_indexed_recipe_start_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        stocks: Option<PreparedNativeActorStocks>,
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
            |stage, event| match (&stocks, &event.body) {
                (
                    None,
                    WorldEventBody::Domain(crate::DomainEvent::RecipeStarted {
                        emergency_power_obligation: Some(_),
                        ..
                    }),
                ) => Ok(()),
                (
                    Some(stocks),
                    WorldEventBody::Domain(crate::DomainEvent::RecipeStarted {
                        emergency_power_obligation: None,
                        ..
                    }),
                ) => stocks.qualify(stage, io, action_id, event),
                _ => Err(PagedActionError::Invalid("recipe electricity authority")),
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary Recipe start body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    // The direct deposit writer has already applied the mailbox and debit
    // to private rows. Only the linked event is added to the stage here.
    pub(in crate::world) fn append_indexed_rule_result<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::WorldRuleResult(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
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

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_recipe_validation<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: crate::world::paged_actions::commands::authorization::tick::RecipeValidationEvent,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<(u64, u64), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let id = self.append_owned_module_event(
            io,
            event.into_owned(),
            Domain::RecipeValidation,
            |_, _| Ok(()),
            |_, body| {
                if let WorldEventBody::Domain(event) = body {
                    apply(event)?;
                }
                Ok(())
            },
        )?;
        Ok((
            id,
            World::product_validation_event_era_at_tail(
                id,
                self.next_event_id,
                self.next_event_id_era,
            ),
        ))
    }
}
