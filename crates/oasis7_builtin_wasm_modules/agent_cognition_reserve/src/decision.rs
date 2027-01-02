//! Private reserve plan for a validated request. The host retains authority,
//! hashing, paid reads, staging and atomic publication. Bind every step to
//! the original request, binding, tick, prior output and the same snapshot.
//! Handles represent complete raw identities injectively, even zero. Null
//! means confirmed absence. Abort on failed reads or invalid continuations.
//!
//! Compute the native request fingerprint and look up the idempotency key.
//! Replay returns the exact saved lease, even when already closed. Check
//! binding only when requested. Do not repair an absent binding on replay.
//!
//! Migration uses the first matching provision's [account, resource], not
//! the incoming pair. Probe its provisioned row before removing the legacy
//! resource. On removal check the account map, prune if empty and move the
//! whole row. Scan all leases in native order regardless of status. Collect
//! embedded lease IDs without mutating bindings. Apply them only at End.
//! Derive the lease ID after migration. Look up the provision again, check
//! the request pair and validate the balance before re-reading that row.
//! Never use aggregate balances. Only a missing legacy row defaults to zero.
//!
//! After Reserved, stage the lease (no receipt yet), optional binding and
//! idempotency record. Copy request identity and quote. Use the original tick,
//! no closure, parent or reason. Derive the operation key and receipt ID,
//! hash and validate the receipt, then stage the linked lease, receipt,
//! operation (digest of key alone) and event. Validate state before commit.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Fingerprint {
        fingerprint: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
        bound: bool,
    },
    ExistingBinding {
        requested: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        saved: Option<u64>,
    },
    Lease {
        found: bool,
    },
    Deadline {
        tick: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        valid_until: Option<u64>,
        bound: bool,
    },
    MigrationProvision {
        #[serde(deserialize_with = "Option::deserialize")]
        pair: Option<[u64; 2]>,
    },
    MigrationBalance {
        found: bool,
    },
    Removed {
        found: bool,
    },
    Account {
        empty: bool,
    },
    Candidate {
        target: [u64; 2],
        actual: [u64; 2],
    },
    CandidateBinding {
        found: bool,
    },
    End {},
    Derived {
        bound: bool,
    },
    Provision {
        expected: [u64; 2],
        #[serde(deserialize_with = "Option::deserialize")]
        actual: Option<[u64; 2]>,
    },
    Validated {
        found: bool,
    },
    Available {
        bound: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        available: Option<u64>,
        amount: u64,
    },
    Reserve {
        available: u64,
        reserved: u64,
        amount: u64,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    CognitionIdempotencyConflict,
    ReadExistingBinding,
    CognitionProvisioningBindingConflict,
    ReadLease,
    CognitionIdempotencyLeaseMissing,
    Replay,
    ReadDeadline,
    CognitionQuoteExpired,
    ReadMigrationProvision,
    CognitionProvisioningBindingMissing,
    ReadMigrationBalance {
        pair: [u64; 2],
    },
    RemoveLegacy,
    CheckAccountEmpty,
    MoveAndScan {
        prune: bool,
    },
    ReadCandidateBinding,
    Next {
        collect: bool,
    },
    BindThenDeriveLeaseId,
    DeriveLeaseId,
    ReadLegacy,
    ReadProvision,
    CognitionProvisioningBindingMismatch,
    ValidateBalance,
    CognitionProvisioningBalanceMissing,
    ReadProvisioned,
    InsufficientBalance {
        requested: u64,
        available: u64,
    },
    ReadReserved {
        available: u64,
    },
    CognitionBalanceReservationOverflow,
    Reserved {
        status: &'static str,
        operation: &'static str,
        available: u64,
        reserved: u64,
        reserved_amount: u64,
        settled_amount: u64,
        consumed_amount: u64,
        released_amount: u64,
        refunded_amount: u64,
        compensated_amount: u64,
        net_amount: u64,
    },
    InvalidStep,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    match input {
        I::Fingerprint {
            fingerprint,
            saved,
            bound,
        } => match saved {
            None => ReadDeadline,
            Some(key) if key != fingerprint => CognitionIdempotencyConflict,
            Some(_) if bound => ReadExistingBinding,
            Some(_) => ReadLease,
        },
        I::ExistingBinding { requested, saved } => {
            if saved.is_some_and(|key| key != requested) {
                CognitionProvisioningBindingConflict
            } else {
                ReadLease
            }
        }
        I::Lease { found: false } => CognitionIdempotencyLeaseMissing,
        I::Lease { found: true } => Replay,
        I::Deadline {
            tick,
            valid_until,
            bound,
        } => {
            if valid_until.is_some_and(|end| tick > end) {
                CognitionQuoteExpired
            } else if bound {
                ReadMigrationProvision
            } else {
                DeriveLeaseId
            }
        }
        I::MigrationProvision { pair: None } => CognitionProvisioningBindingMissing,
        I::MigrationProvision { pair: Some(pair) } => ReadMigrationBalance { pair },
        I::MigrationBalance { found: true } | I::Removed { found: false } => DeriveLeaseId,
        I::MigrationBalance { found: false } => RemoveLegacy,
        I::Removed { found: true } => CheckAccountEmpty,
        I::Account { empty } => MoveAndScan { prune: empty },
        I::Candidate { target, actual } if target == actual => ReadCandidateBinding,
        I::Candidate { .. } => Next { collect: false },
        I::CandidateBinding { found } => Next { collect: !found },
        I::End {} => BindThenDeriveLeaseId,
        I::Derived { bound: true } => ReadProvision,
        I::Derived { bound: false } => ReadLegacy,
        I::Provision { expected, actual } => match actual {
            None => CognitionProvisioningBindingMissing,
            Some(pair) if pair != expected => CognitionProvisioningBindingMismatch,
            Some(_) => ValidateBalance,
        },
        I::Validated { found: false } => CognitionProvisioningBalanceMissing,
        I::Validated { found: true } => ReadProvisioned,
        I::Available {
            bound,
            available,
            amount,
        } => {
            if amount == 0 || (bound && available.is_none()) {
                return InvalidStep;
            }
            let available = available.unwrap_or(0);
            match available.checked_sub(amount) {
                Some(available) => ReadReserved { available },
                None => InsufficientBalance {
                    requested: amount,
                    available,
                },
            }
        }
        I::Reserve {
            available,
            reserved,
            amount,
        } => {
            if amount == 0 || available.checked_add(amount).is_none() {
                return InvalidStep;
            }
            let Some(reserved) = reserved.checked_add(amount) else {
                return CognitionBalanceReservationOverflow;
            };
            Reserved {
                status: "reserved",
                operation: "reserve",
                available,
                reserved,
                reserved_amount: amount,
                settled_amount: 0,
                consumed_amount: 0,
                released_amount: 0,
                refunded_amount: 0,
                compensated_amount: 0,
                net_amount: 0,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::{Decision, Input as I, decide};
    use serde_json::{Value, json};

    fn run(value: Value) -> Decision {
        let bytes = serde_cbor::to_vec(&value).unwrap();
        decide(serde_cbor::from_slice(&bytes).unwrap())
    }

    #[test]
    fn fingerprint_precedes_binding_and_expiry() {
        let check = |saved, bound| {
            decide(I::Fingerprint {
                fingerprint: 11,
                saved,
                bound,
            })
        };
        assert_eq!(check(None, true), ReadDeadline);
        assert_eq!(check(Some(10), true), CognitionIdempotencyConflict);
        assert_eq!(check(Some(11), true), ReadExistingBinding);
        assert_eq!(check(Some(11), false), ReadLease);
    }

    #[test]
    fn replay_does_not_install_a_missing_binding() {
        let requested = 0;
        let check = |saved| decide(I::ExistingBinding { requested, saved });
        assert_eq!(check(None), ReadLease);
        assert_eq!(check(Some(0)), ReadLease);
        assert_eq!(check(Some(1)), CognitionProvisioningBindingConflict);
        let lease = |found| decide(I::Lease { found });
        assert_eq!(lease(false), CognitionIdempotencyLeaseMissing);
        assert_eq!(lease(true), Replay);
    }

    #[test]
    fn deadline_is_inclusive_before_migration() {
        let check = |valid_until, bound| {
            decide(I::Deadline {
                tick: 9,
                valid_until,
                bound,
            })
        };
        assert_eq!(check(Some(8), true), CognitionQuoteExpired);
        assert_eq!(check(Some(9), true), ReadMigrationProvision);
        assert_eq!(check(None, false), DeriveLeaseId);
    }

    #[test]
    fn migration_uses_the_provision_pair_first() {
        let lookup = |pair| decide(I::MigrationProvision { pair });
        assert_eq!(lookup(None), CognitionProvisioningBindingMissing);
        let pair = [6, 5];
        assert_eq!(lookup(Some(pair)), ReadMigrationBalance { pair });
        let check = |found| decide(I::MigrationBalance { found });
        assert_eq!(check(true), DeriveLeaseId);
        assert_eq!(check(false), RemoveLegacy);
    }

    #[test]
    fn prune_only_after_removing_the_last_row() {
        assert_eq!(decide(I::Removed { found: false }), DeriveLeaseId);
        assert_eq!(decide(I::Removed { found: true }), CheckAccountEmpty);
        for empty in [true, false] {
            let action = I::Account { empty };
            assert_eq!(decide(action), MoveAndScan { prune: empty });
        }
    }

    #[test]
    fn collect_only_unbound_matching_leases_before_writing() {
        let target = [6, 5];
        let check = |actual| decide(I::Candidate { target, actual });
        let skip = Next { collect: false };
        assert_eq!(check([6, 4]), skip);
        assert_eq!(check([7, 5]), skip);
        assert_eq!(check(target), ReadCandidateBinding);
        let binding = |found| decide(I::CandidateBinding { found });
        assert_eq!(binding(true), skip);
        assert_eq!(binding(false), Next { collect: true });
        assert_eq!(run(json!({"kind":"end"})), BindThenDeriveLeaseId);
    }

    #[test]
    fn validate_again_after_deriving_the_lease() {
        let expected = [6, 5];
        assert_eq!(decide(I::Derived { bound: true }), ReadProvision);
        let check = |actual| decide(I::Provision { expected, actual });
        assert_eq!(check(None), CognitionProvisioningBindingMissing);
        assert_eq!(check(Some([7, 5])), CognitionProvisioningBindingMismatch);
        assert_eq!(check(Some(expected)), ValidateBalance);
        let row = |found| decide(I::Validated { found });
        assert_eq!(row(false), CognitionProvisioningBalanceMissing);
        assert_eq!(row(true), ReadProvisioned);
    }

    #[test]
    fn never_top_up_a_short_row_from_other_balances() {
        let check = |bound, available| {
            decide(I::Available {
                bound,
                available,
                amount: 100,
            })
        };
        let short = |available| InsufficientBalance {
            available,
            requested: 100,
        };
        assert_eq!(decide(I::Derived { bound: false }), ReadLegacy);
        assert_eq!(check(false, None), short(0));
        assert_eq!(check(true, None), InvalidStep);
        assert_eq!(check(true, Some(99)), short(99));
        assert_eq!(check(true, Some(107)), ReadReserved { available: 7 });
    }

    #[test]
    fn reservation_addition_is_checked() {
        let check = |available, reserved, amount| {
            decide(I::Reserve {
                available,
                reserved,
                amount,
            })
        };
        assert_eq!(check(0, u64::MAX, 1), CognitionBalanceReservationOverflow);
        assert_eq!(check(u64::MAX, 0, 1), InvalidStep);
        assert_eq!(check(0, 0, 0), InvalidStep);
        let out = serde_json::to_value(check(0, u64::MAX - 1, 1)).unwrap();
        assert_eq!(out["reserved"], u64::MAX);
    }

    #[test]
    fn second_reservation_keeps_the_first_seven() {
        let first = run(json!({
            "kind":"reserve","available":100,"reserved":0,"amount":7
        }));
        let row = serde_json::to_value(first).unwrap();
        let debit = run(json!({
            "kind":"available","bound":true,"available":row["available"],"amount":100
        }));
        assert_eq!(debit, ReadReserved { available: 0 });
        let next = serde_json::to_value(debit).unwrap();
        let result = run(json!({
            "kind":"reserve","available":next["available"],"reserved":row["reserved"],"amount":100
        }));
        assert_eq!(
            serde_json::to_value(result).unwrap(),
            json!({
                "kind":"reserved","operation":"reserve","status":"reserved",
                "available":0,"reserved":107,"reserved_amount":100,"settled_amount":0,
                "consumed_amount":0,"released_amount":0,"refunded_amount":0,
                "compensated_amount":0,"net_amount":0
            })
        );
    }

    #[test]
    fn absence_is_explicit_and_extra_authority_is_rejected() {
        let mut row = json!({"kind":"existing_binding","requested":0});
        assert!(serde_json::from_value::<I>(row.clone()).is_err());
        row["saved"] = Value::Null;
        assert_eq!(run(row.clone()), ReadLease);
        row["authorized"] = json!(true);
        assert!(serde_json::from_value::<I>(row).is_err());
        let extra = json!({"kind":"end","extra":1});
        assert!(serde_json::from_value::<I>(extra).is_err());
    }
}
