use super::*;
use oasis7_agent_api::MaterialStack;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit};

fn plan_with(accepted_batches: u32, reject_reason: Option<&str>) -> RecipeExecutionPlan {
    RecipeExecutionPlan {
        accepted_batches,
        consume: vec![MaterialStack::new("iron_ore", 2)],
        produce: vec![MaterialStack::new("iron_ingot", 1)],
        byproducts: Vec::new(),
        power_required: 4,
        duration_ticks: 3,
        reject_reason: reject_reason.map(str::to_string),
    }
}

fn output_with_plan(plan: &RecipeExecutionPlan) -> ModuleOutput {
    ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: RECIPE_EXECUTION_PLAN_EMIT_KIND.to_string(),
            payload: serde_json::to_value(plan).expect("serialize RecipeExecutionPlan"),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}

#[test]
fn rejects_non_empty_effects_and_missing_emit() {
    let mut with_effect = output_with_plan(&plan_with(1, None));
    with_effect.effects.push(ModuleEffectIntent {
        kind: "unexpected".to_string(),
        params: serde_json::Value::Null,
        cap_ref: "cap".to_string(),
        cap_slot: None,
    });
    match resolve_recipe_execution_output("alice", "fac-1", "rec-1", 2, &with_effect) {
        Err(err) => assert_eq!(err, "recipe module output must not contain effects"),
        Ok(_) => panic!("expected effects error"),
    }

    let missing_emit = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    assert!(resolve_recipe_execution_output("alice", "fac-1", "rec-1", 2, &missing_emit).is_err());
}

#[test]
fn reject_reason_takes_precedence_over_accepted_batches_overflow() {
    let both = plan_with(10, Some("insufficient catalyst"));
    match resolve_recipe_execution_output("alice", "fac-1", "rec-1", 2, &output_with_plan(&both))
        .unwrap()
    {
        EconomyActionResolution::Rejected(reason) => assert_eq!(
            reason,
            RejectReason::RuleDenied {
                notes: vec!["recipe module denied: insufficient catalyst".to_string()],
            }
        ),
        EconomyActionResolution::Resolved(_) => panic!("expected rejected plan"),
    }
}

#[test]
fn accepted_batches_bound_rejects_excess_and_allows_zero_or_equal_with_empty_logistics() {
    let excess = plan_with(4, None);
    match resolve_recipe_execution_output("alice", "fac-1", "rec-1", 3, &output_with_plan(&excess))
        .unwrap()
    {
        EconomyActionResolution::Rejected(reason) => assert_eq!(
            reason,
            RejectReason::RuleDenied {
                notes: vec![
                    "recipe module accepted_batches exceeds desired_batches: accepted_batches=4 desired_batches=3"
                        .to_string(),
                ],
            }
        ),
        EconomyActionResolution::Resolved(_) => panic!("expected rejected excess batches"),
    }

    for accepted in [0u32, 3u32] {
        let plan = plan_with(accepted, None);
        match resolve_recipe_execution_output(
            "alice",
            "fac-1",
            "rec-1",
            3,
            &output_with_plan(&plan),
        )
        .unwrap()
        {
            EconomyActionResolution::Resolved(action) => assert_eq!(
                action,
                Action::ScheduleRecipe {
                    requester_agent_id: "alice".to_string(),
                    factory_id: "fac-1".to_string(),
                    recipe_id: "rec-1".to_string(),
                    plan,
                    logistics_route_ids: Vec::new(),
                    logistics_path_ids: Vec::new(),
                }
            ),
            EconomyActionResolution::Rejected(reason) => {
                panic!("expected resolved action, got {reason:?}")
            }
        }
    }
}
