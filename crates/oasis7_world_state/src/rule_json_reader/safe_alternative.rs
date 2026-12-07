//! Concrete JSON DTO decoding, with the same generated Read/Policy as Rule.
//! This transfers DATA only; it does not validate scope, identity or authority.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_client_api::safe_alternative::SafeAlternativeCommandV1;
use oasis7_proto::memory_budget::ReservedValue;

#[derive(Debug)]
pub struct OwnedTickSafeAlternativeCommand {
    value: ReservedValue<SafeAlternativeCommandV1>,
}
impl OwnedTickSafeAlternativeCommand {
    pub fn command(&self) -> &SafeAlternativeCommandV1 {
        &self.value
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.value.reserved_bytes()
    }
    pub fn uses_budget(&self, budget: &oasis7_proto::memory_budget::MemoryBudget) -> bool {
        self.value.uses_budget(budget)
    }
}
fn decode<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    value: &Value,
    maximum: usize,
) -> std::result::Result<
    std::result::Result<OwnedTickSafeAlternativeCommand, OwnedRuleJsonError>,
    ControlPageError,
> {
    ctx.qualify_owned_control_allocations()?;
    let mut diagnostic = super::diagnostics::prepare_for_schema(
        value,
        ctx,
        0,
        super::generated::SAFE_ALTERNATIVE_DIAGNOSTIC_SCHEMA_BYTES,
    )?;
    let budget = super::allocation::Budget::new_for::<SafeAlternativeCommandV1>(ctx, maximum)?;
    let result = <Seed<SafeAlternativeCommandV1> as Read>::read(Input {
        value,
        content: false,
        offset: 0,
        policy: Some(&budget),
        depth: 0,
    });
    let mut state = budget.0.into_inner();
    if let Some(error) = state.fatal.take() {
        drop(result);
        drop(state.fee);
        drop(diagnostic);
        return Err(error);
    }
    match result {
        Err(error) => {
            if let Some(mut fee) = state.invalid_fee.take() {
                diagnostic
                    .merge(&mut fee)
                    .map_err(ControlPageError::Invalid)?;
            }
            drop(state.fee);
            Ok(Err(OwnedRuleJsonError::from_funded(error, diagnostic)))
        }
        Ok(command) => {
            // This sealed construction closure has no BTree/Set replacements.
            // Keep all admitted destination bytes; no retrospective admission
            // or caller-supplied heap qualification is performed here.
            let owned = OwnedTickSafeAlternativeCommand {
                value: state.fee.retain(command),
            };
            drop(diagnostic);
            Ok(Ok(owned))
        }
    }
}
impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    pub fn decode_tick_safe_alternative_command(
        &mut self,
        value: &Value,
        maximum_owned_bytes: usize,
    ) -> std::result::Result<OwnedTickSafeAlternativeCommand, TickRuleDecodeFailure> {
        match self.run(|ctx| decode(ctx, value, maximum_owned_bytes)) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(TickRuleDecodeFailure::Invalid(error)),
            Err(error) => Err(TickRuleDecodeFailure::Control(error)),
        }
    }
}
#[cfg(test)]
#[path = "safe_alternative_tests.rs"]
mod tests;
