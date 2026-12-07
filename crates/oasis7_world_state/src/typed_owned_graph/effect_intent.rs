//! First construction of the original EffectIntent graph. Eligibility,
//! capability/policy checks and intent-id allocation belong to the consumer.
use super::*;

/// A complete intent graph; its fields always drop before their reservation.
/// The borrow does not confer queue/history originality or effect authority.
pub struct OwnedTickEffectIntent {
    value: crate::effect::EffectIntent,
    _fee: MemoryReservation,
}
impl OwnedTickEffectIntent {
    pub fn intent(&self) -> &crate::effect::EffectIntent {
        &self.value
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Every initial origin string and JSON child is measured by the generated
    /// Parts before construction. The one root size includes inline origin.
    pub fn construct_tick_effect_intent(
        &mut self,
        parts: EffectIntentParts<'_>,
        maximum: usize,
    ) -> Result<OwnedTickEffectIntent> {
        self.run(|ctx| {
            ctx.qualify_owned_control_allocations()?;
            let children = parts.allocation(
                &mut Work {
                    ctx,
                    fresh_empty_trees: false,
                },
                0,
            )?;
            let fee = reserve(
                ctx,
                add(size_of::<crate::effect::EffectIntent>(), children)?,
                maximum,
            )?;
            Ok(OwnedTickEffectIntent {
                value: parts.build(),
                _fee: fee,
            })
        })
    }
}
#[cfg(test)]
#[path = "effect_intent_tests.rs"]
mod tests;
