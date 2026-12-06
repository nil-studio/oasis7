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
