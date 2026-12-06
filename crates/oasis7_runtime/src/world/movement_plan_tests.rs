use super::*;

#[test]
fn original_decimal_location_identity_is_preserved_at_integer_boundaries() {
    let from = GeoPos::new(3, -4, 5);
    for to in [
        GeoPos::new(0, 0, 0),
        GeoPos::new(-1, 20, -300),
        GeoPos::new(i64::MIN, i64::MIN, i64::MIN),
        GeoPos::new(i64::MAX, i64::MIN, i64::MAX),
    ] {
        // This is the original World branch's independent String formatting.
        let original = format!("{}:{}:{}", to.x_cm, to.y_cm, to.z_cm);
        assert_eq!(LocationLabel::new(to).as_str(), original);
        assert_eq!(
            plan_movement(Some(from), to, std::slice::from_ref(&original)),
            MovementPlan::Forbidden
        );
        let neighbors = [format!("0{original}"), format!("{original}:")];
        assert_eq!(
            plan_movement(Some(from), to, &neighbors),
            MovementPlan::Move { from, to }
        );
    }
}

#[test]
fn missing_agent_precedes_location_policy_and_existing_position_is_retained() {
    let from = GeoPos::new(5, 6, 7);
    let to = GeoPos::new(8, 9, 10);
    let forbidden = ["8:9:10".to_owned()];
    assert_eq!(
        plan_movement(None, to, &forbidden),
        MovementPlan::MissingAgent
    );
    assert_eq!(
        plan_movement(Some(from), to, &[]),
        MovementPlan::Move { from, to }
    );
}
