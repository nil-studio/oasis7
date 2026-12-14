//! Output events are routed at their original era. A recovery may route
//! retained journal entries, but only new entries update the mailbox.
use super::super::{agents::pay_lookup, rule_frame::TickRulePrefix};
use super::*;
use crate::world::capability_authorization_command_stage::{
    RawCommandWorker,
    event_route::{EventRouteFailure, EventRouteRequest, run_event_route},
};
use oasis7_world_state::control_page_cbor::{
    OwnedTickEvent, ProductValidationDeliveryCursorParts, WorldEventBodyParts,
};

pub(in crate::world) struct RecipeValidationEvent(OwnedTickEvent);
impl RecipeValidationEvent {
    pub(in crate::world) fn into_owned(self) -> OwnedTickEvent {
        self.0
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn record_delivery(&mut self, id: u64, era: u64, maximum: usize) -> Result<()> {
        self.ensure_tick_journal_stage()?;
        let event = self.contribute(|ctx| {
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or(PagedActionError::Invalid(CAPACITY))?
                .module_event_metadata();
            let parts = ProductValidationDeliveryCursorParts {
                routed_through_event_id: id,
                event_id_era: era,
            };
            Ok(ctx.construct_tick_event_parts(
                meta,
                WorldEventBodyParts::ProductValidationDeliveryCursorUpdated(parts),
                maximum,
            )?)
        })?;
        self.commands
            .stage
            .as_mut()
            .expect("validation stage")
            .append_recipe_validation(self.control, RecipeValidationEvent(event), |_| Ok(()))?;
        self.products.cursor.advance_to(era, id);
        Ok(())
    }

    pub(in super::super) fn route_retained_validation(
        &mut self,
        index: usize,
        era: u64,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<(), EventRouteFailure> {
        let base = self.base;
        let source = self.contribute(|ctx| {
            ctx.charge_work(1, 0)?;
            let event = base
                .journal
                .events
                .get(index)
                .ok_or(PagedActionError::Invalid(CAPACITY))?;
            Ok(ctx.clone_tick_event_graph(event, maximum)?)
        })?;
        let id = source.value().id;
        if self.products.cursor.has_routed(era, id) {
            return Ok(());
        }
        let read = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            let rows = &base.state.module_states;
            pay_lookup(rows.len(), key, ctx)?;
            Ok(rows.get(key).map(Vec::as_slice))
        };
        let prefix = TickRulePrefix {
            treasury: &base.state.resources,
            read_reducer_state: &read,
        };
        let control = self.control;
        self.with_ordinary_module_stage(prefix, |stage, sources| {
            run_event_route(
                stage,
                control,
                &sources,
                EventRouteRequest {
                    source,
                    product_validation_event_id_era: Some(era),
                    maximum,
                },
                worker,
            )
        })?;
        self.record_delivery(id, era, maximum)?;
        Ok(())
    }

    pub(in super::super) fn publish_recipe_validation(
        &mut self,
        body: OwnedTickDomainEvent,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<(), EventRouteFailure> {
        self.ensure_tick_journal_stage()?;
        let history = match body.value() {
            DomainEvent::ProductValidationRecorded { .. }
            | DomainEvent::ProductValidationAttemptStarted { .. } => {
                Some(self.prepare_output_history(body.value(), maximum)?)
            }
            _ => None,
        };
        let now = self.clock.time();
        let (event, update, tracked) = self.contribute(|ctx| {
            if !body.uses_budget(ctx.memory_budget()) {
                return Err(PagedActionError::Invalid(CAPACITY));
            }
            let tracked = !matches!(body.value(), DomainEvent::ActionRejected { .. });
            let update = if let Some(facts) = ProductValidationFacts::from_event(body.value()) {
                let summary = self.products.prepare(facts, maximum, ctx)?;
                let activity = self
                    .agents
                    .prepare_build_actor(facts.requester, None, now, ctx)?;
                Some(PreparedProductWrites { summary, activity })
            } else {
                None
            };
            let meta = self
                .commands
                .stage
                .as_ref()
                .ok_or(PagedActionError::Invalid(CAPACITY))?
                .module_event_metadata();
            Ok((
                ctx.wrap_tick_domain_event(meta, body, maximum)?,
                update,
                tracked,
            ))
        })?;
        let stage = self.commands.stage.as_mut().expect("validation stage");
        let index = stage.private_event_count();
        let control = self.control;
        let agents = &mut self.agents;
        let (id, era) =
            stage.append_recipe_validation(control, RecipeValidationEvent(event), |body| {
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
                })
            })?;
        if let Some(write) = history {
            self.install_output_history(write);
        }
        if let Some(write) = update {
            write.activity.apply(&mut self.agents);
            self.products.latest = Some(write.summary);
        }
        if tracked && self.products.cursor.has_routed(era, id) {
            return Ok(());
        }
        let base = self.base;
        let read = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            let rows = &base.state.module_states;
            pay_lookup(rows.len(), key, ctx)?;
            Ok(rows.get(key).map(Vec::as_slice))
        };
        self.run_private_post_event(
            index,
            tracked.then_some(era),
            TickRulePrefix {
                treasury: &base.state.resources,
                read_reducer_state: &read,
            },
            worker,
            maximum,
        )?;
        if tracked {
            self.record_delivery(id, era, maximum)?;
        }
        Ok(())
    }
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // Retained recovery scans the immutable parent journal. Remember successful
    // private deliveries by output identity only after PostEvent and cursor.
    pub(super) fn mark_output_delivered(
        &mut self,
        id: crate::ActionId,
        index: usize,
    ) -> Result<()> {
        use super::super::build_factory::MapGrowth;
        let count = self.products.delivered.len();
        let growth = self.contribute(|ctx| {
            ctx.charge_work(
                24 * (count.max(1).ilog2() as u64 + 1),
                384 * (count.max(1).ilog2() as u64 + 1),
            )?;
            MapGrowth::prepare::<(crate::ActionId, u32), (), _>(
                count
                    .checked_add(1)
                    .ok_or(PagedActionError::Invalid(CAPACITY))?,
                self.products.delivery_nodes.as_ref(),
                ctx,
            )
        })?;
        growth.apply(&mut self.products.delivery_nodes);
        self.products.delivered.insert((id, index as u32));
        Ok(())
    }

    /// Resume accepted decisions only. The uncommitted-attempt branch must
    /// record a rejection instead of re-entering the module.
    pub(in super::super) fn resume_accepted_output(
        &mut self,
        due: &super::super::recipe_due::DueRecipe,
        index: usize,
        worker: &mut RawCommandWorker<'_>,
        maximum: usize,
    ) -> std::result::Result<bool, EventRouteFailure> {
        use super::super::recipe_due::Validation;
        let Validation::Resume(receipt, recovery) =
            self.recipe_validation(due, index, &self.products.cursor, maximum)?
        else {
            return Ok(false);
        };
        let missing = if recovery.delivered {
            None
        } else {
            Some(self.contribute(|ctx| {
                let decision = &receipt.decision;
                Ok(ctx.construct_tick_domain_event_body(
                    DomainEventParts::ProductValidated {
                        requester_agent_id: &receipt.requester_agent_id,
                        module_id: &receipt.module_id,
                        stack: &receipt.stack,
                        stack_limit: decision.stack_limit,
                        tradable: decision.tradable,
                        quality_levels: TickTextList::Strings(&decision.quality_levels),
                        notes: TickTextList::Strings(&decision.notes),
                    },
                    maximum,
                )?)
            })?)
        };
        for (position, era) in recovery.routes.into_iter().flatten() {
            self.route_retained_validation(position, era, worker, maximum)?;
        }
        if let Some(delivery) = missing {
            self.publish_recipe_validation(delivery, worker, maximum)?;
            self.mark_output_delivered(due.job_id, index)?;
        }
        Ok(true)
    }
}
