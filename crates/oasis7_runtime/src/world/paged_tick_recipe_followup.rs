//! Prepare the production event while the original factory row is still
//! available. The selected Rule result can name a different factory.
use super::*;
use crate::{Action, FactoryProductionStatus, World};
use oasis7_world_state::control_page_cbor::DomainEventParts;

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    // Capture the original factory before the selected action can start
    // a job. A start leaves the previous blocker history intact.
    pub(in super::super) fn production_context(
        &self,
        front: &FrontData,
    ) -> Result<Option<(u16, FactoryProductionStatus)>> {
        let id = match &front.original.action {
            Action::ScheduleRecipe { factory_id, .. }
            | Action::ScheduleRecipeWithModule { factory_id, .. } => factory_id,
            _ => return Ok(None),
        };
        self.contribute(|ctx| {
            ctx.charge_work(2, size_of::<ActionEnvelope>() as u64)?;
            if !front.original.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            Ok(self
                .factories
                .read(id, ctx)?
                .map(|row| (row.active_jobs(), row.production_status())))
        })
    }

    #[cfg(test)]
    pub(in super::super) fn prepare_production_followup(
        &self,
        front: &FrontData,
        outcome: &OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let Some(before) = self.production_context(front)? else {
            return Ok(None);
        };
        self.contribute(|ctx| {
            if !outcome.uses_budget(ctx.memory_budget()) {
                return Err(invalid());
            }
            self.derive_production(front, outcome.value(), before, maximum, ctx)
        })
    }

    pub(in super::super) fn production_for_result(
        &self,
        front: &FrontData,
        result: &PublishedActionResult,
        before: (u16, FactoryProductionStatus),
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        let stage = self.commands.stage.as_ref().ok_or_else(invalid)?;
        stage.with_private_tick_event(self.control, result.index, |event, ctx| {
            if event.id != result.id || event.caused_by != Some(CausedBy::Action(front.original.id))
            {
                return Err(invalid());
            }
            let crate::WorldEventBody::Domain(body) = &event.body else {
                return Ok(None);
            };
            self.derive_production(front, body, before, maximum, ctx)
        })
    }

    fn derive_production(
        &self,
        front: &FrontData,
        outcome: &DomainEvent,
        (active_jobs, status): (u16, FactoryProductionStatus),
        maximum: usize,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        ctx.qualify_owned_control_allocations()?;
        ctx.charge_work(
            3,
            (size_of::<ActionEnvelope>() + size_of::<DomainEvent>()) as u64,
        )?;
        if !front.original.uses_budget(ctx.memory_budget()) {
            return Err(invalid());
        }
        let (requester, original_factory, original_recipe) = match &front.original.action {
            Action::ScheduleRecipe {
                requester_agent_id,
                factory_id,
                recipe_id,
                ..
            }
            | Action::ScheduleRecipeWithModule {
                requester_agent_id,
                factory_id,
                recipe_id,
                ..
            } => (requester_agent_id, factory_id, recipe_id),
            _ => return Ok(None),
        };
        match outcome {
            DomainEvent::ActionRejected { action_id, reason } => {
                if *action_id != front.original.id {
                    return Err(invalid());
                }
                if active_jobs > 0 {
                    return Ok(None);
                }
                let _scratch = reserve_classification(reason, maximum, ctx)?;
                let Some((kind, detail)) = World::classify_factory_production_block(reason) else {
                    return Ok(None);
                };
                Ok(Some(ctx.construct_tick_domain_event_body(
                    DomainEventParts::FactoryProductionBlocked {
                        action_id: *action_id,
                        requester_agent_id: requester,
                        factory_id: original_factory,
                        recipe_id: original_recipe,
                        blocker_kind: &kind,
                        blocker_detail: &detail,
                    },
                    maximum,
                )?))
            }
            DomainEvent::RecipeStarted {
                job_id,
                factory_id,
                recipe_id,
                ..
            } => {
                if *job_id != front.original.id {
                    return Err(invalid());
                }
                if !matches!(
                    status,
                    FactoryProductionStatus::Blocked | FactoryProductionStatus::Paused
                ) {
                    return Ok(None);
                }
                let factory = self
                    .factories
                    .read(original_factory, ctx)?
                    .ok_or_else(invalid)?;
                let (blocked_at, kind, detail) = factory.blocker_history();
                Ok(Some(ctx.construct_tick_domain_event_body(
                    DomainEventParts::FactoryProductionResumed {
                        job_id: *job_id,
                        requester_agent_id: requester,
                        factory_id,
                        recipe_id,
                        previous_blocked_at: &blocked_at,
                        previous_blocker_kind: kind,
                        previous_blocker_detail: detail,
                    },
                    maximum,
                )?))
            }
            _ => Ok(None),
        }
    }
}

// Bound the Hot classifier's simultaneous joined notes and ASCII-lowercase
// copy. The fixed allowance covers the material prefix, format growth on
// short inputs, and the fixed kind and electricity labels.
fn reserve_classification<C: FnMut() -> bool>(
    reason: &RejectReason,
    maximum: usize,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<MemoryReservation> {
    let length = match reason {
        RejectReason::RuleDenied { notes } => {
            let mut count = notes
                .len()
                .saturating_sub(1)
                .checked_mul(3)
                .ok_or_else(invalid)?;
            for note in notes {
                ctx.charge_work(1, size_of::<String>() as u64)?;
                count = count.checked_add(note.len()).ok_or_else(invalid)?;
            }
            count
        }
        RejectReason::InsufficientMaterial { material_kind, .. } => material_kind.len(),
        RejectReason::InsufficientResources { deficits } => {
            ctx.charge_work(
                1 + deficits.len() as u64,
                (deficits.len() * size_of::<(oasis7_agent_api::world_action::ResourceKind, i64)>())
                    as u64,
            )?;
            0
        }
        _ => 0,
    };
    let bytes = length
        .checked_mul(2)
        .and_then(|n| n.checked_add(128))
        .filter(|&n| n <= maximum)
        .ok_or_else(invalid)?;
    ctx.charge_work(12, (bytes as u64).checked_mul(8).ok_or_else(invalid)?)?;
    Ok(ctx.memory_budget().reserve(bytes, MemoryClass::Ordinary)?)
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Run after the result's PostEvent. Keep the original result index for
    /// PostAction, even if the result's event handlers appended more entries.
    pub(in super::super) fn publish_production_event(
        &mut self,
        front: &FrontData,
        body: OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<usize> {
        let now = self.clock.time();
        let (fields, actor, activity, materials, progress) = self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(4, size_of::<DomainEvent>() as u64)?;
            if !body.uses_budget(ctx.memory_budget())
                || !front.original.uses_budget(ctx.memory_budget())
            {
                return Err(invalid());
            }
            let event = body.value();
            let (requester, blocked) = match event {
                DomainEvent::FactoryProductionBlocked {
                    action_id,
                    requester_agent_id,
                    factory_id,
                    ..
                } if *action_id == front.original.id => {
                    (requester_agent_id, Some(factory_id.as_str()))
                }
                DomainEvent::FactoryProductionResumed {
                    job_id,
                    requester_agent_id,
                    ..
                } if *job_id == front.original.id => (requester_agent_id, None),
                _ => return Err(invalid()),
            };
            let fields = self
                .factories
                .prepare_production_fields(event, now, maximum, ctx)?;
            let actor = if self.agents.build_actor_exists(requester, ctx)? {
                Some(self.agents.prepare_build_actor(requester, None, now, ctx)?)
            } else {
                None
            };
            let activity = if blocked.is_some() && actor.is_some() {
                Some(
                    self.factories
                        .recipes
                        .prepare_blocked_activity(event, now, maximum, ctx)?,
                )
            } else {
                None
            };
            let materials = self.materials.prepare_ledger_writes(
                &MaterialLedgerId::World,
                std::iter::empty,
                false,
                maximum,
                ctx,
            )?;
            let progress = if let Some(id) = blocked {
                let policy = self.latest_gameplay_policy(ctx)?;
                let governed = policy.electricity_tax_bps > 0 || policy.data_tax_bps > 0;
                self.factories
                    .prepare_industry_progress(Some((id, false)), governed, now, ctx)?
            } else {
                None
            };
            Ok((fields, actor, activity, materials, progress))
        })?;
        let control = self.control;
        let stage = self.commands.stage.as_mut().ok_or_else(invalid)?;
        let index = stage.private_event_count();
        let cause = CausedBy::Action(front.original.id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..stage.module_event_metadata()
        };
        let event = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.wrap_tick_domain_event(meta, body, maximum)
                    .map_err(PagedActionError::from)
            })
        })?;
        let agents = &mut self.agents;
        stage.append_indexed_production_using(control, front.original.id, event, |body| {
            control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| agents.route_mailbox_data(body, maximum, ctx))
            })
        })?;
        fields.apply(&mut self.factories.service);
        if let Some(actor) = actor {
            actor.apply(agents);
        }
        if let Some(activity) = activity {
            activity.apply(&mut self.factories.recipes);
        }
        materials.apply(&mut self.materials);
        self.factories.apply_industry_stage(progress);
        Ok(index)
    }
}
