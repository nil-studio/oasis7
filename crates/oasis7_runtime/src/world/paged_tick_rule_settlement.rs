//! Original Rule result and fee order at the private ordinary Tick FIFO.
use super::{
    FrontData, TickFrame, action_outcome::PreparedActionOutcome, actor_dispatch::PreparedActorBody,
    rule_frame::TickRulePrefix,
};
use crate::world::capability_authorization_command_stage::rule_phase::{
    PaidRuleOutcome, RulePhaseFailure,
};
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker, paged_actions::PagedActionError,
};
use crate::{Action, RuleVerdict};
use oasis7_agent_api::world_action::ResourceKind;
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_world_state::control_page_cbor::{ControlPageError, OwnedTickEnvelope};
use std::collections::BTreeMap;

pub(super) struct PublishedRuleRejection {
    pub(super) event_id: u64,
    pub(super) index: usize,
}

pub(super) struct SettledRuleAction<'front> {
    pub(super) final_action: Option<OwnedTickEnvelope>,
    pub(super) movement: Option<PreparedActorBody<'front>>,
    pub(super) rejection: Option<PublishedRuleRejection>,
}

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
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
    ) -> Result<PublishedRuleRejection, PagedActionError> {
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
        let event_id = self.publish_action_outcome(front, event, maximum)?;
        Ok(PublishedRuleRejection { event_id, index })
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
        if outcome.decision().verdict == RuleVerdict::Deny {
            let rejection = self.publish_rule_rejection(
                front,
                |frame| frame.prepare_rule_denied(front, outcome, maximum),
                maximum,
            )?;
            return Ok(SettledRuleAction {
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
                final_action,
                movement: None,
                rejection: Some(rejection),
            });
        }
        Ok(SettledRuleAction {
            final_action,
            movement,
            rejection: None,
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_rule_settlement_tests.rs"]
mod tests;
