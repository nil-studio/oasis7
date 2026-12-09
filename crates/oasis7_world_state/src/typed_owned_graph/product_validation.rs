//! Paid immutable ownership for the latest product validation summary.
use super::*;
use crate::state::LastProductValidationState;
use crate::world::governance_meta_publication::ProductValidationFacts;
use oasis7_proto::memory_budget::ReservedValue;

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn construct_tick_product_validation_summary(
        &mut self,
        facts: ProductValidationFacts<'_>,
        maximum: usize,
    ) -> Result<ReservedValue<LastProductValidationState>> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            ctx.charge_work(1, size_of::<LastProductValidationState>() as u64)?;
            let text_bytes = text(
                facts.product_id,
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                1,
            )?;
            let bytes = add(size_of::<LastProductValidationState>(), text_bytes)?;
            let fee = reserve(ctx, bytes, maximum)?;
            Ok(fee.retain(facts.into_summary()))
        })
    }
}
