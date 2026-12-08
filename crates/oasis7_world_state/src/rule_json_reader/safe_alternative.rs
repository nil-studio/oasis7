//! Concrete JSON DTO decoding, with the same typed Read and Policy as Rule.
//! This transfers DATA only; it does not validate scope, identity or authority.
use super::diagnostics::SAFE_ALTERNATIVE_SCHEMA_BYTES as SCHEMA_DIAGNOSTIC_BYTES;
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_client_api::safe_alternative::SafeAlternativeCommandV1;
use oasis7_proto::memory_budget::ReservedValue;

// The ClientAPI wire types use the same allocation-aware field and variant
// readers as RuleDecision. Keep this separate from the generated Rule closure.
// Source: crates/oasis7_client_api/src/safe_alternative.rs :: FineGrainedMoveRequestV1
json_struct!(oasis7_client_api::safe_alternative::FineGrainedMoveRequestV1, "FineGrainedMoveRequestV1", true {
    goal:("goal",String,required,required),
    waypoints:("waypoints",Vec<oasis7_agent_api::world_action::GeoPos>,required,required),
    arrival_tick:("arrival_tick",Option<u64>,default,required),
});

// Source: crates/oasis7_client_api/src/safe_alternative.rs :: SafeAlternativeCommandV1
json_struct!(oasis7_client_api::safe_alternative::SafeAlternativeCommandV1, "SafeAlternativeCommandV1", true {
    api_rev:("api_rev",u32,required,required),
    client_operation_id:("client_operation_id",String,required,required),
    world_id:("world_id",String,required,required),
    genesis_digest:("genesis_digest",String,required,required),
    branch_id:("branch_id",String,required,required),
    reorg_epoch:("reorg_epoch",u64,required,required),
    agent_id:("agent_id",String,required,required),
    owner_binding:("owner_binding",String,required,required),
    owner_generation:("owner_generation",u64,required,required),
    operation:("operation",oasis7_client_api::safe_alternative::SafeAlternativeOperationV1,required,required),
});

// Source: crates/oasis7_client_api/src/safe_alternative.rs :: SafeAlternativeOperationV1
json_enum!(oasis7_client_api::safe_alternative::SafeAlternativeOperationV1,"SafeAlternativeOperationV1",true,adjacent,"operation","data",{
"propose"=>Propose{
    request_id:("request_id",String,required,required),
    original:("original",oasis7_client_api::safe_alternative::FineGrainedMoveRequestV1,required,required),
    valid_until_tick:("valid_until_tick",u64,required,required),
    predecessor_request_id:("predecessor_request_id",Option<String>,default,default),
},
"reevaluate"=>Reevaluate{
    request_id:("request_id",String,required,required),
    valid_until_tick:("valid_until_tick",u64,required,required),
},
"confirm"=>Confirm{
    request_id:("request_id",String,required,required),
    generation:("generation",u64,required,required),
    candidate_id:("candidate_id",String,required,required),
    candidate_digest:("candidate_digest",String,required,required),
    confirmation_id:("confirmation_id",String,required,required),
    valid_until_tick:("valid_until_tick",u64,required,required),
},
"execute"=>Execute{
    request_id:("request_id",String,required,required),
    authorization_id:("authorization_id",String,required,required),
    execution_id:("execution_id",String,required,required),
},
"cancel"=>Cancel{
    request_id:("request_id",String,required,required),
},
"read"=>Read{
    request_id:("request_id",String,required,required),
},
});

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
    let mut diagnostic =
        super::diagnostics::prepare_for_schema(value, ctx, 0, SCHEMA_DIAGNOSTIC_BYTES)?;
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
