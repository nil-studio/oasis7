//! Sparse ordinary Body scalar results on the one current Agent generation.
//! These are private field DATA; they establish no action or Rule eligibility.
use super::*;
use oasis7_world_state::state::core_policy_transition::{
    BodyScalarChange, prepare_body_scalar_fields,
};
use std::mem::size_of;

impl AgentRows<'_> {
    pub(in crate::world) fn contribute_body_scalars<C: FnMut() -> bool>(
        &mut self,
        id: &str,
        change: BodyScalarChange<'_>,
        now: u64,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<(), PagedActionError> {
        ctx.contribute(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            // At most two exhaustive copies of the original four u64 fields:
            // Replace, or Touch carrying a prior replacement. The fixed root
            // remains held before either typed destination is constructed.
            ctx.charge_work(16, (size_of::<PreparedBodyScalarFields>() * 2) as u64)?;
            let fee = ctx
                .memory_budget()
                .reserve(size_of::<PreparedBodyScalarFields>(), MemoryClass::Ordinary)?;
            let Some(read) = self.read(id, ctx)? else {
                // The event reducer's original missing-target error differs
                // from action eligibility, which emits ActionRejected earlier.
                ctx.charge_work(2, id.len() as u64)?;
                let error_fee = ctx.memory_budget().reserve(
                    size_of::<crate::WorldError>()
                        .checked_add(id.len())
                        .ok_or(PagedActionError::Invalid("body target error size"))?,
                    MemoryClass::Ordinary,
                )?;
                return Err(crate::world::effect_event_stage::StageError::PaidWorld {
                    error: crate::WorldError::AgentNotFound {
                        agent_id: id.to_owned(),
                    },
                    _fee: error_fee,
                }
                .into());
            };
            let mut prepared = prepare_body_scalar_fields(Some(read.body_view()), change, now)
                .expect("actual borrowed body target");
            if let Some(previous) = read.body {
                prepared.preserve_previous_view(previous);
            }
            let update = Update::new(id, Admitted::new(prepared, fee), ctx)?;
            // The old view/key/value and its fee survive construction of the
            // replacement. The common latest map reserves physical nodes
            // before it destroys the old entry and installs the new owner.
            latest(&mut self.bodies, &mut self.body_structure, update, ctx)
        })
    }
}

#[cfg(test)]
#[path = "paged_tick_body_rows_tests.rs"]
mod tests;
