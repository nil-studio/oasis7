use super::*;

#[test]
fn owner_defaults_preserve_historical_scalar_values() {
    assert_eq!(governance_validator_admission_stake_default(), 100);
    assert_eq!(logistics_capacity_units_default(), i64::MAX);
    assert_eq!(
        governance_validator_admission_stake_default(),
        default_governance_validator_admission_stake()
    );
    assert_eq!(
        logistics_capacity_units_default(),
        default_logistics_capacity_units()
    );
}

#[test]
fn omitted_and_explicit_owner_defaults_match_frozen_action_variants() {
    // Historical independent Action oracle, not generated from the new getters.
    let rows: Vec<serde_json::Value> = serde_json::from_str(include_str!(
        "test_data/action_serde_legacy_v1/action-all-variants-v1.json"
    ))
    .unwrap();
    for (variant, field, historical, owner) in [
        (
            "SubmitGovernanceValidatorAdmission",
            "stake",
            serde_json::json!(100),
            serde_json::json!(governance_validator_admission_stake_default()),
        ),
        (
            "RegisterLogisticsRoute",
            "capacity_units",
            serde_json::json!(i64::MAX),
            serde_json::json!(logistics_capacity_units_default()),
        ),
    ] {
        assert_eq!(historical, owner);
        let mut original = rows
            .iter()
            .find(|row| row["type"] == variant)
            .unwrap()
            .clone();
        // The original corpus deliberately uses explicit zero.
        let zero: Action = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(serde_json::to_value(zero).unwrap()["data"][field], 0);
        original["data"].as_object_mut().unwrap().remove(field);
        let omitted: Action = serde_json::from_value(original.clone()).unwrap();
        original["data"][field] = historical.clone();
        let explicit: Action = serde_json::from_value(original).unwrap();
        assert_eq!(omitted, explicit);
        assert_eq!(
            serde_json::to_value(&omitted).unwrap()["data"][field],
            historical
        );
        assert_eq!(
            serde_cbor::to_vec(&omitted).unwrap(),
            serde_cbor::to_vec(&explicit).unwrap()
        );
    }
}
