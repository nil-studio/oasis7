//! Ownership transfer for ordinary module events in the private indexed stage.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage,
    module_charge::PreparedNativeActorStocks,
};
use crate::world::{
    effect_event_stage::StageError,
    paged_actions::{
        PagedActionError,
        commands::authorization::tick::{
            AlliancePublication, NativeFactoryBuiltEvent, NativeFactoryDepreciationEvent,
            action_outcome::PreparedActionOutcome, collect_data::CollectDataPublication,
        },
    },
};
use crate::{
    CausedBy, GovernanceEvent, ModuleEvent, ModuleRuntimeChargeEvent, World, WorldEvent,
    WorldEventBody,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, OwnedTickEvent, TickEventMeta,
};

#[path = "capability_authorization_economic_events.rs"]
mod economic_events;
#[path = "capability_authorization_gameplay_events.rs"]
mod gameplay_events;
#[path = "capability_authorization_recipe_events.rs"]
mod recipe_events;
#[path = "capability_authorization_tick_authority_events.rs"]
mod tick_authority_events;

#[path = "capability_authorization_module_event_domain.rs"]
mod event_domain;
use event_domain::{Domain, organization_close_predecessor};
fn fatal<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    fallback: PagedActionError,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if let Some((error, fee)) = io.take_owned_failure() {
        return StageError::PaidWorld { error, _fee: fee }.into();
    }
    if let Some(error) = io.take_failure() {
        return error.into();
    }
    fallback
}

fn invalid<R, W, C>(
    io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    reason: &'static str,
) -> PagedActionError
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let failed = io.with_control::<()>(|_, _, _, _| Err(ControlPageError::Invalid(reason)));
    let _ = io.record(failed);
    fatal(io, PagedActionError::Invalid(reason))
}

pub(in crate::world) enum MaterialTransferEventKind {
    Result,
    Reroute,
    Availability,
    Registration,
    Profile,
    Review,
    Market,
}

impl TrustedCommandStage<'_> {
    fn latest_journal_event(&self) -> Option<&WorldEvent> {
        self.events
            .last()
            .or_else(|| self.base.journal.events.last())
    }

    // dark: #8600
    pub(in crate::world) fn organization_activity_close_anchor<R, W, C>(
        &self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&WorldEvent>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(4, 0)?;
        if !matches!(self.control, CommandControl::Indexed(actual)
            if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend))
            || !self
                .indexed_allocations
                .as_ref()
                .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
            || (!self.events.is_empty()
                && !self
                    .indexed_event_fee
                    .as_ref()
                    .is_some_and(|fee| fee.uses_budget(ctx.memory_budget())))
        {
            return Err(PagedActionError::Invalid(
                "organization activity close journal pool",
            ));
        }
        Ok(self.latest_journal_event())
    }

    pub(in crate::world) fn module_event_metadata(&self) -> TickEventMeta<'static> {
        let (id, _, _) = World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        TickEventMeta {
            id,
            time: self.now,
            caused_by: None,
        }
    }

    pub(in crate::world) fn append_indexed_module_event<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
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
            Domain::Ordinary,
            |_, _| Ok(()),
            |stage, body| match body {
                WorldEventBody::PolicyDecisionRecorded(_)
                | WorldEventBody::ModuleStateUpdated(_)
                | WorldEventBody::ModuleEmitted(_)
                | WorldEventBody::EffectQueued(_) => {
                    stage.apply_event_effects(body).map_err(Into::into)
                }
                WorldEventBody::ModuleCallFailed(_) => Ok(()),
                _ => Err(PagedActionError::Invalid("ordinary module event body")),
            },
        )
    }

    /// Consume a fee event only through its prepared latest-stock reducer.
    pub(super) fn append_indexed_module_charge_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        apply: impl FnOnce(&mut Self, &ModuleRuntimeChargeEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::Charge,
            |_, _| Ok(()),
            |stage, body| {
                let WorldEventBody::ModuleRuntimeCharged(charge) = body else {
                    return Err(PagedActionError::Invalid(
                        "ordinary module charge event body",
                    ));
                };
                apply(stage, charge)
            },
        )
    }

    pub(super) fn append_indexed_module_instance_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::ModuleInstance(action_id),
            precheck,
            apply,
        )
    }

    pub(super) fn append_indexed_rule_event<R, W, C>(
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
            Domain::Rule(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(super) fn append_indexed_action_override<R, W, C>(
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
            Domain::ActionOverride(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_governed_module_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        apply: impl FnOnce(&mut Self, &ModuleEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::GovernedRegistry,
            |_, _| Ok(()),
            |stage, body| {
                let WorldEventBody::ModuleEvent(event) = body else {
                    return Err(PagedActionError::Invalid("governed module event body"));
                };
                apply(stage, event)
            },
        )
    }

    pub(in crate::world) fn append_indexed_meta_progress<R, W, C>(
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
            Domain::MetaProgress(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn append_indexed_governed_proposal_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        install: impl FnOnce() -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::GovernedProposal,
            |_, _| Ok(()),
            |_, _| install(),
        )
    }

    pub(in crate::world) fn append_indexed_governed_manifest_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        install: impl FnOnce(&oasis7_world_state::manifest::Manifest) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_owned_module_event(
            io,
            event,
            Domain::GovernedManifest,
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::ManifestUpdated(update) = body else {
                    return Err(PagedActionError::Invalid("governed manifest event body"));
                };
                install(&update.manifest)
            },
        )
    }

    pub(in crate::world) fn append_indexed_product_validation<R, W, C>(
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
            Domain::ProductValidation(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    pub(in crate::world) fn indexed_product_event_era(&self, event_id: u64) -> Option<u64> {
        self.events
            .last()
            .filter(|event| {
                event.id == event_id
                    && matches!(
                        event.body,
                        WorldEventBody::Domain(crate::DomainEvent::ProductValidated { .. })
                    )
            })
            .map(|_| {
                World::product_validation_event_era_at_tail(
                    event_id,
                    self.next_event_id,
                    self.next_event_id_era,
                )
            })
    }

    pub(in crate::world) fn append_indexed_action_outcome_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        outcome: PreparedActionOutcome<'_>,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let (action_id, event) = outcome.into_parts();
        self.append_owned_module_event(
            io,
            event,
            Domain::ActionOutcome(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary action outcome body"));
                };
                apply(body)
            },
        )
    }

    pub(in crate::world) fn append_indexed_actor_action_using<R, W, C>(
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
            Domain::ActorAction(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary actor action body"));
                };
                apply(body)
            },
        )
    }

    pub(in crate::world) fn append_indexed_factory_service_using<R, W, C>(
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
            Domain::FactoryService(action_id),
            |_, _| Ok(()),
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary Factory service body"));
                };
                apply(body)
            },
        )
    }

    pub(in crate::world) fn append_indexed_factory_build_using<R, W, C>(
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
            Domain::FactoryBuild(action_id),
            |stage, event| match (&stocks, &event.body) {
                (Some(stocks), _) => stocks.qualify(stage, io, action_id, event),
                (
                    None,
                    WorldEventBody::Domain(crate::DomainEvent::FactoryBuildStarted {
                        construction_power_obligation: None,
                        ..
                    }),
                ) => Ok(()),
                _ => Err(PagedActionError::Invalid(
                    "ordinary Factory build requires its stock predecessor",
                )),
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("ordinary Factory build body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    pub(in crate::world) fn append_indexed_material_transfer_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        kind: MaterialTransferEventKind,
        stocks: Option<PreparedNativeActorStocks>,
        apply: impl FnOnce(&crate::DomainEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        // Independently fund the family tag, original identifier and optional
        // nonzero reroute checks before the shared append examines the body.
        let gate = io.with_control(|_, _, _, ctx| ctx.charge_work(3, 0));
        if io.record(gate).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("material transfer event work"),
            ));
        }
        let domain = match kind {
            MaterialTransferEventKind::Result => Domain::MaterialTransferResult(action_id),
            MaterialTransferEventKind::Registration => Domain::RouteRegistration(action_id),
            MaterialTransferEventKind::Review => Domain::Review(action_id),
            MaterialTransferEventKind::Market => Domain::Market(action_id),
            MaterialTransferEventKind::Profile => Domain::ProfileGovernance(action_id),
            MaterialTransferEventKind::Availability => Domain::RouteAvailability(action_id),
            MaterialTransferEventKind::Reroute => Domain::MaterialTransferReroute(action_id),
        };
        let id = self.append_owned_module_event(
            io,
            event,
            domain,
            |stage, event| {
                if let Some(stocks) = &stocks {
                    stocks.qualify(stage, io, action_id, event)?;
                }
                Ok(())
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("material transfer domain body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    pub(in crate::world) fn append_indexed_collect_data_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: CollectDataPublication,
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
                PagedActionError::Invalid("Data collection event work"),
            ));
        }
        let (action_id, event, stocks) = original.into_stage_input();
        let id = self.append_owned_module_event(
            io,
            event,
            Domain::CollectData(action_id),
            |stage, event| match (&stocks, &event.body) {
                (
                    Some(stocks),
                    WorldEventBody::Domain(
                        crate::DomainEvent::DataCollected { .. }
                        | crate::DomainEvent::DataCollectedAuthenticated { .. },
                    ),
                ) => stocks.qualify(stage, io, action_id, event),
                (None, WorldEventBody::Domain(crate::DomainEvent::ActionRejected { .. })) => Ok(()),
                _ => Err(PagedActionError::Invalid("Data collection stock outcome")),
            },
            |_, body| {
                let WorldEventBody::Domain(body) = body else {
                    return Err(PagedActionError::Invalid("Data collection domain body"));
                };
                apply(body)
            },
        )?;
        if let Some(stocks) = stocks {
            stocks.install(self);
        }
        Ok(id)
    }

    fn append_owned_module_event<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        domain: Domain,
        precheck: impl FnOnce(&Self, &WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let gate = io.with_control(|_, _, _, ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, 0)
        });
        if io.record(gate).is_err() {
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event control unavailable"),
            ));
        }
        if !matches!(self.control, CommandControl::Indexed(actual)
            if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend))
        {
            return Err(invalid(io, "ordinary module event Stage control mismatch"));
        }
        let same_pool = io.with_io(|_, _, _, ctx| {
            event.uses_budget(ctx.memory_budget())
                && self
                    .indexed_allocations
                    .as_ref()
                    .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        });
        if !same_pool {
            return Err(invalid(io, "ordinary module event memory pool mismatch"));
        }
        let (expected_id, next_event_id, next_event_id_era) =
            World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        let value = event.value();
        if value.id != expected_id || value.time != self.now || !domain.has_cause(value) {
            return Err(invalid(io, "ordinary module event metadata mismatch"));
        }
        if !domain.accepts(&value.body) {
            return Err(invalid(io, "ordinary module event domain mismatch"));
        }
        if let Err(error) = precheck(self, value) {
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid("private module event precheck"))
            });
            return Err(fatal(io, error));
        }
        if let Err(error) = self.ensure_indexed_event_capacity(1) {
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid("ordinary module event capacity"))
            });
            return Err(fatal(io, error.into()));
        }
        if let Err(error) = apply(self, &value.body) {
            // Keep an existing paid cause while poisoning both actual owners.
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid(
                    "ordinary module event installation",
                ))
            });
            return Err(fatal(io, error));
        }
        let Some(aggregate) = self.indexed_allocations.as_mut() else {
            return Err(invalid(io, "ordinary module event aggregate fee"));
        };
        if let Err(error) = event.append_into(&mut self.events, aggregate) {
            let failed = io.with_control::<()>(|_, _, _, _| Err(error));
            let _ = io.record(failed);
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event append"),
            ));
        }

        self.next_event_id = next_event_id;
        self.next_event_id_era = next_event_id_era;
        Ok(expected_id)
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "capability_authorization_module_event_tests.rs"]
mod tests;

// dark: #8600
#[path = "capability_authorization_factory_append.rs"]
mod factory_append;
#[path = "capability_authorization_token_event.rs"]
mod token_event;
