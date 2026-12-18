use super::*;
impl TrustedCommandStage<'_> {
    // dark: #8600
    pub(in crate::world) fn append_indexed_factory_built<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: NativeFactoryBuiltEvent,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event.into_owned(),
            Domain::FactoryBuilt,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    // dark: #8600
    pub(in crate::world) fn append_indexed_factory_depreciation<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: NativeFactoryDepreciationEvent,
        apply: impl FnOnce(&mut Self, &crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<(), PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event.into_owned(),
            Domain::FactoryDepreciation,
            |_, _| Ok(()),
            |stage, body| match body {
                WorldEventBody::Domain(body) => apply(stage, body),
                _ => Err(PagedActionError::Invalid(
                    "factory depreciation domain body",
                )),
            },
        )?;
        Ok(())
    }
}

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_indexed_transit_completion<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event:crate::world::paged_actions::commands::authorization::tick::material_transit::NativeTransitCompletion,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event.into_owned(),
            Domain::TransitCompletion,
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }
}

use crate::world::paged_actions::commands::authorization::tick::SystemTailEvent;
impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_system_tail<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: SystemTailEvent,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError> {
        let (event, domain) = match event {
            SystemTailEvent::Epoch(row) => (row.into_owned(), Domain::EpochTail),
            SystemTailEvent::Recipe(row) => (row.into_owned(), Domain::RecipeTail),
            SystemTailEvent::Contract(row) => (row.into_owned(), Domain::ContractTail),
        };
        self.append_owned_module_event(
            io,
            event,
            domain,
            |_, _| Ok(()),
            |_, body| match body {
                WorldEventBody::Domain(body) => apply(body),
                _ => Err(PagedActionError::Invalid("system tail domain")),
            },
        )
    }
    pub(in crate::world) fn append_indexed_system_rule<
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    >(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
    ) -> Result<u64, PagedActionError> {
        self.append_owned_module_event(io, event, Domain::RuleTail, |_, _| Ok(()), |_, _| Ok(()))
    }
}
