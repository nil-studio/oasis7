//! Original outcome-dependent Rule debit within the private ordinary Tick.
use super::{TickFrame, rule_phase::PaidRuleOutcome};
use crate::domains::monetary::StagedRuleFeeSettlement;
use crate::world::capability_authorization_command_stage::rule_fee::{
    PaidRuleFeeRejection, RuleFeeSettlementOutcome,
};
use crate::world::paged_actions::PagedActionError;
use crate::{Action, ActionEnvelope, DomainEvent, RuleVerdict};
use oasis7_domain_types::rule_settlement::RuleActionDisposition;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Call after the original RuleDeny branch and final Modify envelope, and
    /// before dispatch. A final Move must already have its actual result.
    /// None means the fee was applied; Some retains the original paid business
    /// rejection for the accepted/rejected event consumer. No event is appended.
    pub(super) fn apply_final_rule_fee(
        &mut self,
        envelope: &ActionEnvelope,
        outcome: &PaidRuleOutcome,
        movement: Option<&DomainEvent>,
    ) -> Result<Option<PaidRuleFeeRejection>, PagedActionError> {
        let rejected_movement = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !outcome.uses_budget(ctx.memory_budget())
                        || outcome.decision().action_id != envelope.id
                        || outcome.decision().verdict == RuleVerdict::Deny
                    {
                        return Err(PagedActionError::Invalid("Rule fee source/phase"));
                    }
                    match (&envelope.action, movement) {
                        (Action::MoveAgent { .. }, Some(DomainEvent::AgentMoved { .. })) => {
                            Ok(false)
                        }
                        (
                            Action::MoveAgent { .. },
                            Some(DomainEvent::ActionRejected { action_id, .. }),
                        ) if *action_id == envelope.id => Ok(true),
                        (Action::MoveAgent { .. }, _) => Err(PagedActionError::Invalid(
                            "Rule fee movement outcome missing",
                        )),
                        (_, None) => Ok(false),
                        (_, Some(_)) => Err(PagedActionError::Invalid(
                            "Rule fee unexpected movement outcome",
                        )),
                    }
                })
            })
        })?;
        let Some(stage) = self.commands.stage.as_mut() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| Err(PagedActionError::Invalid("Rule fee Stage missing")))
                })
            });
        };
        let decision = outcome.decision();
        let (general, disposition) = match (rejected_movement, outcome.movement_rejection_cost()) {
            (true, Some(cost)) => (cost, RuleActionDisposition::RejectedMovement),
            _ => (&decision.cost, RuleActionDisposition::Accepted),
        };
        let settlement = StagedRuleFeeSettlement {
            general,
            with_distance: &decision.cost,
            disposition,
        };
        match stage.prepare_indexed_rule_fee(self.control, &settlement)? {
            RuleFeeSettlementOutcome::Insufficient(reason)
            | RuleFeeSettlementOutcome::ApplyRejected(reason) => Ok(Some(reason)),
            RuleFeeSettlementOutcome::Ready(plan) => {
                plan.install();
                Ok(None)
            }
        }
    }
}
