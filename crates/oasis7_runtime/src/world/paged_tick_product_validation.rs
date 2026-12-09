//! Native product validation preparation and its latest singleton summary.
use super::{
    FrontData, TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
};
use crate::world::{
    event_processing::{ProductReject, ProductResult},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{Action, DomainEvent, WorldState};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts, TickTextList,
    },
    state::LastProductValidationState,
    world::governance_meta_publication::ProductValidationFacts,
};

const CAPACITY: &str = "tick product validation capacity or source pool";
type Result<T> = std::result::Result<T, PagedActionError>;

pub(super) struct ProductRows<'a> {
    base: &'a Option<LastProductValidationState>,
    latest: Option<ReservedValue<LastProductValidationState>>,
    pool: MemoryBudget,
}

impl<'a> ProductRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            base: &base.latest_product_validation,
            latest: None,
            pool: pool.clone(),
        }
    }

    fn qualify<C: FnMut() -> bool>(&self, ctx: &mut ControlPageContext<'_, C>) -> Result<()> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(1, 0)?;
        if !self.pool.same_pool(ctx.memory_budget())
            || self
                .latest
                .as_ref()
                .is_some_and(|value| !value.uses_budget(ctx.memory_budget()))
        {
            return Err(PagedActionError::Invalid(CAPACITY));
        }
        Ok(())
    }

    pub(super) fn latest<'row, C: FnMut() -> bool>(
        &'row self,
        base: &WorldState,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<&'row LastProductValidationState>> {
        self.qualify(ctx)?;
        if !std::ptr::eq(self.base, &base.latest_product_validation) {
            return Err(PagedActionError::Invalid("tick product summary source"));
        }
        Ok(self.latest.as_deref().or(self.base.as_ref()))
    }

    fn prepare<C: FnMut() -> bool>(
        &self,
        facts: ProductValidationFacts<'_>,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ReservedValue<LastProductValidationState>> {
        self.qualify(ctx)?;
        if self.latest.is_some() {
            ctx.charge_work(1, std::mem::size_of::<LastProductValidationState>() as u64)?;
        }
        Ok(ctx.construct_tick_product_validation_summary(facts, maximum)?)
    }
}

fn prepare_event<C: FnMut() -> bool>(
    request: ProductResult<'_>,
    requester_exists: bool,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    let Some(reject) = request.reject(requester_exists, |bytes| {
        ctx.charge_work(1, bytes as u64)
            .map_err(PagedActionError::from)
    })?
    else {
        return Ok(ctx.construct_tick_domain_event_body(
            DomainEventParts::ProductValidated {
                requester_agent_id: request.requester,
                module_id: request.module_id,
                stack: request.stack,
                stack_limit: request.decision.stack_limit,
                tradable: request.decision.tradable,
                quality_levels: TickTextList::Strings(&request.decision.quality_levels),
                notes: TickTextList::Strings(&request.decision.notes),
            },
            maximum,
        )?);
    };

    match reject {
        ProductReject::MissingRequester => reject_event(
            request.action_id,
            RejectReasonParts::AgentNotFound {
                agent_id: request.requester,
            },
            maximum,
            ctx,
        ),
        ProductReject::Fixed(note) => reject_event(
            request.action_id,
            RejectReasonParts::RuleDenied {
                notes: TickTextList::Texts(&[note]),
            },
            maximum,
            ctx,
        ),
        ProductReject::Notes(notes) => reject_event(
            request.action_id,
            RejectReasonParts::RuleDenied {
                notes: TickTextList::Strings(notes),
            },
            maximum,
            ctx,
        ),
        ProductReject::Diagnostic(note) => {
            let (text, fee) =
                paid_diagnostic::prepare(format_args!("{note}"), 0, maximum, CAPACITY, ctx)?;
            let result = reject_event(
                request.action_id,
                RejectReasonParts::RuleDenied {
                    notes: TickTextList::Texts(&[text.as_str()]),
                },
                maximum,
                ctx,
            );
            drop(text);
            drop(fee);
            result
        }
    }
}

fn reject_event<C: FnMut() -> bool>(
    action_id: crate::ActionId,
    reason: RejectReasonParts<'_>,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<OwnedTickDomainEvent> {
    Ok(ctx.construct_tick_domain_event_body(
        DomainEventParts::ActionRejected { action_id, reason },
        maximum,
    )?)
}

struct PreparedProductWrites {
    summary: ReservedValue<LastProductValidationState>,
    activity: PreparedBuildActor,
    mailbox: PreparedAgentMailbox,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Prepare the actual direct result and its singleton requester delivery.
    /// The accepting publisher receives this event, including its original
    /// action receipt metadata through the FIFO, and does not route it twice.
    pub(super) fn contribute_product_validation(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let now = self.clock.time();
        let prepared = self.contribute(|ctx| {
            self.products.qualify(ctx)?;
            ctx.charge_work(1, std::mem::size_of::<crate::ActionEnvelope>() as u64)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick product original pool"));
            }
            let Action::ValidateProduct {
                requester_agent_id,
                module_id,
                stack,
                decision,
            } = &front.original.action
            else {
                return Ok(None);
            };
            let request = ProductResult {
                action_id: front.original.id,
                requester: requester_agent_id,
                module_id,
                stack,
                decision,
            };
            let exists = self.agents.build_actor_exists(request.requester, ctx)?;
            let event = prepare_event(request, exists, maximum, ctx)?;
            let writes = if let Some(facts) = ProductValidationFacts::from_event(event.value()) {
                let summary = self.products.prepare(facts, maximum, ctx)?;
                let activity = self
                    .agents
                    .prepare_build_actor(facts.requester, None, now, ctx)?;
                let event_body = event.value();
                // ProductValidated is a singleton in the native default route.
                let Some(recipient) = event_body.agent_id() else {
                    return Err(PagedActionError::Invalid("tick product recipient"));
                };
                let mailbox = self
                    .agents
                    .prepare_mailbox_data(recipient, event_body, maximum, ctx)?
                    .ok_or(PagedActionError::Invalid("tick product recipient missing"))?;
                Some(PreparedProductWrites {
                    summary,
                    activity,
                    mailbox,
                })
            } else {
                debug_assert!(matches!(event.value(), DomainEvent::ActionRejected { .. }));
                None
            };
            Ok(admit(&event, ctx)?.then_some((event, writes)))
        })?;
        let Some((event, writes)) = prepared else {
            return Ok(None);
        };
        if let Some(writes) = writes {
            writes.activity.apply(&mut self.agents);
            self.products.latest = Some(writes.summary);
            writes.mailbox.apply(&mut self.agents);
        }
        Ok(Some(event))
    }
}

#[cfg(test)]
#[path = "paged_tick_product_validation_tests.rs"]
mod tests;
