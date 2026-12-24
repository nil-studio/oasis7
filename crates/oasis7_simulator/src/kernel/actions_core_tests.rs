use super::*;
use crate::geometry::space_distance_cm;

#[test]
fn move_towards_geo_pos_keeps_progress_within_step_budget() {
    let from = GeoPos::new(0, 0, 0);
    let to = GeoPos::new(100, 100, 100);

    let moved = move_towards_geo_pos(from, to, 1);

    assert_ne!(moved, from);
    assert!(space_distance_cm(from, moved) <= 1);
}

#[test]
fn move_towards_geo_pos_returns_target_when_step_reaches_destination() {
    let from = GeoPos::new(0, 0, 0);
    let to = GeoPos::new(3, 4, 0);

    assert_eq!(move_towards_geo_pos(from, to, 5), to);
}
