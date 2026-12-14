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
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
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
            |_, body| match body {
                WorldEventBody::Domain(body) => apply(body),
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
