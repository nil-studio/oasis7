//! Final MoveAgent after rule resolution. Keep authorization, source checks,
//! pricing, deficits, installation and replay in the host. A fee selects an
//! existing delta only. Fee failure can still replace the proposed outcome.
//!
//! Bind every step to one final action, current position and latest policy.
//! The host performs the original guards before Actor. On Paged, retain the
//! latest-policy lookup, actor lookup, and (1, 0) for absence or the checked
//! (n + 4, 124*n + 62) precharge for presence. Never turn read errors into
//! missing rows. Start at index zero, pass unmodified rows in order and stop
//! at the first match. For rows over 62 bytes only the byte length is needed.
//! The read-only path keeps its own per-comparison charge and confirmation.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    x_cm: i64,
    y_cm: i64,
    z_cm: i64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Purpose {
    Movement {
        from: Point,
        has_rejection_cost: bool,
    },
    Preview,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Row {
    Text { value: String },
    Long { bytes: u64 },
    EmptyList,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Rule {
        denied: bool,
        final_move: bool,
    },
    // A prior domain guard rejected the selected move before actor lookup.
    GuardRejected {
        has_rejection_cost: bool,
    },
    Actor {
        #[serde(deserialize_with = "Option::deserialize")]
        current: Option<Point>,
        has_rejection_cost: bool,
    },
    Scan {
        purpose: Purpose,
        to: Point,
        index: u64,
        total: u64,
        row: Row,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fee {
    None,
    General,
    Combined,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidInput,
    RuleDenied { fee: Fee },
    OtherAction { fee: Fee },
    CheckGuards,
    KeepRejection { fee: Fee },
    MissingAgent { fee: Fee },
    ReadPolicy { index: u64 },
    Forbidden { fee: Fee },
    Move { from: Point, to: Point, fee: Fee },
    Preview { forbidden: bool },
}

fn rejected(has_rejection_cost: bool) -> Fee {
    if has_rejection_cost {
        Fee::General
    } else {
        Fee::Combined
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Rule { denied: true, .. } => RuleDenied { fee: Fee::None },
        Input::Rule {
            final_move: false, ..
        } => OtherAction { fee: Fee::Combined },
        Input::Rule { .. } => CheckGuards,
        Input::GuardRejected { has_rejection_cost } => KeepRejection {
            fee: rejected(has_rejection_cost),
        },
        Input::Actor {
            current: None,
            has_rejection_cost,
        } => MissingAgent {
            fee: rejected(has_rejection_cost),
        },
        Input::Actor { .. } => ReadPolicy { index: 0 },
        Input::Scan {
            purpose,
            to,
            index,
            total,
            row,
        } => {
            let forbidden = match row {
                Row::EmptyList if total == 0 && index == 0 => false,
                Row::Long { bytes } if index < total && bytes > 62 => false,
                Row::Text { value } if index < total && value.len() <= 62 => {
                    value == format!("{}:{}:{}", to.x_cm, to.y_cm, to.z_cm)
                }
                _ => return InvalidInput,
            };
            if !forbidden && index + 1 < total {
                return ReadPolicy { index: index + 1 };
            }
            match purpose {
                Purpose::Preview => Preview { forbidden },
                Purpose::Movement {
                    has_rejection_cost, ..
                } if forbidden => Forbidden {
                    fee: rejected(has_rejection_cost),
                },
                Purpose::Movement { from, .. } => Move {
                    from,
                    to,
                    fee: Fee::Combined,
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Decision, Fee, Input, Point, Purpose, Row, decide};

    const TO: Point = Point {
        x_cm: -5,
        y_cm: 0,
        z_cm: 12,
    };

    fn movement(has_rejection_cost: bool) -> Purpose {
        Purpose::Movement {
            from: TO,
            has_rejection_cost,
        }
    }

    fn scan(purpose: Purpose, index: u64, total: u64, row: Row) -> Decision {
        decide(Input::Scan {
            purpose,
            to: TO,
            index,
            total,
            row,
        })
    }

    fn text(value: &str) -> Row {
        Row::Text {
            value: value.into(),
        }
    }

    #[test]
    fn rule_denial_precedes_final_action_and_skips_fees() {
        let rule = |denied, final_move| decide(Input::Rule { denied, final_move });
        assert_eq!(rule(true, false), RuleDenied { fee: Fee::None });
        assert_eq!(rule(true, true), RuleDenied { fee: Fee::None });
        assert_eq!(rule(false, false), OtherAction { fee: Fee::Combined });
        assert_eq!(rule(false, true), CheckGuards);
    }

    #[test]
    fn earlier_guard_rejection_retains_its_reason_and_general_attempt_cost() {
        assert_eq!(
            decide(Input::GuardRejected {
                has_rejection_cost: true,
            }),
            KeepRejection { fee: Fee::General }
        );
    }

    #[test]
    fn absent_actor_short_circuits_before_the_scan() {
        let actor = |current| {
            decide(Input::Actor {
                current,
                has_rejection_cost: true,
            })
        };
        assert_eq!(actor(None), MissingAgent { fee: Fee::General });
        assert_eq!(actor(Some(TO)), ReadPolicy { index: 0 });
    }

    #[test]
    fn rewrites_into_movement_can_lack_a_separate_rejection_cost() {
        assert_eq!(
            scan(movement(false), 0, 2, text("-5:0:12")),
            Forbidden { fee: Fee::Combined }
        );
    }

    #[test]
    fn exact_match_stops_before_the_tail_and_discards_distance() {
        for value in [" -5:0:12", "-05:0:12", "-5:-0:12", "-5:0:12 "] {
            assert_eq!(scan(movement(true), 0, 3, text(value)), ReadPolicy { index: 1 });
        }
        assert_eq!(
            scan(movement(true), 1, 3, text("-5:0:12")),
            Forbidden { fee: Fee::General }
        );
    }

    #[test]
    fn same_position_is_not_rejected_again_by_the_domain() {
        let expected = Move {
            from: TO,
            to: TO,
            fee: Fee::Combined,
        };
        assert_eq!(scan(movement(true), 0, 0, Row::EmptyList), expected);
        assert_eq!(scan(movement(true), 1, 2, text("elsewhere")), expected);
    }

    #[test]
    fn preview_never_returns_a_move_or_a_fee() {
        assert_eq!(
            scan(Purpose::Preview, 0, 1, text("-5:0:12")),
            Preview { forbidden: true }
        );
        assert_eq!(
            scan(Purpose::Preview, 0, 1, Row::Long { bytes: u64::MAX }),
            Preview { forbidden: false }
        );
    }

    #[test]
    fn full_width_label_and_last_index_remain_exact() {
        let min = i64::MIN;
        let point = Point {
            x_cm: min,
            y_cm: min,
            z_cm: min,
        };
        assert_eq!(
            decide(Input::Scan {
                purpose: Purpose::Preview,
                to: point,
                index: u64::MAX - 1,
                total: u64::MAX,
                row: text(&format!("{min}:{min}:{min}")),
            }),
            Preview { forbidden: true }
        );
    }

    #[test]
    fn final_target_and_current_origin_are_preserved() {
        let action = serde_json::json!({
            "kind": "scan",
            "purpose": {
                "kind": "movement",
                "from": {"x_cm": 10, "y_cm": 1, "z_cm": 0},
                "has_rejection_cost": true
            },
            "to": {"x_cm": -5, "y_cm": 0, "z_cm": 12},
            "index": 0,
            "total": 1,
            "row": {"kind": "text", "value": "10:1:0"}
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = serde_json::json!({
            "kind": "move",
            "from": {"x_cm": 10, "y_cm": 1, "z_cm": 0},
            "to": {"x_cm": -5, "y_cm": 0, "z_cm": 12},
            "fee": "combined"
        });
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
    }

    #[test]
    fn invalid_rows_cannot_signal_a_clear_destination() {
        assert_eq!(scan(movement(true), 0, 2, Row::EmptyList), InvalidInput);
        assert_eq!(scan(movement(true), 0, 1, Row::Long { bytes: 62 }), InvalidInput);
        assert_eq!(scan(movement(true), 1, 1, text("a")), InvalidInput);
        assert_eq!(scan(movement(true), 0, 1, text(&"a".repeat(63))), InvalidInput);
    }
}
