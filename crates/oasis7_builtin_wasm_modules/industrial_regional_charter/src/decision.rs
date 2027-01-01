//! Private Phase 3 charter decisions. Bind each continuation to one paid
//! request and ledger snapshot. Use the original rule version, region, seed
//! and epoch digest, with the first two little-endian words. The legacy
//! material index truncates to native usize. Pin its historical width in the
//! execution profile, never infer it from the guest or accept caller choice.
//! Keep the exact charter ID and register the fresh slot with matched = 0.
//!
//! Preview only reads the slot. Settlement checks mode and the original
//! request ID before any terms. Replay returns the stored receipt verbatim,
//! including when terms changed. Preserve the journal write on replay.
//! Bind ReadInventory to the slot material, missing means zero. Stage the
//! debit, slot and consumption sink before testing the slot ID and owner pair.
//! First credit uses the stored rate, not the current default. The host
//! checks authority, overflow and conservation, records even repeat owners,
//! and must publish external inventory and journal together or abort both.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Width {
    Bits32,
    Bits64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    target: u64,
    remaining: u64,
    expires: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Derive {
        width: Width,
        material_word: u64,
        quantity_word: u64,
        start: u64,
        duration: u64,
    },
    Preview {
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
        available: u64,
    },
    Start {
        active: bool,
    },
    Receipt {
        found: bool,
        requested: u64,
        colocated: bool,
    },
    Lookup {
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
        now: u64,
    },
    Inventory {
        available: u64,
        requested: u64,
        remaining: u64,
        matched: u64,
    },
    Reward {
        accepted: u64,
        per_unit: u32,
        rewarded: bool,
    },
    Lane {
        settled: bool,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Demand {
        material: &'static str,
        target: u64,
        expires: u64,
        per_unit: u32,
    },
    Quote {
        target: u64,
        remaining: u64,
        available: u64,
        fillable: u64,
        surplus: u64,
        expires: u64,
    },
    LegacyDisabled,
    ReadReceipt,
    Replay,
    ZeroDeliveryQty,
    NotColocated,
    ReadSlot,
    CharterNotFound,
    CharterExpired,
    CharterAlreadySatisfied,
    ReadInventory,
    InsufficientInventory,
    InvalidContinuation,
    ReadReward {
        accepted: u64,
        surplus: u64,
        balance: u64,
        matched: u64,
        remaining: u64,
    },
    Settle {
        insert_pair: bool,
        credit: u64,
        receipt_credit: u32,
        domain: &'static str,
    },
    Lane {
        status: &'static str,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Derive {
            width,
            material_word,
            quantity_word,
            start,
            duration,
        } => {
            let word = match width {
                Width::Bits32 => u64::from(material_word as u32),
                Width::Bits64 => material_word,
            };
            let material = match word % 5 {
                0 => "alloy_plate",
                1 => "gear",
                2 => "control_chip",
                3 => "motor_mk1",
                _ => "sensor_pack",
            };
            Demand {
                material,
                target: 4 + quantity_word % 9,
                expires: start.saturating_add(duration),
                per_unit: 2,
            }
        }
        I::Preview { slot: None, .. } | I::Lookup { slot: None, .. } => CharterNotFound,
        I::Preview {
            slot: Some(slot),
            available,
        } => {
            let fillable = available.min(slot.remaining);
            Quote {
                target: slot.target,
                remaining: slot.remaining,
                available,
                fillable,
                surplus: available - fillable,
                expires: slot.expires,
            }
        }
        I::Start { active: false } => LegacyDisabled,
        I::Start { active: true } => ReadReceipt,
        I::Receipt { found: true, .. } => Replay,
        I::Receipt { requested: 0, .. } => ZeroDeliveryQty,
        I::Receipt {
            colocated: false, ..
        } => NotColocated,
        I::Receipt { .. } => ReadSlot,
        I::Lookup {
            slot: Some(slot),
            now,
        } => {
            if now >= slot.expires {
                CharterExpired
            } else if slot.remaining == 0 {
                CharterAlreadySatisfied
            } else {
                ReadInventory
            }
        }
        I::Inventory {
            available,
            requested,
            remaining,
            matched,
        } => {
            if requested == 0 || remaining == 0 {
                return InvalidContinuation;
            }
            if available < requested {
                return InsufficientInventory;
            }
            let accepted = requested.min(remaining);
            ReadReward {
                accepted,
                surplus: requested - accepted,
                balance: available - accepted,
                matched: matched.saturating_add(accepted),
                remaining: remaining - accepted,
            }
        }
        I::Reward {
            accepted,
            per_unit,
            rewarded,
        } => {
            if accepted == 0 {
                return InvalidContinuation;
            }
            let credit = if rewarded {
                0
            } else {
                accepted.saturating_mul(u64::from(per_unit))
            };
            Settle {
                insert_pair: !rewarded,
                credit,
                receipt_credit: u32::try_from(credit).unwrap_or(u32::MAX),
                domain: "agent_acquisition",
            }
        }
        I::Lane { settled } => Lane {
            status: if settled {
                "verified_charter_contribution"
            } else {
                "unverified"
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input, Slot, Width, decide};

    #[test]
    fn historical_width_is_explicit_even_on_wasm32() {
        let derive = |width| {
            decide(Input::Derive {
                width,
                material_word: 1 << 32,
                quantity_word: 8,
                start: u64::MAX - 1,
                duration: 2,
            })
        };
        for (width, material) in [(Width::Bits32, "alloy_plate"), (Width::Bits64, "gear")] {
            assert_eq!(
                derive(width),
                Demand {
                    material,
                    target: 12,
                    expires: u64::MAX,
                    per_unit: 2,
                }
            );
        }
    }

    fn slot(remaining: u64) -> Option<Slot> {
        Some(Slot {
            target: 8,
            remaining,
            expires: 9,
        })
    }

    #[test]
    fn quote_needs_only_a_registered_slot() {
        let preview = |slot| decide(Input::Preview { slot, available: 7 });
        assert_eq!(preview(None), CharterNotFound);
        assert_eq!(
            preview(slot(2)),
            Quote {
                target: 8,
                remaining: 2,
                available: 7,
                fillable: 2,
                surplus: 5,
                expires: 9,
            }
        );
    }

    #[test]
    fn replay_precedes_zero_and_location_checks_but_requires_active_mode() {
        assert_eq!(decide(Input::Start { active: false }), LegacyDisabled);
        assert_eq!(decide(Input::Start { active: true }), ReadReceipt);
        let receipt = |found, requested, colocated| {
            decide(Input::Receipt {
                found,
                requested,
                colocated,
            })
        };
        assert_eq!(receipt(true, 0, false), Replay);
        assert_eq!(receipt(false, 0, false), ZeroDeliveryQty);
        assert_eq!(receipt(false, 1, false), NotColocated);
        assert_eq!(receipt(false, 1, true), ReadSlot);
    }

    #[test]
    fn expiration_precedes_satisfaction_and_inventory() {
        let lookup = |slot, now| decide(Input::Lookup { slot, now });
        assert_eq!(lookup(None, 9), CharterNotFound);
        assert_eq!(lookup(slot(0), 9), CharterExpired);
        assert_eq!(lookup(slot(0), 8), CharterAlreadySatisfied);
        assert_eq!(lookup(slot(1), 8), ReadInventory);
    }

    #[test]
    fn inventory_must_cover_request_but_only_fill_is_debited() {
        let inventory = |available| {
            decide(Input::Inventory {
                available,
                requested: 7,
                remaining: 2,
                matched: 6,
            })
        };
        assert_eq!(inventory(6), InsufficientInventory);
        assert_eq!(
            inventory(8),
            ReadReward {
                accepted: 2,
                surplus: 5,
                balance: 6,
                matched: 8,
                remaining: 0,
            }
        );
    }

    #[test]
    fn award_uses_stored_rate_and_caps_only_the_receipt_at_u32() {
        let reward = |accepted, rewarded| {
            decide(Input::Reward {
                accepted,
                per_unit: 7,
                rewarded,
            })
        };
        assert_eq!(reward(0, false), InvalidContinuation);
        for (n, paid, credit, receipt_credit) in [
            (2, false, 14, 14),
            (2, true, 0, 0),
            (u64::MAX, false, u64::MAX, u32::MAX),
        ] {
            assert_eq!(
                reward(n, paid),
                Settle {
                    insert_pair: !paid,
                    credit,
                    receipt_credit,
                    domain: "agent_acquisition",
                }
            );
        }
    }

    #[test]
    fn lane_requires_an_existing_settlement() {
        let verified = "verified_charter_contribution";
        for (settled, status) in [(false, "unverified"), (true, verified)] {
            assert_eq!(decide(Input::Lane { settled }), Lane { status });
        }
    }

    #[test]
    fn explicit_missing_and_unknown_fields_are_distinct() {
        let decode = serde_json::from_str::<Input>;
        assert!(decode(r#"{"kind":"lookup","now":3}"#).is_err());
        assert!(decode(r#"{"kind":"lookup","now":3,"slot":null,"ok":true}"#).is_err());
        let input = decode(r#"{"kind":"lookup","now":3,"slot":null}"#).unwrap();
        assert_eq!(decide(input), CharterNotFound);
    }
}
