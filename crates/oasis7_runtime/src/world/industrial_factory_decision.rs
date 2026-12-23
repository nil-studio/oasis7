//! Shared interpretation of `FactoryBuildDecision` for `Action::BuildFactoryWithModule`.
//!
//! Both Hot (`world/economy.rs`) and Paged (`world/paged_tick_economy.rs`)
//! retain their own module invocation, staging/trial isolation, final build
//! admission, and delayed publication boundaries while sharing this single
//! decode + rejection + spec-override rule.
use super::economy::{FACTORY_BUILD_DECISION_EMIT_KIND, decode_emit};
use crate::RejectReason;
use oasis7_agent_api::{FactoryBuildDecision, FactoryModuleSpec};
use oasis7_wasm_abi::ModuleOutput;

/// Outcome of interpreting a decoded `FactoryBuildDecision` against a base spec.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::world) enum FactoryBuildModuleOutcome {
    Rejected(RejectReason),
    CandidateSpec(FactoryModuleSpec),
}

/// Validate that the factory module output carries no side-effect intents and
/// decode its single `FactoryBuildDecision` emit.
pub(in crate::world) fn decode_factory_build_decision(
    output: &ModuleOutput,
) -> Result<FactoryBuildDecision, String> {
    if !output.effects.is_empty() {
        return Err("factory module output must not contain effects".to_string());
    }
    decode_emit(output, FACTORY_BUILD_DECISION_EMIT_KIND)
}

/// Interpret a decoded `FactoryBuildDecision` against the original `base_spec`.
///
/// - When `!decision.accepted`, returns `RejectReason::RuleDenied` with
///   `"factory module denied: <reason>"` (falling back to `"build rejected"`).
/// - When `decision.accepted`, clones `base_spec` and overrides `build_cost`
///   only if `decision.consume` is non-empty and `build_time_ticks` only if
///   `decision.duration_ticks > 0`.
pub(in crate::world) fn interpret_factory_build_decision(
    base_spec: &FactoryModuleSpec,
    decision: FactoryBuildDecision,
) -> FactoryBuildModuleOutcome {
    if !decision.accepted {
        return FactoryBuildModuleOutcome::Rejected(RejectReason::RuleDenied {
            notes: vec![format!(
                "factory module denied: {}",
                decision
                    .reject_reason
                    .as_deref()
                    .unwrap_or("build rejected")
            )],
        });
    }
    let mut resolved_spec = base_spec.clone();
    if !decision.consume.is_empty() {
        resolved_spec.build_cost = decision.consume;
    }
    if decision.duration_ticks > 0 {
        resolved_spec.build_time_ticks = decision.duration_ticks;
    }
    FactoryBuildModuleOutcome::CandidateSpec(resolved_spec)
}

/// Decode and interpret a `ModuleOutput` for `Action::BuildFactoryWithModule`.
pub(in crate::world) fn resolve_factory_build_output(
    base_spec: &FactoryModuleSpec,
    output: &ModuleOutput,
) -> Result<FactoryBuildModuleOutcome, String> {
    let decision = decode_factory_build_decision(output)?;
    Ok(interpret_factory_build_decision(base_spec, decision))
}

#[cfg(test)]
#[path = "industrial_factory_decision_tests.rs"]
mod tests;
