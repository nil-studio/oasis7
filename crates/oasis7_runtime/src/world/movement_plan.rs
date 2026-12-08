//! The original movement decision on concrete borrowed inputs. Event strings
//! belong to the caller's construction policy, not this field planner.
use oasis7_agent_api::world_action::GeoPos;
use std::fmt::{self, Write};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum MovementPlan {
    MissingAgent,
    Forbidden,
    Move { from: GeoPos, to: GeoPos },
}

// Three signed i64 decimal fields (at most 20 bytes each) and two colons.
struct LocationLabel {
    bytes: [u8; 62],
    length: usize,
}

impl LocationLabel {
    fn new(position: GeoPos) -> Self {
        let mut label = Self {
            bytes: [0; 62],
            length: 0,
        };
        write!(
            label,
            "{}:{}:{}",
            position.x_cm, position.y_cm, position.z_cm
        )
        .expect("three i64 coordinates fit the fixed label");
        label
    }

    fn as_str(&self) -> &str {
        std::str::from_utf8(&self.bytes[..self.length]).expect("decimal coordinates are UTF-8")
    }
}

impl fmt::Write for LocationLabel {
    fn write_str(&mut self, value: &str) -> fmt::Result {
        let end = self.length.checked_add(value.len()).ok_or(fmt::Error)?;
        self.bytes
            .get_mut(self.length..end)
            .ok_or(fmt::Error)?
            .copy_from_slice(value.as_bytes());
        self.length = end;
        Ok(())
    }
}

pub(super) fn plan_movement(
    current: Option<GeoPos>,
    to: GeoPos,
    forbidden_locations: &[String],
) -> MovementPlan {
    let Some(from) = current else {
        return MovementPlan::MissingAgent;
    };
    let label = LocationLabel::new(to);
    if forbidden_locations
        .iter()
        .any(|value| value == label.as_str())
    {
        MovementPlan::Forbidden
    } else {
        MovementPlan::Move { from, to }
    }
}

/// One original diagnostic template for Hot formatting and paid admission.
pub(super) fn with_forbidden_movement_note<T>(
    to: GeoPos,
    consume: impl FnOnce(fmt::Arguments<'_>) -> T,
) -> T {
    consume(format_args!(
        "move denied by gameplay forbidden_location_ids: {}:{}:{}",
        to.x_cm, to.y_cm, to.z_cm
    ))
}

#[cfg(test)]
#[path = "movement_plan_tests.rs"]
mod tests;
