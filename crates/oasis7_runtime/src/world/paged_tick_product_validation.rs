//! Native product validation preparation and its latest singleton summary.
use super::{
    FrontData, PublishedActionResult, TickFrame,
    agents::{PreparedAgentMailbox, PreparedBuildActor},
    rule_settlement::{RuleActionOrigin, SettledRuleAction},
};
use crate::world::{
    event_processing::{ProductReject, ProductResult},
    paged_actions::PagedActionError,
    paid_diagnostic,
};
use crate::{Action, ActionEnvelope, CausedBy, DomainEvent, RejectReason, WorldState};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryBudget, ReservedValue};
use oasis7_world_state::{
    control_page_cbor::{
        ControlPageContext, DomainEventParts, OwnedTickDomainEvent, RejectReasonParts,
        TickEventMeta, TickTextList,
    },
    state::LastProductValidationState,
    world::governance_meta_publication::ProductValidationFacts,
};

const CAPACITY: &str = "tick product validation capacity or source pool";
type Result<T> = std::result::Result<T, PagedActionError>;

#[path = "paged_tick_validation_call.rs"]
mod call;
#[path = "paged_tick_validation_delivery.rs"]
mod delivery;
#[path = "paged_tick_validation_history.rs"]
mod history;
pub(in crate::world) use delivery::RecipeValidationEvent;

pub(super) struct ProductRows<'a> {
    pub(super) history: oasis7_world_state::state::TickValidationHistory,
    pub(super) cursor: crate::ProductValidationDeliveryCursor,
    nodes: [Option<oasis7_proto::memory_budget::MemoryReservation>; 2],
    delivered: std::collections::BTreeSet<(crate::ActionId, u32)>,
    delivery_nodes: Option<oasis7_proto::memory_budget::MemoryReservation>,
    base: &'a Option<LastProductValidationState>,
    latest: Option<ReservedValue<LastProductValidationState>>,
    pool: MemoryBudget,
}

impl<'a> ProductRows<'a> {
    pub(super) fn new(base: &'a WorldState, pool: &MemoryBudget) -> Self {
        Self {
            history: Default::default(),
            cursor: base.product_validation_delivery_cursor.clone(),
            nodes: [None, None],
            delivered: Default::default(),
            delivery_nodes: None,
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

pub(super) struct ProductValidationRejection<'a> {
    front: &'a FrontData,
    reason: &'a RejectReason,
}

impl ProductValidationRejection<'_> {
    pub(super) fn reason_for(&self, front: &FrontData) -> Option<&RejectReason> {
        std::ptr::eq(self.front, front).then_some(self.reason)
    }
}

struct PreparedProductWrites {
    summary: ReservedValue<LastProductValidationState>,
    activity: PreparedBuildActor,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    #[cfg(all(test, feature = "test_tier_full"))]
    pub(super) fn contribute_product_validation(
        &mut self,
        front: &FrontData,
        maximum: usize,
        admit: impl FnOnce(&OwnedTickDomainEvent, &mut ControlPageContext<'_, C>) -> Result<bool>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid("tick product original pool"));
            }
            Ok(())
        })?;
        let Some((event, writes)) = self.prepare_product_result(&front.original, maximum)? else {
            return Ok(None);
        };
        let accepted = self.contribute(|ctx| {
            let mailbox = writes
                .as_ref()
                .map(|_| self.prepare_product_mailbox(event.value(), maximum, ctx))
                .transpose()?;
            Ok(admit(&event, ctx)?.then_some(mailbox))
        })?;
        let Some(mailbox) = accepted else {
            return Ok(None);
        };
        if let Some((writes, mailbox)) = writes.zip(mailbox) {
            self.install_product_result(writes, mailbox);
        }
        Ok(Some(event))
    }

    fn prepare_product_result(
        &self,
        envelope: &ActionEnvelope,
        maximum: usize,
    ) -> Result<Option<(OwnedTickDomainEvent, Option<PreparedProductWrites>)>> {
        let now = self.clock.time();
        self.contribute(|ctx| {
            self.products.qualify(ctx)?;
            ctx.charge_work(1, std::mem::size_of::<crate::ActionEnvelope>() as u64)?;
            let Action::ValidateProduct {
                requester_agent_id,
                module_id,
                stack,
                decision,
            } = &envelope.action
            else {
                return Ok(None);
            };
            let request = ProductResult {
                action_id: envelope.id,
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
                Some(PreparedProductWrites { summary, activity })
            } else {
                debug_assert!(matches!(event.value(), DomainEvent::ActionRejected { .. }));
                None
            };
            Ok(Some((event, writes)))
        })
    }

    fn prepare_product_mailbox(
        &self,
        body: &DomainEvent,
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<PreparedAgentMailbox> {
        let recipient = body
            .agent_id()
            .ok_or(PagedActionError::Invalid("tick product recipient"))?;
        self.agents
            .prepare_mailbox_data(recipient, body, maximum, ctx)?
            .ok_or(PagedActionError::Invalid("tick product recipient missing"))
    }

    fn install_product_result(
        &mut self,
        writes: PreparedProductWrites,
        mailbox: PreparedAgentMailbox,
    ) {
        writes.activity.apply(&mut self.agents);
        self.products.latest = Some(writes.summary);
        mailbox.apply(&mut self.agents);
    }

    // dark: #8600
    pub(super) fn publish_product_validation<'front>(
        &mut self,
        front: &'front FrontData,
        settled: SettledRuleAction<'front>,
        maximum: usize,
    ) -> Result<Option<(PublishedActionResult, RuleActionOrigin<'front>)>> {
        let selected = self.admitted_rule_action(front, &settled)?;
        let Some((body, writes)) = self.prepare_product_result(selected, maximum)? else {
            return Ok(None);
        };
        let origin = settled.into_origin();
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        self.ensure_tick_journal_stage()?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("admitted ProductValidated Stage")
            .private_event_count();
        let Some(writes) = writes else {
            let DomainEvent::ActionRejected { action_id, reason } = body.value() else {
                return self
                    .contribute(|_| Err(PagedActionError::Invalid("native product refusal")));
            };
            if *action_id != front.original.id {
                return self.contribute(|_| {
                    Err(PagedActionError::Invalid("native product refusal action"))
                });
            }
            let refusal = ProductValidationRejection { front, reason };
            let outcome = self.prepare_product_rejected(front, &refusal, maximum)?;
            drop(body);
            let id = self.publish_action_outcome(front, outcome, maximum)?;
            return Ok(Some((PublishedActionResult { id, index }, origin)));
        };
        // The original Accepted may already have delivered to this requester.
        let mailbox =
            self.contribute(|ctx| self.prepare_product_mailbox(body.value(), maximum, ctx))?;
        let control = self.control;
        let stage = self
            .commands
            .stage
            .as_mut()
            .expect("admitted ProductValidated Stage");
        let cause = CausedBy::Action(front.original.id);
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(
                    TickEventMeta {
                        caused_by: Some(&cause),
                        ..stage.module_event_metadata()
                    },
                    body,
                    maximum,
                )
                .map_err(PagedActionError::from)
            })
        })?;
        let id = stage.append_indexed_product_validation(control, front.original.id, event)?;
        self.contribute(|ctx| {
            ctx.charge_work(2, (3 * std::mem::size_of::<u64>()) as u64)?;
            self.commands
                .stage
                .as_ref()
                .and_then(|stage| stage.indexed_product_event_era(id))
                .map(|_| ())
                .ok_or(PagedActionError::Invalid("tick ProductValidated event era"))
        })?;
        self.install_product_result(writes, mailbox);
        Ok(Some((PublishedActionResult { id, index }, origin)))
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_product_validation_tests.rs"]
mod tests;
