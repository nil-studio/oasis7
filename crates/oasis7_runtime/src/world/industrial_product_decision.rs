//! Shared interpretation of `ProductValidationDecision` for
//! `Action::ValidateProductWithModule`.
//!
//! Both Hot (`world/economy.rs`) and Paged (`world/paged_tick_economy.rs`)
//! retain their own preflight validation, module invocation, immediate vs due
//! delivery lifecycle, and commit boundaries while sharing this single decode
//! and decision-to-resolution projection.
use super::economy::{EconomyActionResolution, PRODUCT_VALIDATION_EMIT_KIND, decode_emit};
use crate::{Action, RejectReason};
use oasis7_agent_api::{MaterialStack, ProductValidationDecision};
use oasis7_wasm_abi::ModuleOutput;

/// Validate that the product module output carries no side-effect intents and
/// decode its single `ProductValidationDecision` emit.
pub(in crate::world) fn decode_product_validation_decision(
    output: &ModuleOutput,
) -> Result<ProductValidationDecision, String> {
    if !output.effects.is_empty() {
        return Err("product module output must not contain effects".to_string());
    }
    decode_emit(output, PRODUCT_VALIDATION_EMIT_KIND)
}

/// Project a decoded `ProductValidationDecision` into an
/// `EconomyActionResolution` (either `Rejected` or `Resolved(Action::ValidateProduct)`).
///
/// - When `!decision.accepted`, empty `notes` falls back to
///   `["product module denied: <product_id>"]`; non-empty `notes` preserves each
///   note in order prefixed with `"product module denied: "`.
/// - When `decision.accepted`, resolves into `Action::ValidateProduct` preserving
///   original `requester_agent_id`, `module_id`, `stack`, and `decision`.
pub(in crate::world) fn interpret_product_validation_decision(
    requester_agent_id: &str,
    module_id: &str,
    stack: &MaterialStack,
    decision: ProductValidationDecision,
) -> EconomyActionResolution {
    if !decision.accepted {
        let notes = if decision.notes.is_empty() {
            vec![format!("product module denied: {}", decision.product_id)]
        } else {
            decision
                .notes
                .iter()
                .map(|note| format!("product module denied: {note}"))
                .collect()
        };
        return EconomyActionResolution::Rejected(RejectReason::RuleDenied { notes });
    }
    EconomyActionResolution::Resolved(Action::ValidateProduct {
        requester_agent_id: requester_agent_id.to_string(),
        module_id: module_id.to_string(),
        stack: stack.clone(),
        decision,
    })
}

/// Decode and interpret a `ModuleOutput` for `Action::ValidateProductWithModule`.
pub(in crate::world) fn resolve_product_validation_output(
    requester_agent_id: &str,
    module_id: &str,
    stack: &MaterialStack,
    output: &ModuleOutput,
) -> Result<EconomyActionResolution, String> {
    let decision = decode_product_validation_decision(output)?;
    Ok(interpret_product_validation_decision(
        requester_agent_id,
        module_id,
        stack,
        decision,
    ))
}

#[cfg(test)]
#[path = "industrial_product_decision_tests.rs"]
mod tests;
