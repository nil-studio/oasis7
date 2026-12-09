//! Original Rule result and fee order at the private ordinary Tick FIFO.
use super::{
    FrontData, PublishedActionResult, TickFrame, action_outcome::PreparedActionOutcome,
    actor_dispatch::PreparedActorBody, rule_frame::TickRulePrefix,
};
use crate::world::capability_authorization_command_stage::rule_phase::{
    PaidRuleOutcome, RulePhaseFailure,
};
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker, paged_actions::PagedActionError,
};
use crate::{Action, ActionEnvelope, RuleVerdict};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_execution::PreparedGuard,
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{ControlPageError, OwnedTickEnvelope};
use std::collections::BTreeMap;

pub(super) struct SettledRuleAction<'front> {
    front: &'front FrontData,
    guard: PreparedGuard,
    final_action: Option<OwnedTickEnvelope>,
    pub(super) movement: Option<PreparedActorBody<'front>>,
    pub(super) rejection: Option<PublishedActionResult>,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    pub(super) fn admitted_rule_action<'action>(
        &self,
        front: &'action FrontData,
        settled: &'action SettledRuleAction<'_>,
    ) -> Result<&'action ActionEnvelope, PagedActionError> {
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|tx| {
                ctx.contribute(|ctx| {
                    ctx.charge_work(2, 0)?;
                    tx.validate_exact_transaction_identity(&settled.guard)?;
                    if !std::ptr::eq(settled.front, front)
                        || settled.rejection.is_some()
                        || !front.original.uses_budget(ctx.memory_budget())
                        || settled.final_action.as_ref().is_some_and(|selected| {
                            !selected.uses_budget(ctx.memory_budget())
                                || selected.envelope().id != front.original.id
                        })
                    {
                        return Err(PagedActionError::Invalid("settled Rule action source"));
                    }
                    Ok(settled
                        .final_action
                        .as_ref()
                        .map_or(&*front.original, OwnedTickEnvelope::envelope))
                })
            })
        })
    }

    /// The caller supplies the actual qualified FIFO original and any native
    /// economy rewrite. The resulting envelope keeps the original action ID.
    pub(super) fn run_and_settle_front_rule<'front>(
        &mut self,
        front: &'front FrontData,
        economy_resolution: Option<OwnedTickEnvelope>,
        prefix: TickRulePrefix<'_, C>,
        worker: &mut RawCommandWorker<'_>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, RulePhaseFailure> {
        let treasury = prefix.treasury;
        let settled = self
            .run_front_rule_phases(front, economy_resolution.as_ref(), prefix, worker, maximum)
            .and_then(|outcome| {
                self.settle_front_rule(
                    front,
                    economy_resolution,
                    &outcome,
                    treasury,
                    forbidden_locations,
                    maximum,
                )
                .map_err(RulePhaseFailure::from)
            });
        if settled.is_err() {
            // Rule phases can preserve a paid business diagnostic as a successful
            // inner contribution. Abort both owners at their enclosing FIFO gate.
            let failed = || ControlPageError::Invalid("ordinary FIFO Rule failed");
            self.control.with_io(|tx, _, _, ctx| {
                let _ = tx.contribute::<(), ControlPageError>(|_| Err(failed()));
                let _ = ctx.contribute::<(), ControlPageError>(|_| Err(failed()));
            });
        }
        settled
    }

    fn publish_rule_rejection<'front>(
        &mut self,
        front: &'front FrontData,
        build: impl FnOnce(&mut Self) -> Result<PreparedActionOutcome<'front>, PagedActionError>,
        maximum: usize,
    ) -> Result<PublishedActionResult, PagedActionError> {
        if let Some(accepted) = self.prepare_front_accepted(front, maximum)? {
            self.publish_action_outcome(front, accepted, maximum)?;
        }
        let event = build(self)?;
        let index = self
            .commands
            .stage
            .as_ref()
            .expect("paid Rule rejection Stage")
            .private_event_count();
        let id = self.publish_action_outcome(front, event, maximum)?;
        Ok(PublishedActionResult { id, index })
    }

    fn settle_front_rule<'front>(
        &mut self,
        front: &'front FrontData,
        economy_resolution: Option<OwnedTickEnvelope>,
        outcome: &PaidRuleOutcome,
        treasury: &BTreeMap<ResourceKind, i64>,
        forbidden_locations: &[String],
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, PagedActionError> {
        let final_action = self
            .prepare_final_rule_action(front, outcome, maximum)?
            .or(economy_resolution);
        let guard = self.control.with_io(|tx, _, _, _| tx.guard());
        if outcome.decision().verdict == RuleVerdict::Deny {
            let rejection = self.publish_rule_rejection(
                front,
                |frame| frame.prepare_rule_denied(front, outcome, maximum),
                maximum,
            )?;
            return Ok(SettledRuleAction {
                front,
                guard,
                final_action,
                movement: None,
                rejection: Some(rejection),
            });
        }

        let selected = final_action
            .as_ref()
            .map_or(&*front.original, OwnedTickEnvelope::envelope);
        let movement = if matches!(selected.action, Action::MoveAgent { .. }) {
            let prepared =
                self.prepare_actor(front, final_action.as_ref(), forbidden_locations, maximum)?;
            match prepared {
                Some(body) => Some(body),
                None => {
                    return self.contribute(|_| {
                        Err(PagedActionError::Invalid("selected MoveAgent body missing"))
                    });
                }
            }
        } else {
            None
        };
        let fee_rejection = self.apply_final_rule_fee(
            front,
            final_action.as_ref(),
            outcome,
            movement
                .as_ref()
                .map(|body| (front.original.id, body.event())),
            treasury,
        )?;
        if let Some(failure) = fee_rejection {
            let rejection = self.publish_rule_rejection(
                front,
                |frame| frame.prepare_fee_rejected(front, &failure, maximum),
                maximum,
            )?;
            return Ok(SettledRuleAction {
                front,
                guard,
                final_action,
                movement: None,
                rejection: Some(rejection),
            });
        }
        Ok(SettledRuleAction {
            front,
            guard,
            final_action,
            movement,
            rejection: None,
        })
    }

    #[cfg(test)]
    pub(super) fn settle_rule_override_for_test<'front>(
        &mut self,
        front: &'front FrontData,
        selected: Action,
        treasury: &BTreeMap<ResourceKind, i64>,
        maximum: usize,
    ) -> Result<SettledRuleAction<'front>, PagedActionError> {
        let decision = crate::RuleDecision {
            action_id: front.original.id,
            verdict: RuleVerdict::Modify,
            override_action: Some(selected),
            cost: crate::ResourceDelta::default(),
            notes: Vec::new(),
        };
        let outcome = self.control.with_io(|_, _, _, ctx| {
            PaidRuleOutcome::from_decision_for_test(&decision, maximum, ctx)
        })?;
        self.settle_front_rule(front, None, &outcome, treasury, &[], maximum)
    }
}

#[cfg(test)]
#[path = "paged_tick_rule_settlement_tests.rs"]
mod tests;
