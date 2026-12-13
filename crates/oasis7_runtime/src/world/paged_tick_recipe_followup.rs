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
    /// Called before installing a selected result, not for Rule or fee denials.
    // dark: #8600
    pub(in super::super) fn prepare_production_followup(
        &self,
        front: &FrontData,
        outcome: &OwnedTickDomainEvent,
        maximum: usize,
    ) -> Result<Option<OwnedTickDomainEvent>> {
        self.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(
                3,
                (size_of::<ActionEnvelope>() + size_of::<DomainEvent>()) as u64,
            )?;
            if !front.original.uses_budget(ctx.memory_budget())
                || !outcome.uses_budget(ctx.memory_budget())
            {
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
            let Some(factory) = self.factories.read(original_factory, ctx)? else {
                return Ok(None);
            };
            let body = match outcome.value() {
                DomainEvent::ActionRejected { action_id, reason } => {
                    if *action_id != front.original.id {
                        return Err(invalid());
                    }
                    if factory.active_jobs() > 0 {
                        return Ok(None);
                    }
                    let _scratch = reserve_classification(reason, maximum, ctx)?;
                    let Some((kind, detail)) = World::classify_factory_production_block(reason)
                    else {
                        return Ok(None);
                    };
                    return Ok(Some(ctx.construct_tick_domain_event_body(
                        DomainEventParts::FactoryProductionBlocked {
                            action_id: *action_id,
                            requester_agent_id: requester,
                            factory_id: original_factory,
                            recipe_id: original_recipe,
                            blocker_kind: &kind,
                            blocker_detail: &detail,
                        },
                        maximum,
                    )?));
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
                        factory.production_status(),
                        FactoryProductionStatus::Blocked | FactoryProductionStatus::Paused
                    ) {
                        return Ok(None);
                    }
                    let prior = &factory.factory().production;
                    // A staged pause clears text but preserves last_blocked_at.
                    let retained = (!factory.stable_history_cleared()).then_some(prior);
                    DomainEventParts::FactoryProductionResumed {
                        job_id: *job_id,
                        requester_agent_id: requester,
                        factory_id,
                        recipe_id,
                        previous_blocked_at: &prior.last_blocked_at,
                        previous_blocker_kind: retained
                            .and_then(|row| row.current_blocker_kind.as_deref()),
                        previous_blocker_detail: retained
                            .and_then(|row| row.current_blocker_detail.as_deref()),
                    }
                }
                _ => return Ok(None),
            };
            Ok(Some(ctx.construct_tick_domain_event_body(body, maximum)?))
        })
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
