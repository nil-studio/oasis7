//! Final Modify DATA after the original complete Rule phases. This supplies
//! neither front eligibility nor permission to skip the subsequent dispatcher.
use super::{FrontData, TickFrame, rule_phase::PaidRuleOutcome};
use crate::RuleVerdict;
use crate::world::paged_actions::PagedActionError;
use oasis7_formal_protocol::incremental_state::MerkleNodeReader;
use oasis7_formal_protocol::incremental_value::{ValueNodeReader, ValueNodeWriter};
use oasis7_world_state::control_page_cbor::{ActionOverrideRecordParts, OwnedTickEnvelope};

impl<R, W, C> TickFrame<'_, '_, '_, '_, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// None keeps the actual original envelope. Some owns the final substituted
    /// envelope, with the same ID and cleared governance/recipe metadata.
    /// The complete driver must retain both the original and Rule outcome while
    /// calling this, then resolve movement before selecting the Rule fee.
    pub(super) fn prepare_final_rule_action(
        &mut self,
        front: &FrontData,
        outcome: &PaidRuleOutcome,
        maximum: usize,
    ) -> Result<Option<OwnedTickEnvelope>, PagedActionError> {
        let Some(stage) = self.commands.stage.as_mut() else {
            return self.control.with_io(|tx, _, _, ctx| {
                tx.contribute(|_| {
                    ctx.contribute(|_| {
                        Err(PagedActionError::Invalid("Rule override Stage missing"))
                    })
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
                        || !outcome.uses_budget(ctx.memory_budget())
                        || outcome.decision().action_id != front.original.id
                    {
                        return Err(PagedActionError::Invalid("Rule override source/pool"));
                    }
                    Ok(())
                })
            })
        })?;
        let decision = outcome.decision();
        if decision.verdict != RuleVerdict::Modify {
            return Ok(None);
        }
        let Some(action) = decision.override_action.as_ref() else {
            return Ok(None);
        };
        let action_id = front.original.id;
        let cause = crate::CausedBy::Action(action_id);
        let meta = stage.current_event_metadata(Some(&cause));
        let event = self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.construct_tick_action_override(
                        meta,
                        ActionOverrideRecordParts {
                            action_id,
                            original_action: &front.original.action,
                            override_action: action,
                        },
                        maximum,
                    )
                    .map_err(PagedActionError::from)
                })
            })
        })?;
        // Match Hot: append the audit before constructing the final envelope.
        // A later fatal error aborts the entire private frame, including history.
        stage.append_indexed_action_override(self.control, action_id, event)?;
        self.control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.clone_override_action_envelope(action, action_id, maximum)
                        .map(Some)
                        .map_err(PagedActionError::from)
                })
            })
        })
    }
}
