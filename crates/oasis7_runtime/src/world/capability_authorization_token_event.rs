use super::*;
impl TrustedCommandStage<'_> {
    // dark: #8600
    pub(in crate::world) fn append_indexed_starter_claim_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        route: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(2, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("starter claim event work"),
            ));
        }
        self.append_owned_module_event(
            io,
            event,
            Domain::StarterClaim(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("starter claim domain body"));
                };
                route(body)
            },
        )
    }

    // dark: #8600
    pub(in crate::world) fn append_indexed_monetary_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        route: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(2, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("main token event work"),
            ));
        }
        self.append_owned_module_event(
            io,
            event,
            Domain::Monetary(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("main token domain body"));
                };
                route(body)
            },
        )
    }
    pub(in crate::world) fn append_indexed_restricted_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        route: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(2, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("main token event work"),
            ));
        }
        self.append_owned_module_event(
            io,
            event,
            Domain::Restricted(action_id),
            |_, _| Ok(()),
            |_, body| {
                if matches!(body, WorldEventBody::Governance(_)) {
                    return Ok(());
                }
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("main token domain body"));
                };
                route(body)
            },
        )
    }
    pub(in crate::world) fn append_indexed_reward_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        stocks: Option<PreparedNativeActorStocks>,
        route: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let charge =
            io.with_control(|_, _, _, ctx| ctx.charge_work(2, std::mem::size_of::<u64>() as u64));
        if io.record(charge).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("main token event work"),
            ));
        }
        let id = self.append_owned_module_event(
            io,
            event,
            Domain::Reward(action_id),
            |stage, event| match (&stocks, &event.body) {
                (Some(stock), WorldEventBody::Domain(crate::DomainEvent::PowerRedeemed { .. })) => {
                    stock.qualify(stage, io, action_id, event)
                }
                (
                    None,
                    WorldEventBody::Domain(
                        crate::DomainEvent::PowerRedeemRejected { .. }
                        | crate::DomainEvent::NodePointsSettlementApplied { .. },
                    ),
                ) => Ok(()),
                _ => Err(PagedActionError::Invalid("reward stock mismatch")),
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("main token domain body"));
                };
                route(body)
            },
        )?;
        if let Some(stock) = stocks {
            stock.install(self);
        }
        Ok(id)
    }
}
