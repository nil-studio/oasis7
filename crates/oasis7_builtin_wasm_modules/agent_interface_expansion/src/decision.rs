//! One paid phase per call. Keep the source row pinned through ID, kind
//! and quantity checks. Allocation and actual consumption occur separately.
use serde::{Deserialize, Serialize};

const MAX_SLOTS: u16 = 128;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Identify {
        raw: String,
    },
    Capacity {
        slots: u16,
    },
    Entry {
        item_id: String,
        entity_id: String,
    },
    EntityKind {
        interface_module: bool,
    },
    Stock {
        quantity: i64,
    },
    End,
    Expand {
        slots: u16,
        level: u16,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Empty { raw: String },
    ReadCapacity { item_id: String },
    Full,
    NextEntry,
    ReadKind,
    ReadQuantity,
    Unavailable,
    ReadCounters,
    Expanded { slots: u16, level: u16 },
}

pub fn decide(input: Input) -> Decision {
    match input {
        Input::Identify { raw } => {
            let item = raw.trim();
            if item.is_empty() {
                Decision::Empty { raw }
            } else {
                Decision::ReadCapacity {
                    item_id: item.into(),
                }
            }
        }
        Input::Capacity { slots } | Input::Expand { slots, .. } if slots >= MAX_SLOTS => {
            Decision::Full
        }
        Input::Entry { item_id, entity_id } if entity_id == item_id => Decision::ReadKind,
        Input::EntityKind {
            interface_module: true,
        } => Decision::ReadQuantity,
        Input::Stock { quantity } if quantity > 0 => Decision::ReadCounters,
        Input::Capacity { .. }
        | Input::Entry { .. }
        | Input::EntityKind { .. }
        | Input::Stock { .. } => Decision::NextEntry,
        Input::End => Decision::Unavailable,
        Input::Expand { slots, level } => Decision::Expanded {
            slots: slots.saturating_add(1),
            level: level.saturating_add(1),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Input, decide};

    #[test]
    fn preserve_blank_inputs_for_rejection_and_trim_only_the_request() {
        let identify = |raw: &str| decide(Input::Identify { raw: raw.into() });
        assert_eq!(identify("  "), Decision::Empty { raw: "  ".into() });
        assert_eq!(
            identify("\u{3000}item "),
            Decision::ReadCapacity {
                item_id: "item".into(),
            }
        );
        assert_eq!(
            decide(Input::Entry {
                item_id: "item".into(),
                entity_id: "item ".into(),
            }),
            Decision::NextEntry
        );
    }

    #[test]
    fn scan_past_depleted_duplicates_before_denying() {
        assert_eq!(decide(Input::Capacity { slots: 127 }), Decision::NextEntry);
        assert_eq!(
            decide(Input::Entry {
                item_id: "x".into(),
                entity_id: "x".into(),
            }),
            Decision::ReadKind
        );
        assert_eq!(
            decide(Input::EntityKind {
                interface_module: false,
            }),
            Decision::NextEntry
        );
        assert_eq!(
            decide(Input::EntityKind {
                interface_module: true,
            }),
            Decision::ReadQuantity
        );
        for quantity in [-1, 0] {
            assert_eq!(decide(Input::Stock { quantity }), Decision::NextEntry);
        }
        assert_eq!(decide(Input::End), Decision::Unavailable);
        assert_eq!(decide(Input::Stock { quantity: 1 }), Decision::ReadCounters);
    }

    #[test]
    fn capacity_rejection_precedes_scan_and_level_saturates() {
        assert_eq!(decide(Input::Capacity { slots: 128 }), Decision::Full);
        assert_eq!(
            decide(Input::Expand {
                slots: 127,
                level: u16::MAX,
            }),
            Decision::Expanded {
                slots: 128,
                level: u16::MAX,
            }
        );
    }
}
