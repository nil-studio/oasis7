//! Original-front outcome DATA and its strict publication consumer.
//! The dispatcher retains original eligibility/Rule ordering and continue rules.
use super::{FrontData, TickFrame};
#[cfg(test)]
use crate::DomainEvent;
use crate::world::capability_authorization_command_stage::rule_fee::PaidRuleFeeRejection;
use crate::world::paged_actions::PagedActionError;
use crate::world::{World, module_runtime_labels::action_kind_label};
use crate::{CausedBy, WorldEventBody};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{
    DomainEventParts, OwnedTickEvent, RejectReasonParts, TickTextList, WorldEventBodyParts,
};
use std::cell::RefCell;
impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn prepare_front_accepted(
        &self,
        front: &FrontData,
        maximum: usize,
    ) -> Result<Option<OwnedTickEvent>, PagedActionError> {
        let emit = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(3, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget()) {
                        return Err(PagedActionError::Invalid("outcome original pool"));
                    }
                    Ok(World::should_emit_action_accepted(&front.original.action))
                })
            })
        })?;
        if !emit {
            return Ok(None);
        }
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("outcome Stage missing")))
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    let original = &front.original;
                    let cause = CausedBy::Action(original.id);
                    Ok(Some(ctx.construct_tick_event_parts(
                        stage.current_event_metadata(Some(&cause)),
                        WorldEventBodyParts::Domain(DomainEventParts::ActionAccepted {
                            action_id: original.id,
                            action_kind: action_kind_label(&original.action),
                            actor_id: original.action.actor_id().unwrap_or("system"),
                            eta_ticks: 0,
                            notes: TickTextList::Texts(&["accepted_for_gameplay_processing"]),
                        }),
                        maximum,
                    )?))
                })
            })
        })
    }
    pub(super) fn prepare_fee_rejected(
        &self,
        front: &FrontData,
        failure: &PaidRuleFeeRejection,
        maximum: usize,
    ) -> Result<OwnedTickEvent, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("outcome Stage missing")))
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || !failure._fee.uses_budget(ctx.memory_budget())
                    {
                        return Err(PagedActionError::Invalid("outcome rejection source pool"));
                    }
                    let cause = CausedBy::Action(front.original.id);
                    Ok(ctx.construct_tick_event_parts(
                        stage.current_event_metadata(Some(&cause)),
                        WorldEventBodyParts::Domain(DomainEventParts::ActionRejected {
                            action_id: front.original.id,
                            reason: RejectReasonParts::borrow_fields(&failure.reason),
                        }),
                        maximum,
                    )?)
                })
            })
        })
    }
    pub(super) fn prepare_rule_denied(
        &self,
        front: &FrontData,
        outcome: &super::rule_phase::PaidRuleOutcome,
        maximum: usize,
    ) -> Result<OwnedTickEvent, PagedActionError> {
        let Some(stage) = self.commands.stage.as_ref() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("outcome Stage missing")))
                })
            });
        };
        stage.check_indexed_control(self.control)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(2, 0)?;
                    if !front.original.uses_budget(ctx.memory_budget())
                        || !outcome.uses_budget(ctx.memory_budget())
                        || outcome.decision().action_id != front.original.id
                        || outcome.decision().verdict != crate::RuleVerdict::Deny
                    {
                        return Err(PagedActionError::Invalid(
                            "Rule denial outcome source/phase",
                        ));
                    }
                    let cause = CausedBy::Action(front.original.id);
                    Ok(ctx.construct_tick_event_parts(
                        stage.current_event_metadata(Some(&cause)),
                        WorldEventBodyParts::Domain(DomainEventParts::ActionRejected {
                            action_id: front.original.id,
                            reason: RejectReasonParts::RuleDenied {
                                notes: TickTextList::Strings(&outcome.decision().notes),
                            },
                        }),
                        maximum,
                    )?)
                })
            })
        })
    }
    /// A caller may publish these events only at the original dispatch point.
    /// Rejection remains NoState; Accepted normalizes materials and routes its
    /// actual actor mailbox without rebuilding an unchanged AgentCell.
    pub(super) fn publish_action_outcome(
        &mut self,
        front: &FrontData,
        event: OwnedTickEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        let control = self.control;
        let Some(mut stage) = self.commands.stage.take() else {
            return control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("outcome Stage missing")))
                })
            });
        };
        let agents = &mut self.agents;
        let materials = &mut self.materials;
        let plan = RefCell::new(None);
        let result = stage.append_indexed_action_outcome_using(
            control,
            front.original.id,
            event,
            |_, event| {
                let target = materials;
                let WorldEventBody::Domain(body) = &event.body else {
                    return Err(PagedActionError::Invalid("outcome domain"));
                };
                control.with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        ctx.contribute(|ctx| {
                            if !front.original.uses_budget(ctx.memory_budget()) {
                                return Err(PagedActionError::Invalid("outcome original pool"));
                            }
                            *plan.borrow_mut() = target.prepare_core_body(body, maximum, ctx)?;
                            agents.route_mailbox_data(body, maximum, ctx)?;
                            Ok(())
                        })
                    })
                })
            },
            |_, _| {
                if let Some(plan) = plan.borrow_mut().take() {
                    plan.apply();
                }
                Ok(())
            },
        );
        self.commands.stage = Some(stage);
        result
    }
}
#[cfg(test)]
#[path = "paged_tick_action_outcome_tests.rs"]
mod tests;
