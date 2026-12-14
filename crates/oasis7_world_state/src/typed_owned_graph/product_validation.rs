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

use crate::state::{ProductValidationAttemptV1, ProductValidationReceiptV1};

fn extend_history<T: Graph, C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    rows: &[T],
    item: Option<&T>,
    maximum: usize,
) -> Result<ReservedValue<Vec<T>>> {
    ctx.run(|ctx| {
        ctx.qualify_owned_control_allocations()?;
        let count = add(rows.len(), usize::from(item.is_some()))?;
        let mut bytes = add(size_of::<Vec<T>>(), mul(count, size_of::<T>())?)?;
        ctx.charge_work(count as u64, bytes as u64)?;
        for row in rows.iter().chain(item) {
            bytes = add(
                bytes,
                children::<false, _, _>(
                    row,
                    &mut Work {
                        ctx,
                        fresh_empty_trees: false,
                    },
                    1,
                )?,
            )?;
        }
        ctx.charge_work(count as u64, bytes as u64)?;
        let fee = reserve(ctx, bytes, maximum)?;
        let mut copy = Vec::with_capacity(count);
        if copy.capacity() != count {
            return Err(overflow());
        }
        copy.extend_from_slice(rows);
        copy.extend(item.cloned());
        Ok(fee.retain(copy))
    })
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn extend_tick_validation_attempts(
        &mut self,
        rows: &[ProductValidationAttemptV1],
        item: Option<&ProductValidationAttemptV1>,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<ProductValidationAttemptV1>>> {
        extend_history(self, rows, item, maximum)
    }
    pub fn extend_tick_validation_receipts(
        &mut self,
        rows: &[ProductValidationReceiptV1],
        item: Option<&ProductValidationReceiptV1>,
        maximum: usize,
    ) -> Result<ReservedValue<Vec<ProductValidationReceiptV1>>> {
        extend_history(self, rows, item, maximum)
    }
}
