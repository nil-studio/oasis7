//! Decisions for an existing corridor. Use one paid snapshot and bind every
//! continuation to the previous output. The host authenticates receipts,
//! delivery proofs, storm IDs, template and escrow. The ledger fingerprints
//! raw request, corridor, checkpoint and range or exemption facts, without
//! the current tick. Preserve separate indexes and outer legacy retry rules.
//! Replay returns the original receipt before opening the corridor.
//!
//! Delivery uses the proved delivery time. Scan stored ranges in order,
//! stopping at the first overlap. Only end of input permits payment.
//! On success insert and sort the range. Add both deltas to u128 totals.
//! On Close zero both holds and mark closed. Add only refund, release and
//! compensation to the totals. Paid is a receipt field, never a second debit.
//! Retain lineage and input identity. Any failed read, binding or arithmetic
//! aborts the entire private plan, including earlier debits. The host retains
//! conservation, reputation, final fee release and atomic publication.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Deliver,
    Tail,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checkpoint {
    closed: bool,
    opens: u64,
    due: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Balances {
    price: u64,
    collateral: u64,
    delivered: u64,
    #[serde(deserialize_with = "Option::deserialize")]
    last: Option<u64>,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
    },
    Receipt {
        #[serde(deserialize_with = "Option::deserialize")]
        matches: Option<bool>,
    },
    Corridor {
        found: bool,
    },
    Window {
        operation: Operation,
        tick: u64,
        grace: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        checkpoint: Option<Checkpoint>,
    },
    Range {
        start: u64,
        end: u64,
        quantity: u64,
    },
    Scan {
        start: u64,
        end: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<[u64; 2]>,
    },
    Payment {
        units: u64,
        unit_price: u64,
        unit_collateral: u64,
        tick: u64,
        held: Balances,
    },
    Tail {
        quantity: u64,
        due: u64,
        unit_price: u64,
        held: Balances,
        blocked: bool,
        confirmed_storms: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Disposition {
    FullFulfilledNoShortfall,
    NeutralForceMajeureOrReceiverBlockedRefund,
    ProviderShortfallLiquidatedCompensation,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    LegacyRuleModeDisabled,
    ReadReceipt,
    Replay,
    SemanticConflict,
    ReadCorridor,
    CorridorNotFound,
    ReadCheckpoint,
    CheckpointOutOfBounds,
    CheckpointAlreadyClosed,
    ArithmeticOverflow,
    CheckpointWindowNotOpen,
    CheckpointGraceNotExpired,
    CheckRange,
    UnitRangeInvalidOrOverlapping,
    ReadRange,
    Price {
        units: u64,
    },
    Deliver {
        paid: u64,
        released: u64,
        price_left: u64,
        collateral_left: u64,
        delivered: u64,
        last: u64,
    },
    ReadTail,
    Close {
        delivered: u64,
        shortfall: u64,
        completed_on_time: bool,
        paid: u64,
        refund: u64,
        released: u64,
        compensated: u64,
        disposition: Disposition,
        resolution_mode: &'static str,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Disposition::*;
    use self::Input as I;

    match input {
        I::Start { active: false } => LegacyRuleModeDisabled,
        I::Start { active: true } => ReadReceipt,
        I::Receipt { matches } => match matches {
            Some(true) => Replay,
            Some(false) => SemanticConflict,
            None => ReadCorridor,
        },
        I::Corridor { found: false } => CorridorNotFound,
        I::Corridor { found: true } => ReadCheckpoint,
        I::Window {
            operation,
            tick,
            grace,
            checkpoint,
        } => {
            let Some(cp) = checkpoint else {
                return CheckpointOutOfBounds;
            };
            if cp.closed {
                return CheckpointAlreadyClosed;
            }
            let Some(close) = cp.due.checked_add(grace) else {
                return ArithmeticOverflow;
            };
            match operation {
                Operation::Deliver if tick < cp.opens || tick >= close => CheckpointWindowNotOpen,
                Operation::Deliver => CheckRange,
                Operation::Tail if tick < close => CheckpointGraceNotExpired,
                Operation::Tail => ReadTail,
            }
        }
        I::Range {
            start,
            end,
            quantity,
        } => {
            if start >= end || end > quantity {
                UnitRangeInvalidOrOverlapping
            } else {
                ReadRange
            }
        }
        I::Scan { start, end, prior } => match prior {
            _ if start >= end => UnitRangeInvalidOrOverlapping,
            Some([a, b]) if start < b && a < end => UnitRangeInvalidOrOverlapping,
            Some(_) => ReadRange,
            None => Price { units: end - start },
        },
        I::Payment {
            units,
            unit_price,
            unit_collateral,
            tick,
            held,
        } => {
            if units == 0 {
                return UnitRangeInvalidOrOverlapping;
            }
            let Some(paid) = units.checked_mul(unit_price) else {
                return ArithmeticOverflow;
            };
            let Some(released) = units.checked_mul(unit_collateral) else {
                return ArithmeticOverflow;
            };
            let Some(price_left) = held.price.checked_sub(paid) else {
                return ArithmeticOverflow;
            };
            let Some(collateral_left) = held.collateral.checked_sub(released) else {
                return ArithmeticOverflow;
            };
            let Some(delivered) = held.delivered.checked_add(units) else {
                return ArithmeticOverflow;
            };
            Deliver {
                paid,
                released,
                price_left,
                collateral_left,
                delivered,
                last: held.last.map_or(tick, |prior| prior.max(tick)),
            }
        }
        I::Tail {
            quantity,
            due,
            unit_price,
            held,
            blocked,
            confirmed_storms,
        } => {
            let shortfall = quantity.saturating_sub(held.delivered);
            let completed_on_time = shortfall == 0 && held.last.is_some_and(|tick| tick <= due);
            let (released, compensated, disposition) = if shortfall == 0 {
                (held.collateral, 0, FullFulfilledNoShortfall)
            } else if blocked || confirmed_storms != 0 {
                (
                    held.collateral,
                    0,
                    NeutralForceMajeureOrReceiverBlockedRefund,
                )
            } else {
                (0, held.collateral, ProviderShortfallLiquidatedCompensation)
            };
            let Some(paid) = held.delivered.checked_mul(unit_price) else {
                return ArithmeticOverflow;
            };
            Close {
                delivered: held.delivered,
                shortfall,
                completed_on_time,
                paid,
                refund: held.price,
                released,
                compensated,
                disposition,
                resolution_mode: "deterministic_corridor_auto",
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Balances, Checkpoint, Decision, Decision::*, Disposition::*, Input, Operation, decide,
    };

    #[test]
    fn mode_and_exact_replay_precede_corridor_lookup() {
        let receipt = |matches| decide(Input::Receipt { matches });
        assert_eq!(decide(Input::Start { active: false }), LegacyRuleModeDisabled);
        assert_eq!(decide(Input::Start { active: true }), ReadReceipt);
        assert_eq!(receipt(Some(true)), Replay);
        assert_eq!(receipt(Some(false)), SemanticConflict);
        assert_eq!(receipt(None), ReadCorridor);
        assert_eq!(decide(Input::Corridor { found: false }), CorridorNotFound);
    }

    fn window(operation: Operation, tick: u64, due: u64, closed: bool) -> Decision {
        decide(Input::Window {
            operation,
            tick,
            grace: 2,
            checkpoint: Some(Checkpoint {
                closed,
                opens: 3,
                due,
            }),
        })
    }

    #[test]
    fn grace_ends_at_the_first_permitted_tail_tick() {
        let delivery = |tick| window(Operation::Deliver, tick, 6, false);
        assert_eq!(delivery(2), CheckpointWindowNotOpen);
        assert_eq!(delivery(3), CheckRange);
        assert_eq!(delivery(7), CheckRange);
        assert_eq!(delivery(8), CheckpointWindowNotOpen);
        let tail = |tick| window(Operation::Tail, tick, 6, false);
        assert_eq!(tail(7), CheckpointGraceNotExpired);
        assert_eq!(tail(8), ReadTail);
    }

    #[test]
    fn a_closed_checkpoint_short_circuits_close_time_overflow() {
        let tail = |closed| window(Operation::Tail, 1, u64::MAX, closed);
        assert_eq!(tail(true), CheckpointAlreadyClosed);
        assert_eq!(tail(false), ArithmeticOverflow);
    }

    #[test]
    fn only_nonempty_disjoint_ranges_can_be_priced() {
        let range = |end| {
            decide(Input::Range {
                start: 2,
                end,
                quantity: 5,
            })
        };
        assert_eq!(range(2), UnitRangeInvalidOrOverlapping);
        assert_eq!(range(6), UnitRangeInvalidOrOverlapping);
        assert_eq!(range(5), ReadRange);
        let scan = |prior| {
            decide(Input::Scan {
                start: 2,
                end: 5,
                prior,
            })
        };
        assert_eq!(scan(Some([0, 2])), ReadRange);
        assert_eq!(scan(Some([5, 8])), ReadRange);
        assert_eq!(scan(Some([1, 3])), UnitRangeInvalidOrOverlapping);
        assert_eq!(scan(None), Price { units: 3 });
    }

    fn payment(unit_price: u64, collateral: u64) -> Decision {
        decide(Input::Payment {
            units: 3,
            unit_price,
            unit_collateral: 2,
            tick: 4,
            held: Balances {
                price: 20,
                collateral,
                delivered: 2,
                last: Some(6),
            },
        })
    }

    #[test]
    fn payment_preserves_the_latest_time_and_both_holds() {
        assert_eq!(
            payment(5, 8),
            Deliver {
                paid: 15,
                released: 6,
                price_left: 5,
                collateral_left: 2,
                delivered: 5,
                last: 6,
            }
        );
    }

    #[test]
    fn failed_payment_has_no_partial_output() {
        assert_eq!(payment(u64::MAX, 8), ArithmeticOverflow);
        assert_eq!(payment(7, 8), ArithmeticOverflow);
        assert_eq!(payment(5, 5), ArithmeticOverflow);
    }

    fn close(quantity: u64, last: Option<u64>, blocked: bool, storms: u64) -> Decision {
        decide(Input::Tail {
            quantity,
            due: 6,
            unit_price: 5,
            held: Balances {
                price: 5,
                collateral: 2,
                delivered: 5,
                last,
            },
            blocked,
            confirmed_storms: storms,
        })
    }

    #[test]
    fn a_grace_delivery_can_be_full_but_late() {
        for (last, on_time) in [(Some(6), true), (Some(7), false), (None, false)] {
            let Close {
                completed_on_time,
                disposition,
                released,
                ..
            } = close(5, last, true, 1)
            else {
                panic!("expected closure")
            };
            assert_eq!(completed_on_time, on_time);
            assert_eq!(disposition, FullFulfilledNoShortfall);
            assert_eq!(released, 2);
        }
    }

    #[test]
    fn only_an_unexcused_shortfall_compensates_the_receiver() {
        for (blocked, storms) in [(true, 0), (false, 1), (false, 0)] {
            let neutral = blocked || storms != 0;
            let Close {
                paid,
                refund,
                released,
                compensated,
                disposition,
                ..
            } = close(6, Some(6), blocked, storms)
            else {
                panic!("expected closure")
            };
            assert_eq!((paid, refund), (25, 5));
            let expected = if neutral {
                NeutralForceMajeureOrReceiverBlockedRefund
            } else {
                ProviderShortfallLiquidatedCompensation
            };
            assert_eq!(disposition, expected);
            assert_eq!((released, compensated), if neutral { (2, 0) } else { (0, 2) });
        }
    }

    #[test]
    fn end_of_scan_requires_explicit_null() {
        let decode = serde_json::from_str::<Input>;
        assert!(decode(r#"{"kind":"scan","start":0,"end":1}"#).is_err());
        let row = decode(r#"{"kind":"scan","start":0,"end":1,"prior":null}"#).unwrap();
        assert_eq!(decide(row), Price { units: 1 });
    }
}
