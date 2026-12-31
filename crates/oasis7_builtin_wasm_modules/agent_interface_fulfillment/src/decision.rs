//! After interface admission, pin the current actor, event and scan cursor.
//! The host pays every next (including end) and field read before each step.
//! Bind Stock and Debit to one unchanged row. Discard the private candidate
//! on any failed step, including a late failure during cleanup admission.
//! NotFound and Depleted are reducer failures with the original event item ID.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scan {
    Allocate,
    Replay,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Paid slot count initially, then the retired candidate's ordinal.
    Advance {
        after: u64,
    },
    Slot {
        scan: Scan,
        target: String,
        slot_id: String,
    },
    SlotsEnd {
        scan: Scan,
    },
    Entry {
        item_id: String,
        entity_id: String,
    },
    EntityKind {
        interface_module: bool,
    },
    EntriesEnd {},
    Stock {
        quantity: i64,
    },
    Debit {
        quantity: i64,
    },
    Cleanup {
        item_id: String,
        entity_id: String,
    },
    CleanupStock {
        quantity: i64,
    },
    CleanupEnd {},
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Render { ordinal: u64 },
    InvalidOrdinal,
    NextSlot,
    RetireCandidate,
    SelectUniversal,
    NextEntry,
    ReadKind,
    ReadStock,
    NotFound,
    Depleted { quantity: i64 },
    ChargeDebit,
    PrepayCleanup { remaining: i64 },
    ReadCleanupStock,
    Keep,
    Remove,
    ApplyCountersThenReplay,
    KeepExistingSlot,
    AppendEventSlot,
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Scan::*};

    match input {
        // Reserve and render slot-N using the host formatter. Restart the
        // scan from the first slot after paying for and dropping a collision.
        I::Advance { after } => match after.checked_add(1) {
            Some(ordinal) => Render { ordinal },
            None => InvalidOrdinal,
        },
        I::Slot {
            scan,
            target,
            slot_id,
        } => match (target == slot_id, scan) {
            (false, _) => NextSlot,
            (true, Allocate) => RetireCandidate,
            (true, Replay) => KeepExistingSlot,
        },
        I::SlotsEnd { scan: Allocate } => SelectUniversal,
        I::SlotsEnd { scan: Replay } => AppendEventSlot,

        // Start a fresh cargo scan on application. The first matching
        // interface row is final, even if admission saw a later positive row.
        I::Entry { item_id, entity_id } if item_id == entity_id => ReadKind,
        I::EntityKind {
            interface_module: true,
        } => ReadStock,
        I::Entry { .. } | I::EntityKind { .. } => NextEntry,
        I::EntriesEnd {} => NotFound,
        I::Stock { quantity } | I::Debit { quantity } if quantity <= 0 => Depleted { quantity },
        I::Stock { .. } => ChargeDebit,
        I::Debit { quantity } => PrepayCleanup {
            remaining: quantity - 1,
        },

        // Store the debit before prepaying the entire retain walk, including
        // moves, drops and terminal visits. Retain ignores entity kind.
        I::Cleanup { item_id, entity_id } if item_id == entity_id => ReadCleanupStock,
        I::CleanupStock { quantity } if quantity <= 0 => Remove,
        I::Cleanup { .. } | I::CleanupStock { .. } => Keep,
        // Apply event counters and refund removed cargo before checking
        // the event slot ID. Replay never renumbers an occupied slot.
        I::CleanupEnd {} => ApplyCountersThenReplay,
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision, Decision::*, Input as I, Scan, Scan::*, decide};

    fn slot(scan: Scan, target: &str, id: &str) -> Decision {
        decide(I::Slot {
            scan,
            target: target.into(),
            slot_id: id.into(),
        })
    }

    #[test]
    fn collision_retires_the_candidate_before_restarting() {
        let advance = |after| decide(I::Advance { after });
        assert_eq!(advance(7), Render { ordinal: 8 });
        assert_eq!(slot(Allocate, "slot-8", "slot-08"), NextSlot);
        assert_eq!(slot(Allocate, "slot-8", "slot-8"), RetireCandidate);
        assert_eq!(advance(8), Render { ordinal: 9 });
        assert_eq!(slot(Allocate, "slot-9", "slot-8"), NextSlot);
        assert_eq!(decide(I::SlotsEnd { scan: Allocate }), SelectUniversal);
    }

    #[test]
    fn slot_ordinals_do_not_truncate_to_wasm_pointer_width() {
        let after = u64::from(u32::MAX);
        let ordinal = after + 1;
        assert_eq!(decide(I::Advance { after }), Render { ordinal });
        let invalid = I::Advance { after: u64::MAX };
        assert_eq!(decide(invalid), InvalidOrdinal);
    }

    #[test]
    fn first_matching_interface_row_stops_even_if_depleted() {
        let row = |id: &str| {
            decide(I::Entry {
                item_id: "item".into(),
                entity_id: id.into(),
            })
        };
        let kind = |interface_module| decide(I::EntityKind { interface_module });
        assert_eq!(row("item "), NextEntry);
        assert_eq!(row("item"), ReadKind);
        assert_eq!(kind(false), NextEntry);
        assert_eq!(decide(I::EntriesEnd {}), NotFound);
        assert_eq!(kind(true), ReadStock);
        for quantity in [0, -1, i64::MIN] {
            assert_eq!(decide(I::Stock { quantity }), Depleted { quantity });
        }
    }

    #[test]
    fn positive_stock_requires_a_second_charge_before_decrement() {
        for quantity in [1, 2, i64::MAX] {
            assert_eq!(decide(I::Stock { quantity }), ChargeDebit);
            let remaining = quantity - 1;
            let next = decide(I::Debit { quantity });
            assert_eq!(next, PrepayCleanup { remaining });
        }
        let quantity = i64::MIN;
        assert_eq!(decide(I::Debit { quantity }), Depleted { quantity });
    }

    #[test]
    fn cleanup_removes_all_nonpositive_matches_regardless_of_kind() {
        let row = |id: &str| {
            decide(I::Cleanup {
                item_id: "x".into(),
                entity_id: id.into(),
            })
        };
        assert_eq!(row("X"), Keep);
        assert_eq!(row("x "), Keep);
        for quantity in [0, -3, i64::MIN] {
            assert_eq!(row("x"), ReadCleanupStock);
            assert_eq!(decide(I::CleanupStock { quantity }), Remove);
        }
        assert_eq!(decide(I::CleanupStock { quantity: 1 }), Keep);
    }

    #[test]
    fn replay_uses_the_event_slot_after_cargo_and_counters() {
        assert_eq!(decide(I::CleanupEnd {}), ApplyCountersThenReplay);
        assert_eq!(slot(Replay, "custom", "Custom"), NextSlot);
        assert_eq!(slot(Replay, "custom", "custom"), KeepExistingSlot);
        assert_eq!(decide(I::SlotsEnd { scan: Replay }), AppendEventSlot);
    }
}
