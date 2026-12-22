use super::*;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit};

fn sample_stack() -> MaterialStack {
    MaterialStack::new("sensor_core", 3)
}

fn output_with_decision(decision: &ProductValidationDecision) -> ModuleOutput {
    ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: PRODUCT_VALIDATION_EMIT_KIND.to_string(),
            payload: serde_json::to_value(decision).expect("serialize ProductValidationDecision"),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}

#[test]
fn rejects_non_empty_effects_and_missing_or_wrong_emit() {
    let mut with_effect = output_with_decision(&ProductValidationDecision {
        product_id: "sensor_core".to_string(),
        accepted: true,
        notes: Vec::new(),
        stack_limit: 10,
        tradable: true,
        quality_levels: vec!["standard".to_string()],
    });
    with_effect.effects.push(ModuleEffectIntent {
        kind: "unexpected".to_string(),
        params: serde_json::Value::Null,
        cap_ref: "cap".to_string(),
        cap_slot: None,
    });
    match resolve_product_validation_output("alice", "mod-prod", &sample_stack(), &with_effect) {
        Err(err) => assert_eq!(err, "product module output must not contain effects"),
        Ok(_) => panic!("expected effects error"),
    }

    let missing_emit = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    assert!(
        resolve_product_validation_output("alice", "mod-prod", &sample_stack(), &missing_emit)
            .is_err()
    );
}

#[test]
fn rejected_decision_uses_product_id_fallback_when_notes_empty_and_preserves_multi_notes_order() {
    let stack = sample_stack();

    let empty_notes = ProductValidationDecision {
        product_id: "sensor_core_v2".to_string(),
        accepted: false,
        notes: Vec::new(),
        stack_limit: 10,
        tradable: false,
        quality_levels: Vec::new(),
    };
    match resolve_product_validation_output(
        "alice",
        "mod-prod",
        &stack,
        &output_with_decision(&empty_notes),
    )
    .unwrap()
    {
        EconomyActionResolution::Rejected(reason) => assert_eq!(
            reason,
            RejectReason::RuleDenied {
                notes: vec!["product module denied: sensor_core_v2".to_string()],
            }
        ),
        EconomyActionResolution::Resolved(_) => panic!("expected rejected decision"),
    }

    let multi_notes = ProductValidationDecision {
        product_id: "sensor_core_v2".to_string(),
        accepted: false,
        notes: vec![
            "purity below threshold".to_string(),
            "missing calibration seal".to_string(),
        ],
        stack_limit: 10,
        tradable: false,
        quality_levels: Vec::new(),
    };
    match resolve_product_validation_output(
        "alice",
        "mod-prod",
        &stack,
        &output_with_decision(&multi_notes),
    )
    .unwrap()
    {
        EconomyActionResolution::Rejected(reason) => assert_eq!(
            reason,
            RejectReason::RuleDenied {
                notes: vec![
                    "product module denied: purity below threshold".to_string(),
                    "product module denied: missing calibration seal".to_string(),
                ],
            }
        ),
        EconomyActionResolution::Resolved(_) => panic!("expected rejected decision"),
    }
}

#[test]
fn accepted_decision_resolves_to_validate_product_preserving_original_fields() {
    let stack = sample_stack();
    let decision = ProductValidationDecision {
        product_id: "sensor_core".to_string(),
        accepted: true,
        notes: vec!["grade-a".to_string()],
        stack_limit: 50,
        tradable: true,
        quality_levels: vec!["standard".to_string(), "industrial".to_string()],
    };
    match resolve_product_validation_output(
        "alice",
        "mod-prod",
        &stack,
        &output_with_decision(&decision),
    )
    .unwrap()
    {
        EconomyActionResolution::Resolved(action) => assert_eq!(
            action,
            Action::ValidateProduct {
                requester_agent_id: "alice".to_string(),
                module_id: "mod-prod".to_string(),
                stack,
                decision,
            }
        ),
        EconomyActionResolution::Rejected(reason) => {
            panic!("expected resolved action, got {reason:?}")
        }
    }
}
