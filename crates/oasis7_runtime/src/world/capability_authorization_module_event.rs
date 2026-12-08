//! Consume a paid module DATA event into the indexed command Stage.
//!
//! This is an event transfer seam, not module-call authority or a complete
//! tick/Factory commit. The enclosing caller still owns the call's acceptance
//! boundary.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage, World,
    WorldEventBody,
};
use crate::world::effect_event_stage::StageError;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::ValueNodeReader;
use oasis7_formal_protocol::incremental_value::ValueNodeWriter;
use oasis7_world_state::control_page_cbor::{ControlPageError, OwnedTickEvent};

fn latch<R, W, C>(io: &IndexedCommandControl<'_, '_, '_, R, W, C>, reason: &'static str)
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let result = io.with_control::<()>(|_, _, _, _| Err(ControlPageError::Invalid(reason)));
    let _ = io.record(result);
}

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

fn is_module_event(body: &WorldEventBody) -> bool {
    matches!(
        body,
        WorldEventBody::PolicyDecisionRecorded(_)
            | WorldEventBody::ModuleStateUpdated(_)
            | WorldEventBody::ModuleRuntimeCharged(_)
            | WorldEventBody::ModuleEmitted(_)
            | WorldEventBody::EffectQueued(_)
            | WorldEventBody::ModuleCallFailed(_)
    )
}

enum EventDomain {
    Module,
    GovernedModule,
    ModuleGovernance,
    Rule(u64),
    ActionOverride(u64),
    ActionOutcome(u64),
    CoreActor(u64),
    BodyUpdate(u64),
    ModuleInstance(u64),
    ManifestUpdate,
    FactoryDepreciation,
}
impl EventDomain {
    fn accepts(&self, event: &crate::WorldEvent) -> bool {
        match self {
            Self::ManifestUpdate => {
                event.caused_by.is_none()
                    && matches!(&event.body, WorldEventBody::ManifestUpdated(_))
            }
            Self::Module => event.caused_by.is_none() && is_module_event(&event.body),
            Self::GovernedModule => {
                event.caused_by.is_none()
                    && matches!(&event.body, WorldEventBody::ModuleEvent(_))
            }
            Self::ModuleGovernance => {
                event.caused_by.is_none()
                    && matches!(
                        &event.body,
                        WorldEventBody::Governance(
                            crate::GovernanceEvent::Proposed { .. }
                                | crate::GovernanceEvent::ShadowReport { .. }
                                | crate::GovernanceEvent::Approved { .. }
                                | crate::GovernanceEvent::Queued { .. }
                                | crate::GovernanceEvent::Applied { .. }
                        )
                    )
            }
            Self::Rule(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && matches!(&event.body, WorldEventBody::RuleDecisionRecorded(record)
                        if record.action_id == *action_id)
            }
            Self::ActionOverride(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && matches!(&event.body, WorldEventBody::ActionOverridden(record)
                        if record.action_id == *action_id)
            }
            Self::ActionOutcome(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && match &event.body {
                        WorldEventBody::Domain(
                            crate::DomainEvent::ActionAccepted {
                                action_id: recorded,
                                ..
                            }
                            | crate::DomainEvent::ActionRejected {
                                action_id: recorded,
                                ..
                            },
                        ) => recorded == action_id,
                        _ => false,
                    }
            }
            Self::FactoryDepreciation => {
                event.caused_by.is_none()
                    && matches!(
                        &event.body,
                        WorldEventBody::Domain(crate::DomainEvent::FactoryDurabilityChanged { .. })
                    )
            }
            Self::ModuleInstance(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && matches!(
                        &event.body,
                        WorldEventBody::Domain(
                            crate::DomainEvent::ModuleInstalled { .. }
                                | crate::DomainEvent::ModuleUpgraded { .. }
                                | crate::DomainEvent::ModuleRollbackApplied { .. }
                        )
                    )
            }
            Self::BodyUpdate(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && matches!(
                        &event.body,
                        WorldEventBody::Domain(
                            crate::DomainEvent::BodyAttributesUpdated { .. }
                                | crate::DomainEvent::BodyAttributesRejected { .. }
                                | crate::DomainEvent::BodyInterfaceExpandRejected { .. }
                                | crate::DomainEvent::BodyInterfaceExpanded { .. }
                        )
                    )
            }
            Self::CoreActor(action_id) => {
                event.caused_by == Some(crate::CausedBy::Action(*action_id))
                    && match &event.body {
                        WorldEventBody::Domain(
                            crate::DomainEvent::AgentRegistered { .. }
                            | crate::DomainEvent::AgentMoved { .. },
                        ) => true,
                        WorldEventBody::Domain(crate::DomainEvent::ActionRejected {
                            action_id: recorded,
                            ..
                        }) => recorded == action_id,
                        _ => false,
                    }
            }
        }
    }
}

impl TrustedCommandStage<'_> {
    /// Private manifest DATA from the enclosing prepared governance group.
    /// This stores the original event; proposal admission belongs to its caller.
    pub(in crate::world) fn append_indexed_manifest_update_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::ManifestUpdate,
            precheck,
            |_, _| Ok(()),
        )
    }

    #[cfg(test)]
    pub(in crate::world) fn reserve_indexed_output_events_for_test(
        &mut self,
        output: &oasis7_wasm_abi::ModuleOutput,
    ) -> Result<(), crate::WorldError> {
        self.reserve_indexed_output_events(output)
    }

    #[cfg(test)]
    pub(in crate::world) fn indexed_resource_updates_for_test(
        &self,
    ) -> &std::collections::BTreeMap<oasis7_agent_api::world_action::ResourceKind, i64> {
        &self.resource_updates
    }

    #[cfg(test)]
    pub(in crate::world) fn indexed_events_for_test(&self) -> &[crate::WorldEvent] {
        &self.events
    }

    /// Borrow current allocator metadata for a DATA event. This does not
    /// advance the prefix or authorize publication.
    pub(in crate::world) fn current_event_metadata<'a>(
        &self,
        cause: Option<&'a crate::CausedBy>,
    ) -> oasis7_world_state::control_page_cbor::TickEventMeta<'a> {
        oasis7_world_state::control_page_cbor::TickEventMeta {
            id: self.next_event_id(),
            time: self.now,
            caused_by: cause,
        }
    }

    /// Consume one fully owned module DATA event into this exact indexed Stage.
    ///
    /// The backend identity check binds the consumer to the Stage's actual
    /// command control; `OwnedTickEvent` itself proves only that its fee uses
    /// the same memory pool. Its metadata must match this Stage's current event
    /// allocator and tick time, and the ordinary module suffix uses no cause.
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
        self.append_indexed_module_event_using(io, event, |stage, body| {
            if let Err(error) = stage.apply_event_effects(body, true) {
                if !io.has_failure() {
                    latch(io, "ordinary module event reducer failed");
                }
                return Err(fatal(io, PagedActionError::World(error)));
            }
            Ok(())
        })
    }

    /// Consume one original governed ModuleEvent after its corresponding
    /// sparse registry/artifact/schedule effects have been prepared. This is
    /// deliberately separate from the ordinary module-call suffix domain.
    pub(in crate::world) fn append_indexed_governed_module_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::GovernedModule,
            precheck,
            apply,
        )
    }

    /// Store only the five cause-free proposal transitions used by the
    /// governed module lifecycle. The full tick producer supplies the actual
    /// proposal fields and performs all authority/Rule checks.
    pub(in crate::world) fn append_indexed_module_governance_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::ModuleGovernance,
            precheck,
            apply,
        )
    }

    /// Consume the original action-caused Rule audit after the entire route.
    /// This appends history only; a Rule record has no gameplay field reducer.
    pub(in crate::world) fn append_indexed_rule_event<R, W, C>(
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
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::Rule(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    /// The original final Modify audit has no gameplay field reducer.
    pub(in crate::world) fn append_indexed_action_override<R, W, C>(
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
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::ActionOverride(action_id),
            |_, _| Ok(()),
            |_, _| Ok(()),
        )
    }

    /// Transfer a paid action-result event after the caller has prepared its
    /// original recipient routing. This is storage, not action admission.
    pub(in crate::world) fn append_indexed_action_outcome_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::ActionOutcome(action_id),
            precheck,
            apply,
        )
    }

    /// Store only the cause-free depreciation prologue event. The enclosing
    /// Frame supplies its real prepared field update and must publish the
    /// complete batch before routing any event to modules. This DATA storage
    /// boundary does not select factories or authorize a lifecycle action.
    pub(in crate::world) fn append_indexed_factory_depreciation_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::FactoryDepreciation,
            precheck,
            apply,
        )
    }

    /// One ownership/metadata/counter kernel. Only Stage children can provide
    /// a prepared field installation; this is not an external skip-effects flag.
    pub(super) fn append_indexed_module_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(io, event, EventDomain::Module, |_, _| Ok(()), apply)
    }

    /// Transfer only a qualified private core-actor candidate. This is DATA
    /// storage, not action admission or a skip-effects capability. The actual
    /// Frame must preflight all fields and mailbox work before calling it.
    /// The read-only precheck observes the real allocator before capacity
    /// admission; prepared installation must not partially mutate on error.
    pub(in crate::world) fn append_indexed_core_actor_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::CoreActor(action_id),
            precheck,
            apply,
        )
    }

    /// Store only an already qualified Body DATA event. The caller supplies
    /// original material, field and mailbox preparation; this boundary does
    /// not admit an action or select a body module.
    pub(in crate::world) fn append_indexed_body_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::BodyUpdate(action_id),
            precheck,
            apply,
        )
    }

    /// The enclosing Frame prepares the original fee, instance, materials,
    /// admission freeze and schedule before accepting this private candidate.
    /// This port only stores the three lifecycle domains with their exact
    /// action cause; it grants no action admission or partial Ready.
    pub(in crate::world) fn append_indexed_module_instance_event_using<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        action_id: u64,
        event: OwnedTickEvent,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        self.append_indexed_event_in_domain(
            io,
            event,
            EventDomain::ModuleInstance(action_id),
            precheck,
            apply,
        )
    }

    fn append_indexed_event_in_domain<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        event: OwnedTickEvent,
        domain: EventDomain,
        precheck: impl FnOnce(&Self, &crate::WorldEvent) -> Result<(), PagedActionError>,
        apply: impl FnOnce(&mut Self, &WorldEventBody) -> Result<(), PagedActionError>,
    ) -> Result<u64, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        // Re-enter the actual tx/context once at the boundary so an already
        // poisoned or cancelled control cannot accept a prebuilt DATA event.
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

        let same_control = match self.control {
            CommandControl::Indexed(actual) => {
                std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
            }
            CommandControl::Hot(_) => false,
        };
        if !same_control {
            latch(io, "ordinary module event Stage control mismatch");
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event Stage control mismatch"),
            ));
        }

        // Check both retained reservations against the actual context used by
        // this backend before the Stage or its event value can be mutated.
        let same_pool = io.with_io(|_, _, _, ctx| {
            event.uses_budget(ctx.memory_budget())
                && self
                    .indexed_allocations
                    .as_ref()
                    .is_some_and(|fee| fee.uses_budget(ctx.memory_budget()))
        });
        if !same_pool {
            latch(io, "ordinary module event memory pool mismatch");
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event memory pool mismatch"),
            ));
        }

        let value = event.value();
        let (expected_id, next_event_id, next_event_id_era) =
            World::preview_next_event_id(self.next_event_id, self.next_event_id_era);
        if value.id != expected_id || value.time != self.now || !domain.accepts(value) {
            latch(io, "ordinary module event metadata or domain mismatch");
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event metadata or domain mismatch"),
            ));
        }

        if let Err(error) = precheck(self, value) {
            // Keep the original paid cause while poisoning both actual owners.
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid("ordinary event precheck failed"))
            });
            return Err(fatal(io, error));
        }

        if self.ensure_indexed_event_capacity(1).is_err() {
            if !io.has_failure() {
                latch(io, "ordinary module event capacity admission failed");
            }
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event capacity admission failed"),
            ));
        }

        if let Err(error) = apply(self, &value.body) {
            // Make both latches sticky without recording a replacement marker
            // that could override the callback's already funded typed cause.
            let _ = io.with_control::<()>(|_, _, _, _| {
                Err(ControlPageError::Invalid(
                    "ordinary module event installation failed",
                ))
            });
            return Err(fatal(io, error));
        }

        let append_result = match self.indexed_allocations.as_mut() {
            Some(aggregate) => event.append_into(&mut self.events, aggregate),
            None => {
                latch(io, "ordinary module event aggregate fee missing");
                return Err(fatal(
                    io,
                    PagedActionError::Invalid("ordinary module event aggregate fee missing"),
                ));
            }
        };
        if let Err(error) = append_result {
            let result = io.with_control::<()>(|_, _, _, _| Err(error));
            let _ = io.record(result);
            return Err(fatal(
                io,
                PagedActionError::Invalid("ordinary module event append failed"),
            ));
        }

        self.next_event_id = next_event_id;
        self.next_event_id_era = next_event_id_era;
        Ok(expected_id)
    }
}

#[cfg(test)]
#[path = "capability_authorization_module_event_tests.rs"]
mod tests;

#[cfg(test)]
#[path = "capability_authorization_body_domain_tests.rs"]
mod body_domain_tests;

#[cfg(test)]
#[path = "capability_authorization_module_instance_domain_tests.rs"]
mod module_instance_domain_tests;
