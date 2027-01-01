//! Close only. Pin every step to one private paid snapshot and original
//! request. Host owns authority, digest computation, all reads, validation
//! and atomic writes. Abort on failed reads, malformed or unbound steps.
//! ReadLease fetches by raw ID even on retry. ReadOperation hashes the native
//! key alone for release/expire or (key, consumed_amount) for settle. Use
//! injective handles for full digests and [account, resource] strings.
//! Replay returns the saved receipt verbatim before status or deadline.
//! Late settlement restarts at ReadLease with expire, zero consumption and
//! the original tick. Repeat all expiry lookups. Never record a settlement.
//! Use the lease's own binding and first matching provision, never aggregate
//! balances. Only an unbound legacy balance defaults to zero on absence.
//! Debit and Credit use the same staged row. Pass zero usage outside settle.
//! Derive the native receipt ID only after credit. Bind Close balances to
//! the two prior outputs. Copy lease identity and quote, use the same tick
//! for receipt and lease, no parent. Hash receipt, validate updated lease,
//! stage lease, receipt, operation and event in order and validate state.
//! No post-settlement compensation is authorized by these decisions.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Release,
    Settle,
    Expire,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Reserved,
    Released,
    Settled,
    Expired,
    Refunded,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        op: Op,
    },
    Lease {
        op: Op,
        found: bool,
    },
    Usage {
        consumed_amount: u64,
        reserved_amount: u64,
    },
    Operation {
        op: Op,
        digest: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Receipt {
        found: bool,
    },
    State {
        op: Op,
        status: Status,
    },
    Deadline {
        op: Op,
        tick: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        valid_until: Option<u64>,
    },
    Binding {
        found: bool,
    },
    Provision {
        expected: [u64; 2],
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<[u64; 2]>,
    },
    Debit {
        op: Op,
        bound: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        reserved: Option<u64>,
        reserved_amount: u64,
        consumed_amount: u64,
    },
    Credit {
        available: u64,
        credit: u64,
    },
    Close {
        op: Op,
        reserved_amount: u64,
        consumed_amount: u64,
        prior_settled: u64,
        available: u64,
        reserved: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    ReadLease {
        op: Op,
    },
    LeaseNotFound,
    ReadUsage,
    CognitionSettlementUsageZero,
    CognitionSettlementUsageExceedsReservation,
    ReadOperation,
    CognitionReleaseIdempotencyConflict,
    CognitionSettlementIdempotencyConflict,
    CognitionExpiryIdempotencyConflict,
    ReadReceipt,
    CognitionOperationReceiptMissing,
    Replay,
    ReadStatus,
    CognitionLeaseAlreadyClosed,
    ReadDeadline,
    CognitionLeaseNotExpired,
    ReadBinding,
    ReadLegacy,
    ReadProvision,
    CognitionProvisioningBindingMissing,
    CognitionProvisioningBindingMismatch,
    ReadProvisioned,
    CognitionProvisioningBalanceMissing,
    CognitionReservedBalanceMissing,
    ReadAvailable {
        reserved: u64,
        credit: u64,
    },
    CognitionAvailableBalanceOverflow,
    DeriveReceiptId {
        available: u64,
    },
    Closed {
        operation: Op,
        status: Status,
        reserved_amount: u64,
        settled_amount: u64,
        consumed_amount: u64,
        released_amount: u64,
        refunded_amount: u64,
        compensated_amount: u64,
        net_amount: u64,
        reason: Option<&'static str>,
        available: u64,
        reserved: u64,
    },
    InvalidStep,
}

fn returned(op: Op, amount: u64, usage: u64) -> Option<u64> {
    if (op == Op::Settle) != (usage != 0) {
        return None;
    }
    amount.checked_sub(usage)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Op::*;
    use self::Status::*;
    match input {
        I::Start { op } => ReadLease { op },
        I::Lease { found: false, .. } => LeaseNotFound,
        I::Lease { op: Settle, .. } => ReadUsage,
        I::Lease { .. } => ReadOperation,
        I::Usage {
            consumed_amount,
            reserved_amount,
        } => {
            if consumed_amount == 0 {
                CognitionSettlementUsageZero
            } else if consumed_amount > reserved_amount {
                CognitionSettlementUsageExceedsReservation
            } else {
                ReadOperation
            }
        }
        I::Operation { op, digest, saved } => match saved {
            None => ReadStatus,
            Some(key) if key == digest => ReadReceipt,
            Some(_) => match op {
                Release => CognitionReleaseIdempotencyConflict,
                Settle => CognitionSettlementIdempotencyConflict,
                Expire => CognitionExpiryIdempotencyConflict,
            },
        },
        I::Receipt { found: false } => CognitionOperationReceiptMissing,
        I::Receipt { found: true } => Replay,
        I::State { status, .. } if status != Reserved => CognitionLeaseAlreadyClosed,
        I::State { op: Release, .. } => ReadBinding,
        I::State { .. } => ReadDeadline,
        I::Deadline {
            op,
            tick,
            valid_until,
        } => match (op, valid_until.is_some_and(|end| tick > end)) {
            (Settle, true) => ReadLease { op: Expire },
            (Expire, false) => CognitionLeaseNotExpired,
            (Release, _) => InvalidStep,
            _ => ReadBinding,
        },
        I::Binding { found: false } => ReadLegacy,
        I::Binding { found: true } => ReadProvision,
        I::Provision { expected, actual } => match actual {
            None => CognitionProvisioningBindingMissing,
            Some(pair) if pair != expected => CognitionProvisioningBindingMismatch,
            Some(_) => ReadProvisioned,
        },
        I::Debit {
            op,
            bound,
            reserved,
            reserved_amount,
            consumed_amount,
        } => {
            if bound && reserved.is_none() {
                return CognitionProvisioningBalanceMissing;
            }
            let Some(reserved) = reserved.unwrap_or(0).checked_sub(reserved_amount) else {
                return CognitionReservedBalanceMissing;
            };
            let Some(credit) = returned(op, reserved_amount, consumed_amount) else {
                return InvalidStep;
            };
            ReadAvailable { reserved, credit }
        }
        I::Credit { available, credit } => match available.checked_add(credit) {
            Some(available) => DeriveReceiptId { available },
            None => CognitionAvailableBalanceOverflow,
        },
        I::Close {
            op,
            reserved_amount,
            consumed_amount,
            prior_settled,
            available,
            reserved,
        } => {
            let Some(credit) = returned(op, reserved_amount, consumed_amount) else {
                return InvalidStep;
            };
            if available < credit || reserved.checked_add(reserved_amount).is_none() {
                return InvalidStep;
            }
            let (status, settled_amount, released_amount, refunded_amount) = match op {
                Settle => (Settled, consumed_amount, 0, credit),
                Release => (Released, prior_settled, credit, 0),
                Expire => (Expired, prior_settled, credit, 0),
            };
            Closed {
                operation: op,
                status,
                reserved_amount,
                settled_amount,
                consumed_amount,
                released_amount,
                refunded_amount,
                compensated_amount: 0,
                net_amount: consumed_amount,
                reason: (op == Expire).then_some("quote_expired"),
                available,
                reserved,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Op::*;
    use super::Status::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn lease_then_usage_then_operation() {
        let op = Settle;
        assert_eq!(decide(I::Lease { op, found: false }), LeaseNotFound);
        assert_eq!(decide(I::Lease { op, found: true }), ReadUsage);
        let usage = |consumed_amount| {
            decide(I::Usage {
                consumed_amount,
                reserved_amount: 100,
            })
        };
        assert_eq!(usage(0), CognitionSettlementUsageZero);
        assert_eq!(usage(101), CognitionSettlementUsageExceedsReservation);
        assert_eq!(usage(100), ReadOperation);
    }

    #[test]
    fn conflicts_are_operation_specific() {
        let digest = 8;
        let saved = Some(9);
        let hit = |op| decide(I::Operation { op, digest, saved });
        assert_eq!(hit(Release), CognitionReleaseIdempotencyConflict);
        assert_eq!(hit(Settle), CognitionSettlementIdempotencyConflict);
        assert_eq!(hit(Expire), CognitionExpiryIdempotencyConflict);
    }

    #[test]
    fn replay_before_status_and_time() {
        let op = Settle;
        let digest = 1;
        let lookup = |saved| decide(I::Operation { op, digest, saved });
        assert_eq!(lookup(Some(1)), ReadReceipt);
        assert_eq!(lookup(None), ReadStatus);
        let read = |found| decide(I::Receipt { found });
        assert_eq!(read(false), CognitionOperationReceiptMissing);
        assert_eq!(read(true), Replay);
    }

    #[test]
    fn release_skips_deadline() {
        let state = |op, status| decide(I::State { op, status });
        assert_eq!(state(Release, Reserved), ReadBinding);
        assert_eq!(state(Expire, Reserved), ReadDeadline);
        assert_eq!(state(Settle, Refunded), CognitionLeaseAlreadyClosed);
    }

    #[test]
    fn late_settlement_restarts_with_expiry_identity() {
        let check = |op, valid_until| {
            decide(I::Deadline {
                op,
                tick: 5,
                valid_until,
            })
        };
        assert_eq!(check(Settle, Some(5)), ReadBinding);
        assert_eq!(check(Settle, Some(4)), ReadLease { op: Expire });
        assert_eq!(check(Expire, Some(5)), CognitionLeaseNotExpired);
        assert_eq!(check(Expire, None), CognitionLeaseNotExpired);
        assert_eq!(check(Expire, Some(4)), ReadBinding);
    }

    #[test]
    fn provision_must_match_account_and_resource() {
        let expected = [1, 2];
        let check = |actual| decide(I::Provision { expected, actual });
        assert_eq!(check(None), CognitionProvisioningBindingMissing);
        assert_eq!(check(Some([1, 3])), CognitionProvisioningBindingMismatch);
        assert_eq!(check(Some(expected)), ReadProvisioned);
    }

    #[test]
    fn balance_sources_do_not_mix() {
        let debit = |bound, reserved| {
            decide(I::Debit {
                op: Settle,
                bound,
                reserved,
                reserved_amount: 100,
                consumed_amount: 65,
            })
        };
        assert_eq!(debit(true, None), CognitionProvisioningBalanceMissing);
        assert_eq!(debit(false, None), CognitionReservedBalanceMissing);
        assert_eq!(debit(true, Some(99)), CognitionReservedBalanceMissing);
        let reserved = 0;
        let credit = 35;
        assert_eq!(debit(true, Some(100)), ReadAvailable { reserved, credit });
        let add = |available| decide(I::Credit { available, credit });
        assert_eq!(add(0), DeriveReceiptId { available: 35 });
        assert_eq!(add(u64::MAX), CognitionAvailableBalanceOverflow);
    }

    #[test]
    fn only_settlement_consumes() {
        for op in [Release, Expire] {
            assert_eq!(returned(op, 100, 1), None);
            assert_eq!(returned(op, 100, 0), Some(100));
        }
        assert_eq!(returned(Settle, 100, 0), None);
    }

    #[test]
    fn release_and_expiry_are_not_refunds() {
        for (op, reason) in [(Release, None), (Expire, Some("quote_expired"))] {
            let result = decide(I::Close {
                op,
                reserved_amount: 100,
                consumed_amount: 0,
                prior_settled: 0,
                available: 100,
                reserved: 0,
            });
            let out = serde_json::to_value(result).unwrap();
            assert_eq!(out["released_amount"], 100);
            assert_eq!(out["refunded_amount"], 0);
            assert_eq!(out["reason"], json!(reason));
        }
    }

    #[test]
    fn settlement_receipt_matches_staged_balances() {
        let mut action = json!({
            "kind":"close","op":"settle","reserved_amount":100,"consumed_amount":65,
            "prior_settled":0,"available":35,"reserved":0
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let out = serde_json::to_value(result).unwrap();
        assert_eq!(out["net_amount"], 65);
        assert_eq!(out["refunded_amount"], 35);
        action["authorized"] = true.into();
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
