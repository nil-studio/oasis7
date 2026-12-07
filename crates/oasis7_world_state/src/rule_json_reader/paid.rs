//! Opaque destination/error holders for the concrete Rule reader consumer.
use super::*;
use crate::control_page_cbor::{ControlPageContext, ControlPageError};
use oasis7_proto::memory_budget::{MemoryReservation, ReservedValue};

#[derive(Debug)]
pub struct OwnedTickRuleDecision {
    value: ReservedValue<crate::rules::RuleDecision>,
}
impl OwnedTickRuleDecision {
    pub fn decision(&self) -> &crate::rules::RuleDecision {
        &self.value
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.value.reserved_bytes()
    }
}
/// The original Serde error remains available without a second formatted copy.
/// Value first, funding last, also during unwinding.
#[derive(Debug)]
pub struct OwnedRuleJsonError {
    error: Error,
    fee: MemoryReservation,
}
impl OwnedRuleJsonError {
    pub(super) fn from_funded(error: Error, fee: MemoryReservation) -> Self {
        Self { error, fee }
    }
    pub fn error(&self) -> &Error {
        &self.error
    }
    pub fn reserved_owned_bytes(&self) -> usize {
        self.fee.bytes()
    }
}
#[derive(Debug)]
pub enum TickRuleDecodeFailure {
    Invalid(OwnedRuleJsonError),
    Control(ControlPageError),
}

type Outcome = std::result::Result<OwnedTickRuleDecision, OwnedRuleJsonError>;
pub(super) fn decode<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    value: &Value,
    maximum: usize,
) -> std::result::Result<Outcome, ControlPageError> {
    ctx.qualify_owned_control_allocations()?;
    // No Serde marker or original error exists if this reservation fails.
    let mut diagnostic = super::diagnostics::prepare(value, ctx)?;
    let budget = super::allocation::Budget::new(ctx, maximum)?;
    let result = <Seed<crate::rules::RuleDecision> as Read>::read(Input {
        value,
        content: false,
        offset: 0,
        policy: Some(&budget),
        depth: 0,
    });
    let mut state = budget.0.into_inner();
    if let Some(error) = state.fatal.take() {
        // Partial destination children have already unwound through Read.
        // In particular, drop the Serde bridge marker before its scratch fee.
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
            Ok(Err(OwnedRuleJsonError {
                error,
                fee: diagnostic,
            }))
        }
        Ok(decision) => {
            let retained = state
                .ctx
                .tick_rule_decision_fresh_allocation(&decision, 0)?;
            if retained > maximum {
                return Err(
                    oasis7_formal_protocol::incremental_value::ValueTreeError::ResourceLimited(
                        "rule destination allocation",
                    )
                    .into(),
                );
            }
            if retained > state.fee.bytes() {
                // A retained measurement can reconcile already-paid temporary
                // storage; it must never admit an allocation after it happened.
                return Err(ControlPageError::Invalid(
                    "rule destination funding mismatch",
                ));
            }
            // Duplicate candidates and temporary arrays have physically dropped
            // before their no-longer-retained charge is returned.
            drop(
                state
                    .fee
                    .split(state.fee.bytes() - retained)
                    .map_err(ControlPageError::Invalid)?,
            );
            let owned = OwnedTickRuleDecision {
                value: state.fee.retain(decision),
            };
            drop(diagnostic);
            Ok(Ok(owned))
        }
    }
}

impl<C: FnMut() -> bool> ControlPageContext<'_, C> {
    /// Decode the concrete RuleDecision graph from already-retained guest DATA.
    /// Invalid input keeps the original Serde diagnostic; resource and control
    /// failures retain their original typed cause and poison this same context.
    pub fn decode_tick_rule_decision(
        &mut self,
        value: &Value,
        maximum_owned_bytes: usize,
    ) -> std::result::Result<OwnedTickRuleDecision, TickRuleDecodeFailure> {
        match self.run(|ctx| decode(ctx, value, maximum_owned_bytes)) {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(TickRuleDecodeFailure::Invalid(error)),
            Err(error) => Err(TickRuleDecodeFailure::Control(error)),
        }
    }
}
