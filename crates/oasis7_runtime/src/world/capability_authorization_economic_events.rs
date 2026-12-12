//! Economic events that qualify actor stock before journaling and install it after append.
use super::*;
use crate::world::paged_actions::commands::authorization::tick::data_permissions::DataPermissionPublication;
use crate::world::paged_actions::commands::authorization::tick::resource_transfer::ResourceTransferPublication;

impl TrustedCommandStage<'_> {
    pub(in crate::world) fn append_indexed_data_permission_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: DataPermissionPublication,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(4, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("Data permission event work"),
            ));
        }
        let (action_id, event) = original.into_stage_input();
        self.append_owned_module_event(
            io,
            event,
            Domain::DataPermission(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("Data permission domain body"));
                };
                apply(body)
            },
        )
    }

    pub(in crate::world) fn append_indexed_resource_transfer_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: ResourceTransferPublication,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(4, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("resource transfer event work"),
            ));
        }
        let (action_id, event, stocks) = original.into_stage_input();
        let id = self.append_owned_module_event(
            io,
            event,
            Domain::ResourceTransfer(action_id),
            |stage, event| match (&stocks, &event.body) {
                (
                    Some(stocks),
                    WorldEventBody::Domain(crate::DomainEvent::ResourceTransferred { .. }),
                ) => stocks.qualify(stage, io, action_id, event),
                (None, WorldEventBody::Domain(crate::DomainEvent::ActionRejected { .. })) => Ok(()),
                _ => Err(PagedActionError::Invalid("resource transfer stock outcome")),
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("resource transfer domain body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    pub(in crate::world) fn append_indexed_economic_contract_using<R, W, C>(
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
        let charge = io.with_control(|_, _, _, ctx| ctx.charge_work(1, 0));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("economic contract event work"),
            ));
        }
        let id = self.append_owned_module_event(
            io,
            event,
            Domain::EconomicContract(action_id),
            |stage, event| {
                if let Some(stocks) = &stocks {
                    stocks.qualify(stage, io, action_id, event)?;
                }
                Ok(())
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("economic contract domain body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    pub(in crate::world) fn append_indexed_war_declaration_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        stock: super::super::module_charge::PreparedWarStock,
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
            Domain::WarDeclaration(action_id),
            |_, _| Ok(()),
            |stage, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary war declaration body"));
                };
                apply(body)?;
                stock.install(stage);
                Ok(())
            },
        )
    }

    pub(in crate::world) fn append_indexed_war_conclusion<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        mut prepare: impl FnMut(
            &Self,
            &crate::WarParticipantOutcome,
        ) -> Result<
            super::super::module_charge::PreparedWarStock,
            PagedActionError,
        >,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::WarConclusion,
            |_, _| Ok(()),
            |stage, body| {
                let WorldEventBody::Domain(crate::DomainEvent::WarConcluded {
                    participant_outcomes,
                    ..
                }) = body
                else {
                    return Err(PagedActionError::Invalid("ordinary war conclusion body"));
                };
                for outcome in participant_outcomes {
                    prepare(stage, outcome)?.install(stage);
                }
                Ok(())
            },
        )
    }
}
