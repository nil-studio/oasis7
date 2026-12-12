//! Final action data and the original audit after the paid Rule phase.
use super::{
    CommandControl, CommandEffectBackend, IndexedCommandControl, TrustedCommandStage,
    rule_phase::PaidRuleOutcome,
};
use crate::world::paged_actions::PagedActionError;
use crate::{ActionEnvelope, CausedBy, RuleVerdict};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::ReservedValue;
use oasis7_world_state::control_page_cbor::{
    ActionOverrideRecordParts, OwnedTickEnvelope, TickEventMeta,
};

impl TrustedCommandStage<'_> {
    /// The enclosing Tick retains the original action and the override
    /// envelope, then dispatches the final action's native family.
    pub(in crate::world) fn prepare_final_rule_action<R, W, C>(
        &mut self,
        io: &IndexedCommandControl<'_, '_, '_, R, W, C>,
        original: &ReservedValue<ActionEnvelope>,
        outcome: &PaidRuleOutcome,
        maximum: usize,
    ) -> Result<Option<OwnedTickEnvelope>, PagedActionError>
    where
        R: MerkleNodeReader + ValueNodeReader,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
    {
        let same = matches!(
            self.control,
            CommandControl::Indexed(actual) if std::ptr::addr_eq(actual, io as &dyn CommandEffectBackend)
        );
        io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.qualify_owned_control_allocations()?;
                    ctx.charge_work(1, 0)?;
                    if !same {
                        return Err(PagedActionError::Invalid(
                            "Rule override Stage control mismatch",
                        ));
                    }
                    if !original.uses_budget(ctx.memory_budget())
                        || !outcome.uses_budget(ctx.memory_budget())
                        || outcome.decision().action_id != original.id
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
        let action_id = original.id;
        let cause = CausedBy::Action(action_id);
        let meta = TickEventMeta {
            caused_by: Some(&cause),
            ..self.module_event_metadata()
        };
        let event = io.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                ctx.contribute(|ctx| {
                    ctx.construct_tick_action_override(
                        meta,
                        ActionOverrideRecordParts {
                            action_id,
                            original_action: &original.action,
                            override_action: action,
                        },
                        maximum,
                    )
                    .map_err(PagedActionError::from)
                })
            })
        })?;
        self.append_indexed_action_override(io, action_id, event)?;

        // Hot appends the audit before preparing the replacement. If allocation
        // now fails, the poisoned private Tick also discards its audit.
        io.with_io(|tx, _, _, ctx| {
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

#[cfg(test)]
#[path = "capability_authorization_rule_override_tests.rs"]
mod tests;
