use super::*;
use oasis7_agent_api::MaterialStack;
use oasis7_wasm_abi::{ModuleEffectIntent, ModuleEmit};

fn base_spec() -> FactoryModuleSpec {
    FactoryModuleSpec {
        factory_id: "factory-alpha".to_string(),
        display_name: "Alpha Foundry".to_string(),
        tier: 2,
        tags: vec!["smelter".to_string()],
        build_cost: vec![MaterialStack::new("iron_ingot", 10)],
        build_time_ticks: 5,
        base_power_draw: 3,
        recipe_slots: 2,
        throughput_bps: 10_000,
        maintenance_per_tick: 1,
    }
}

fn output_with_decision(decision: &FactoryBuildDecision) -> ModuleOutput {
    ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: FACTORY_BUILD_DECISION_EMIT_KIND.to_string(),
            payload: serde_json::to_value(decision).expect("serialize FactoryBuildDecision"),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    }
}

#[test]
fn rejects_non_empty_effects_and_missing_or_malformed_emit() {
    let mut with_effect = output_with_decision(&FactoryBuildDecision {
        accepted: true,
        consume: Vec::new(),
        duration_ticks: 0,
        reject_reason: None,
    });
    with_effect.effects.push(ModuleEffectIntent {
        kind: "unexpected".to_string(),
        params: serde_json::Value::Null,
        cap_ref: "cap".to_string(),
        cap_slot: None,
    });
    assert_eq!(
        resolve_factory_build_output(&base_spec(), &with_effect).unwrap_err(),
        "factory module output must not contain effects"
    );

    let missing_emit = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: Vec::new(),
        tick_lifecycle: None,
        output_bytes: 0,
    };
    assert_industrial_factory_decision_err(
        &resolve_factory_build_output(&base_spec(), &missing_emit),
        "resolve_factory_build_output(&base_spec(), &missing_emit)",
    );

    let wrong_emit_kind = ModuleOutput {
        new_state: None,
        effects: Vec::new(),
        emits: vec![ModuleEmit {
            kind: "wrong.kind".to_string(),
            payload: serde_json::json!({}),
        }],
        tick_lifecycle: None,
        output_bytes: 0,
    };
    assert_industrial_factory_decision_err(
        &resolve_factory_build_output(&base_spec(), &wrong_emit_kind),
        "resolve_factory_build_output(&base_spec(), &wrong_emit_kind)",
    );
}

#[test]
fn rejected_decision_preserves_explicit_reason_and_default_fallback() {
    let spec = base_spec();

    let with_reason = FactoryBuildDecision {
        accepted: false,
        consume: vec![MaterialStack::new("steel", 99)],
        duration_ticks: 42,
        reject_reason: Some("site zoning denied".to_string()),
    };
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&with_reason)).unwrap(),
        FactoryBuildModuleOutcome::Rejected(RejectReason::RuleDenied {
            notes: vec!["factory module denied: site zoning denied".to_string()],
        })
    );

    let without_reason = FactoryBuildDecision {
        accepted: false,
        consume: Vec::new(),
        duration_ticks: 0,
        reject_reason: None,
    };
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&without_reason)).unwrap(),
        FactoryBuildModuleOutcome::Rejected(RejectReason::RuleDenied {
            notes: vec!["factory module denied: build rejected".to_string()],
        })
    );
}

#[test]
fn accepted_decision_overrides_only_non_empty_consume_and_positive_duration() {
    let spec = base_spec();

    // Empty consume + zero duration -> preserves original spec verbatim.
    let keep_both = FactoryBuildDecision {
        accepted: true,
        consume: Vec::new(),
        duration_ticks: 0,
        reject_reason: Some("ignored when accepted".to_string()),
    };
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&keep_both)).unwrap(),
        FactoryBuildModuleOutcome::CandidateSpec(spec.clone())
    );

    // Non-empty consume + zero duration -> overrides build_cost only.
    let override_cost_only = FactoryBuildDecision {
        accepted: true,
        consume: vec![MaterialStack::new("steel_beam", 4)],
        duration_ticks: 0,
        reject_reason: None,
    };
    let mut expected_cost = spec.clone();
    expected_cost.build_cost = vec![MaterialStack::new("steel_beam", 4)];
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&override_cost_only)).unwrap(),
        FactoryBuildModuleOutcome::CandidateSpec(expected_cost)
    );

    // Empty consume + positive duration -> overrides build_time_ticks only.
    let override_duration_only = FactoryBuildDecision {
        accepted: true,
        consume: Vec::new(),
        duration_ticks: 12,
        reject_reason: None,
    };
    let mut expected_duration = spec.clone();
    expected_duration.build_time_ticks = 12;
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&override_duration_only))
            .unwrap(),
        FactoryBuildModuleOutcome::CandidateSpec(expected_duration)
    );

    // Non-empty consume + positive duration -> overrides both while preserving all other fields.
    let override_both = FactoryBuildDecision {
        accepted: true,
        consume: vec![
            MaterialStack::new("steel_beam", 4),
            MaterialStack::new("copper_wire", 6),
        ],
        duration_ticks: 9,
        reject_reason: None,
    };
    let mut expected_both = spec.clone();
    expected_both.build_cost = override_both.consume.clone();
    expected_both.build_time_ticks = 9;
    assert_eq!(
        resolve_factory_build_output(&spec, &output_with_decision(&override_both)).unwrap(),
        FactoryBuildModuleOutcome::CandidateSpec(expected_both)
    );
}

fn assert_industrial_factory_decision_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
