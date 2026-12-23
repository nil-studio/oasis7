//! Shared interpretation of `RecipeExecutionPlan` for
//! `Action::ScheduleRecipeWithModule`.
//!
//! Both Hot (`world/economy.rs`) and Paged (`world/paged_tick_economy.rs`)
//! retain their own preflight checks, live ledger/electricity reads, module
//! invocation, Rule Modify origin handling, and scheduling installation while
//! sharing this single decode, rejection-precedence, batch-bound, and
//! `Action::ScheduleRecipe` projection rule.
use super::economy::{EconomyActionResolution, RECIPE_EXECUTION_PLAN_EMIT_KIND, decode_emit};
use crate::{Action, RejectReason};
use oasis7_agent_api::RecipeExecutionPlan;
use oasis7_wasm_abi::ModuleOutput;

/// Validate that the recipe module output carries no side-effect intents and
/// decode its single `RecipeExecutionPlan` emit.
pub(in crate::world) fn decode_recipe_execution_plan(
    output: &ModuleOutput,
) -> Result<RecipeExecutionPlan, String> {
    if !output.effects.is_empty() {
        return Err("recipe module output must not contain effects".to_string());
    }
    decode_emit(output, RECIPE_EXECUTION_PLAN_EMIT_KIND)
}

/// Project a decoded `RecipeExecutionPlan` into an `EconomyActionResolution`.
///
/// Exact precedence:
/// 1. `plan.reject_reason.is_some()` -> `RuleDenied("recipe module denied: <reason>")`
///    (takes priority even when `accepted_batches > desired_batches`).
/// 2. `plan.accepted_batches > desired_batches` -> `RuleDenied` with exact
///    accepted/desired diagnostic.
/// 3. Otherwise -> `Resolved(Action::ScheduleRecipe)` with empty
///    `logistics_route_ids` and `logistics_path_ids` (distinct from direct
///    `Action::ScheduleRecipe` submissions which retain caller logistics).
pub(in crate::world) fn interpret_recipe_execution_plan(
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    desired_batches: u32,
    plan: RecipeExecutionPlan,
) -> EconomyActionResolution {
    if let Some(reason) = &plan.reject_reason {
        return EconomyActionResolution::Rejected(RejectReason::RuleDenied {
            notes: vec![format!("recipe module denied: {reason}")],
        });
    }
    if plan.accepted_batches > desired_batches {
        return EconomyActionResolution::Rejected(RejectReason::RuleDenied {
            notes: vec![format!(
                "recipe module accepted_batches exceeds desired_batches: accepted_batches={} desired_batches={}",
                plan.accepted_batches, desired_batches
            )],
        });
    }
    EconomyActionResolution::Resolved(Action::ScheduleRecipe {
        requester_agent_id: requester_agent_id.to_string(),
        factory_id: factory_id.to_string(),
        recipe_id: recipe_id.to_string(),
        plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    })
}

/// Decode and interpret a `ModuleOutput` for `Action::ScheduleRecipeWithModule`.
pub(in crate::world) fn resolve_recipe_execution_output(
    requester_agent_id: &str,
    factory_id: &str,
    recipe_id: &str,
    desired_batches: u32,
    output: &ModuleOutput,
) -> Result<EconomyActionResolution, String> {
    let plan = decode_recipe_execution_plan(output)?;
    Ok(interpret_recipe_execution_plan(
        requester_agent_id,
        factory_id,
        recipe_id,
        desired_batches,
        plan,
    ))
}

#[cfg(test)]
#[path = "industrial_recipe_decision_tests.rs"]
mod tests;
