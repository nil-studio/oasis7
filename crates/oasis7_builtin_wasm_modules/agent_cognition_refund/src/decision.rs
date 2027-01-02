//! Private compensating refunds. Bind every step, field and cursor to
//! the same paid frame, request and previous output. Handles are injective
//! over complete raw values. Null means confirmed absence. Abort on failed
//! reads, validation, authorization, transport or accounting.
//!
//! Compatibility checks the refund operation first, before reading a lease.
//! Use its receipt even without checking the digest. Otherwise follow the
//! lease receipt, falling back to the settlement operation. Use empty parent
//! and zero settled on missing lookups, then start the explicit path.
//!
//! Explicit starts at Lease. Compute the original operation digest including
//! the exact reason and parent. On a miss validate the lease before Terms.
//! Reason uses original UTF-8, with overlength input rejected by byte count
//! before reading text. Validate a found parent before passing its fields.
//! Check key, lease and parent handles before recomputing the digest.
//!
//! Feed every journal header in order. Count to two without stopping. Read
//! the sole matching event by its captured position only after the full scan.
//! Compare against the lease projection with released=0, no parent/reason,
//! settled status and the original settlement key and parent receipt.
//! Scan leases in native map order. Read bindings only after Filter, candidate
//! first, using embedded lease IDs. Preserve None versus Some even for zero.
//!
//! On a balance hit perform native mutable binding validation before Balance.
//! Host derives receipt ID, validates the updated lease and state, appends
//! the original event and publishes atomically. Retain parent and reason.
//! The receipt and event use the new compensation, the lease accumulates it.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Reserved,
    Released,
    Expired,
    Settled,
    Refunded,
}

#[derive(Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Event {
    key: u64,
    idempotency: u64,
    resource: u64,
    reserved: u64,
    consumed: u64,
    released: u64,
    refunded: u64,
    net: u64,
    has_parent: bool,
    has_reason: bool,
    receipt: u64,
    status: Status,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Compatibility {
        operation_found: bool,
    },
    Linked {
        settlement: bool,
    },
    Full {
        amount: u64,
    },
    Lease {
        found: bool,
    },
    Operation {
        digest: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Replay {
        found: bool,
    },
    Terms {
        status: Status,
        settled: u64,
        amount: u64,
        bytes: u64,
    },
    Reason {
        text: String,
    },
    Parent {
        found: bool,
    },
    Receipt {
        settlement: bool,
        status: Status,
        lease: u64,
        expected_lease: u64,
        consumed: u64,
        settled: u64,
        receipt: u64,
        parent: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        linked: Option<u64>,
    },
    Origin {
        expected: [u64; 3],
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<[u64; 3]>,
    },
    Digest {
        expected: u64,
        actual: u64,
    },
    Header {
        lease: u64,
        event_lease: u64,
        settlement: bool,
        matches: u8,
    },
    End {
        matches: u8,
    },
    Evidence {
        expected: Event,
        actual: Event,
    },
    Filter {
        status: Status,
        account_resource: [u64; 2],
        target: [u64; 2],
        total: u64,
    },
    Binding {
        #[serde(deserialize_with = "Option::deserialize")]
        candidate: Option<u64>,
        #[serde(deserialize_with = "Option::deserialize")]
        target: Option<u64>,
        total: u64,
        reserved: u64,
    },
    Lookup {
        found: bool,
    },
    Balance {
        total: u64,
        reserved: u64,
        available: u64,
        amount: u64,
    },
    Close {
        available: u64,
        settled: u64,
        prior_refund: u64,
        amount: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadLinkedReceipt,
    ReadSettlementOperation,
    ReadSettledAmount,
    Explicit {
        amount: u64,
        reason: &'static str,
    },
    LeaseNotFound,
    ReadOperation,
    ReadReceipt,
    ReturnSaved,
    OperationReceiptMissing,
    RefundIdempotencyConflict,
    ValidateLease,
    RefundRequiresSettled,
    RefundAmountInvalid,
    ReadReason,
    RefundReasonInvalid,
    ReadParent,
    RefundParentReceiptMissing,
    ValidateParent,
    RefundParentReceiptInvalid,
    ReadOrigin,
    ReadSettlementDigest,
    RefundSettlementProvenanceInvalid,
    Scan {
        matches: u8,
        capture: bool,
    },
    ReadEvent,
    Next {
        total: u64,
    },
    ReadBindings,
    EconomyReservedOverflow,
    RefundBalanceMissing,
    BindBalance,
    RefundBalanceReservationMismatch,
    AvailableBalanceOverflow,
    DeriveReceipt {
        available: u64,
    },
    NetAmountUnderflow,
    RefundOverflow,
    Refunded {
        available: u64,
        consumed_amount: u64,
        released_amount: u64,
        refunded_amount: u64,
        lease_refunded: u64,
        net_amount: u64,
    },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision as D;
    use self::Input::*;
    match input {
        Compatibility { operation_found } => {
            if operation_found {
                D::ReadReceipt
            } else {
                D::ReadLinkedReceipt
            }
        }
        Linked { settlement: true } => D::ReadSettledAmount,
        Linked { settlement: false } => D::ReadSettlementOperation,
        Full { amount } => D::Explicit {
            amount,
            reason: "runtime_compatibility_refund",
        },
        Lease { found: false } => D::LeaseNotFound,
        Lease { found: true } => D::ReadOperation,
        Operation { digest, saved } => match saved {
            None => D::ValidateLease,
            Some(other) if digest == other => D::ReadReceipt,
            Some(_) => D::RefundIdempotencyConflict,
        },
        Replay { found: false } => D::OperationReceiptMissing,
        Replay { found: true } => D::ReturnSaved,
        Terms {
            status,
            settled,
            amount,
            bytes,
        } => {
            if status != Status::Settled {
                D::RefundRequiresSettled
            } else if amount == 0 || amount > settled {
                D::RefundAmountInvalid
            } else if bytes == 0 || bytes > 256 {
                D::RefundReasonInvalid
            } else {
                D::ReadReason
            }
        }
        Reason { text } => {
            if text.trim().is_empty() || text.len() > 256 || text.chars().any(char::is_control) {
                D::RefundReasonInvalid
            } else {
                D::ReadParent
            }
        }
        Parent { found: false } => D::RefundParentReceiptMissing,
        Parent { found: true } => D::ValidateParent,
        Receipt {
            settlement,
            status,
            lease,
            expected_lease,
            consumed,
            settled,
            receipt,
            parent,
            linked,
        } => {
            if settlement
                && status == Status::Settled
                && lease == expected_lease
                && consumed == settled
                && receipt == parent
                && linked == Some(parent)
            {
                D::ReadOrigin
            } else {
                D::RefundParentReceiptInvalid
            }
        }
        Origin { expected, actual } if actual == Some(expected) => D::ReadSettlementDigest,
        Digest { expected, actual } if expected == actual => D::Scan {
            matches: 0,
            capture: false,
        },
        Header {
            lease,
            event_lease,
            settlement,
            matches,
        } if matches <= 2 => {
            let hit = settlement && lease == event_lease;
            D::Scan {
                matches: (matches + u8::from(hit)).min(2),
                capture: hit && matches == 0,
            }
        }
        End { matches: 1 } => D::ReadEvent,
        Evidence { expected, actual }
            if expected == actual
                && actual.status == Status::Settled
                && actual.released == 0
                && !actual.has_parent
                && !actual.has_reason =>
        {
            D::Next { total: 0 }
        }
        Origin { .. } | Digest { .. } | Header { .. } | End { .. } | Evidence { .. } => {
            D::RefundSettlementProvenanceInvalid
        }
        Filter {
            status,
            account_resource,
            target,
            total,
        } => {
            if status == Status::Reserved && account_resource == target {
                D::ReadBindings
            } else {
                D::Next { total }
            }
        }
        Binding {
            candidate,
            target,
            total,
            reserved,
        } => {
            if candidate != target {
                return D::Next { total };
            }
            match total.checked_add(reserved) {
                Some(total) => D::Next { total },
                None => D::EconomyReservedOverflow,
            }
        }
        Lookup { found: false } => D::RefundBalanceMissing,
        Lookup { found: true } => D::BindBalance,
        Balance {
            total,
            reserved,
            available,
            amount,
        } => {
            if total != reserved {
                return D::RefundBalanceReservationMismatch;
            }
            match available.checked_add(amount) {
                Some(available) => D::DeriveReceipt { available },
                None => D::AvailableBalanceOverflow,
            }
        }
        Close {
            available,
            settled,
            prior_refund,
            amount,
        } => {
            let Some(net_amount) = settled.checked_sub(amount) else {
                return D::NetAmountUnderflow;
            };
            let Some(lease_refunded) = prior_refund.checked_add(amount) else {
                return D::RefundOverflow;
            };
            D::Refunded {
                available,
                consumed_amount: settled,
                released_amount: 0,
                refunded_amount: amount,
                lease_refunded,
                net_amount,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision as D, Input as I, Status, decide};
    use serde_json::{Value, json};

    fn run(value: Value) -> D {
        let bytes = serde_cbor::to_vec(&value).unwrap();
        decide(serde_cbor::from_slice(&bytes).unwrap())
    }

    #[test]
    fn compatibility_shortcuts_and_explicit_replay_are_distinct() {
        assert_eq!(
            run(json!({"kind":"compatibility","operation_found":true})),
            D::ReadReceipt
        );
        let op = |saved| run(json!({"kind":"operation","digest":7,"saved":saved}));
        assert_eq!(op(json!(7)), D::ReadReceipt);
        assert_eq!(op(json!(8)), D::RefundIdempotencyConflict);
        assert_eq!(op(Value::Null), D::ValidateLease);
        assert_eq!(decide(I::Replay { found: false }), D::OperationReceiptMissing);
    }

    #[test]
    fn legacy_parent_fallback_before_amount() {
        assert_eq!(
            decide(I::Linked { settlement: false }),
            D::ReadSettlementOperation
        );
        assert_eq!(
            decide(I::Full { amount: 9 }),
            D::Explicit {
                amount: 9,
                reason: "runtime_compatibility_refund",
            }
        );
    }

    #[test]
    fn state_then_amount_then_reason() {
        let check = |status, amount| {
            decide(I::Terms {
                status,
                settled: 65,
                amount,
                bytes: 257,
            })
        };
        assert_eq!(check(Status::Refunded, 0), D::RefundRequiresSettled);
        assert_eq!(check(Status::Settled, 66), D::RefundAmountInvalid);
        assert_eq!(check(Status::Settled, 0), D::RefundAmountInvalid);
        assert_eq!(check(Status::Settled, 65), D::RefundReasonInvalid);
    }

    #[test]
    fn original_reason_bytes_and_controls() {
        let check = |text| decide(I::Reason { text });
        assert_eq!(check("é".repeat(128)), D::ReadParent);
        for text in [" ".into(), "a\tb".into(), "é".repeat(129)] {
            assert_eq!(check(text), D::RefundReasonInvalid);
        }
    }

    #[test]
    fn both_parent_links_and_operation_digest_must_match() {
        let mut row = json!({
            "kind":"receipt","settlement":true,"status":"settled","lease":3,
            "expected_lease":3,"consumed":65,"settled":65,"receipt":7,"parent":7,"linked":7
        });
        assert_eq!(run(row.clone()), D::ReadOrigin);
        row["linked"] = Value::Null;
        assert_eq!(run(row), D::RefundParentReceiptInvalid);
        let origin = |actual| {
            decide(I::Origin {
                expected: [1, 3, 7],
                actual,
            })
        };
        for row in [None, Some([2, 3, 7]), Some([1, 4, 7]), Some([1, 3, 8])] {
            assert_eq!(origin(row), D::RefundSettlementProvenanceInvalid);
        }
        assert_eq!(origin(Some([1, 3, 7])), D::ReadSettlementDigest);
        let mismatch = json!({"kind":"digest","expected":4,"actual":5});
        assert_eq!(run(mismatch), D::RefundSettlementProvenanceInvalid);
    }

    #[test]
    fn count_matching_events_to_the_end() {
        let row = |event_lease, matches| {
            decide(I::Header {
                lease: 1,
                event_lease,
                settlement: true,
                matches,
            })
        };
        let cases = [(1, 0, 1, true), (2, 1, 1, false), (1, 2, 2, false)];
        for (id, count, matches, capture) in cases {
            assert_eq!(row(id, count), D::Scan { matches, capture });
        }
        assert_eq!(decide(I::End { matches: 1 }), D::ReadEvent);
        for matches in [0, 2] {
            assert_eq!(
                decide(I::End { matches }),
                D::RefundSettlementProvenanceInvalid
            );
        }
    }

    #[test]
    fn settlement_event_must_include_the_unused_reservation() {
        let event = json!({
            "key":1,"idempotency":2,"resource":3,"reserved":100,"consumed":65,
            "released":0,"refunded":35,"net":65,"has_parent":false,"has_reason":false,
            "receipt":7,"status":"settled"
        });
        let mut row = json!({"kind":"evidence","expected":event,"actual":event});
        assert_eq!(run(row.clone()), D::Next { total: 0 });
        row["actual"]["refunded"] = json!(0);
        assert_eq!(run(row), D::RefundSettlementProvenanceInvalid);
    }

    #[test]
    fn only_sum_reservations_on_the_exact_binding() {
        let row = |candidate, total| {
            decide(I::Binding {
                candidate,
                target: None,
                total,
                reserved: 5,
            })
        };
        assert_eq!(row(None, 6), D::Next { total: 11 });
        assert_eq!(row(Some(0), u64::MAX), D::Next { total: u64::MAX });
        assert_eq!(row(None, u64::MAX), D::EconomyReservedOverflow);
        let missing = json!({"kind":"binding","candidate":null,"total":6,"reserved":5});
        assert!(serde_json::from_value::<I>(missing).is_err());
    }

    #[test]
    fn reservation_mismatch_precedes_overflow() {
        let row = |reserved| {
            decide(I::Balance {
                total: 7,
                reserved,
                available: u64::MAX,
                amount: 1,
            })
        };
        assert_eq!(row(6), D::RefundBalanceReservationMismatch);
        assert_eq!(row(7), D::AvailableBalanceOverflow);
    }

    #[test]
    fn receipt_and_lease_use_different_totals() {
        let row = |prior_refund| {
            decide(I::Close {
                available: 55,
                settled: 65,
                prior_refund,
                amount: 20,
            })
        };
        assert_eq!(
            row(35),
            D::Refunded {
                available: 55,
                consumed_amount: 65,
                released_amount: 0,
                refunded_amount: 20,
                lease_refunded: 55,
                net_amount: 45,
            }
        );
        assert_eq!(row(u64::MAX), D::RefundOverflow);
    }
}
