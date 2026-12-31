//! One private step of validate_industrial_output_capacity. The host binds
//! the root, read point, paid cursors and preceding decisions. It owns the
//! ordered scratch table, ledger reads, conservation and publication.
//! Both scans visit products before byproducts. Finish the entire scope
//! pass before opening the first material in raw string order.
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Product {
        amount: i64,
    },
    Accumulate {
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<u64>,
        quantity: u64,
    },
    Scope {
        distinct_materials: u64,
        capacities: u64,
    },
    ScopeKey {
        present: bool,
        last: bool,
    },
    Capacity {
        capacity: u64,
    },
    Balance {
        #[serde(deserialize_with = "Option::deserialize")]
        balance: Option<i64>,
    },
    // Full ledger wire values. Compare the embedded job ID, never the
    // outer map key. Start excludes nothing, completion excludes itself.
    Job {
        destination: String,
        output_ledger: String,
        job_id: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        exclude_job: Option<u64>,
    },
    Stack {
        material: String,
        candidate: String,
    },
    Pending {
        committed: u64,
        amount: i64,
    },
    Fit {
        capacity: u64,
        committed: u64,
        incoming: u64,
        last: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    QuantityInvalid,
    QuantityOverflow,
    ReadIncoming { quantity: u64 },
    StoreIncoming { total: u64 },
    ScopeMismatch,
    ReadScopeKey,
    ReadCapacity,
    CapacityInvalid,
    ReadBalance,
    BalanceInvalid,
    ScanJobs { committed: u64 },
    NextJob,
    ScanStacks,
    NextStack,
    ReadPendingAmount,
    StoreCommitted { total: u64 },
    CapacityUnavailable,
    Admit,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        // Reject bad quantities before touching even the scratch table.
        Input::Product { amount } if amount <= 0 => QuantityInvalid,
        Input::Product { amount } => ReadIncoming {
            quantity: amount as u64,
        },
        Input::Accumulate { quantity: 0, .. } => QuantityInvalid,
        Input::Accumulate { prior, quantity } => match prior.unwrap_or(0).checked_add(quantity) {
            Some(total) => StoreIncoming { total },
            None => QuantityOverflow,
        },
        Input::Scope {
            distinct_materials,
            capacities,
        } if distinct_materials != capacities => ScopeMismatch,
        Input::Scope {
            distinct_materials: 0,
            ..
        } => Admit,
        Input::Scope { .. } => ReadScopeKey,
        Input::ScopeKey { present: false, .. } => ScopeMismatch,
        Input::ScopeKey { last: true, .. } => ReadCapacity,
        Input::ScopeKey { .. } => ReadScopeKey,
        Input::Capacity { capacity: 0 } => CapacityInvalid,
        Input::Capacity { .. } => ReadBalance,
        Input::Balance { balance } => match u64::try_from(balance.unwrap_or(0)) {
            Ok(committed) => ScanJobs { committed },
            Err(_) => BalanceInvalid,
        },
        Input::Job {
            destination,
            output_ledger,
            job_id,
            exclude_job,
        } => {
            if destination == output_ledger && Some(job_id) != exclude_job {
                ScanStacks
            } else {
                NextJob
            }
        }
        Input::Stack {
            material,
            candidate,
        } if material == candidate => ReadPendingAmount,
        Input::Stack { .. } => NextStack,
        // No early capacity check. Even a full ledger must visit later
        // matching stacks, which can still fail quantity validation.
        Input::Pending { amount, .. } if amount <= 0 => QuantityInvalid,
        Input::Pending { committed, amount } => match committed.checked_add(amount as u64) {
            Some(total) => StoreCommitted { total },
            None => QuantityOverflow,
        },
        Input::Fit {
            capacity,
            committed,
            incoming,
            last,
        } => match committed.checked_add(incoming) {
            // Unlike intermediate overflow, final overflow means no room.
            Some(total) if total <= capacity && last => Admit,
            Some(total) if total <= capacity => ReadCapacity,
            _ => CapacityUnavailable,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{Decision::*, Input::*, decide};

    #[test]
    fn products_and_byproducts_share_one_checked_sum_per_exact_key() {
        for amount in [i64::MIN, -1, 0] {
            assert_eq!(decide(Product { amount }), QuantityInvalid);
        }
        let quantity = i64::MAX as u64;
        assert_eq!(decide(Product { amount: i64::MAX }), ReadIncoming { quantity });
        let add = |prior, quantity| decide(Accumulate { prior, quantity });
        assert_eq!(add(None, 4), StoreIncoming { total: 4 });
        assert_eq!(add(Some(4), 3), StoreIncoming { total: 7 });
        let almost = u64::MAX - 1;
        assert_eq!(add(Some(quantity), quantity), StoreIncoming { total: almost });
        assert_eq!(add(Some(almost), 2), QuantityOverflow);
        assert_eq!(add(Some(almost), 0), QuantityInvalid);
    }

    #[test]
    fn finish_all_key_lookups_before_reading_any_capacity() {
        let count = |distinct_materials, capacities| {
            decide(Scope {
                distinct_materials,
                capacities,
            })
        };
        assert_eq!(count(0, 0), Admit);
        assert_eq!(count(0, 1), ScopeMismatch);
        assert_eq!(count(2, 1), ScopeMismatch);
        assert_eq!(count(2, 2), ReadScopeKey);
        let lookup = |present, last| decide(ScopeKey { present, last });
        assert_eq!(lookup(true, false), ReadScopeKey);
        assert_eq!(lookup(false, true), ScopeMismatch);
        assert_eq!(lookup(true, true), ReadCapacity);
        assert_eq!(decide(Capacity { capacity: 0 }), CapacityInvalid);
        assert_eq!(decide(Capacity { capacity: 1 }), ReadBalance);
    }

    #[test]
    fn absent_is_zero_but_negative_balance_is_not_spare_room() {
        let check = |balance| decide(Balance { balance });
        assert_eq!(check(None), ScanJobs { committed: 0 });
        assert_eq!(check(Some(5)), ScanJobs { committed: 5 });
        assert_eq!(check(Some(-1)), BalanceInvalid);
    }

    #[test]
    fn completion_excludes_only_its_own_job_on_the_exact_ledger() {
        let job = |ledger: &str, exclude_job| {
            decide(Job {
                destination: "site:mill".into(),
                output_ledger: ledger.into(),
                job_id: 8,
                exclude_job,
            })
        };
        assert_eq!(job("factory:mill", None), NextJob);
        assert_eq!(job("site:mill", None), ScanStacks);
        assert_eq!(job("site:mill", Some(8)), NextJob);
        assert_eq!(job("site:mill", Some(9)), ScanStacks);
        let stack = |value: &str| {
            decide(Stack {
                material: "Ore".into(),
                candidate: value.into(),
            })
        };
        assert_eq!(stack("ore"), NextStack);
        assert_eq!(stack("Ore "), NextStack);
        assert_eq!(stack("Ore"), ReadPendingAmount);
    }

    #[test]
    fn full_ledger_still_checks_pending_amounts_before_final_fit() {
        let add = |committed, amount| decide(Pending { committed, amount });
        assert_eq!(add(12, 1), StoreCommitted { total: 13 });
        assert_eq!(add(13, -1), QuantityInvalid);
        assert_eq!(add(u64::MAX, 0), QuantityInvalid);
        assert_eq!(add(u64::MAX, 1), QuantityOverflow);
        let check = |capacity, committed, incoming, last| {
            decide(Fit {
                capacity,
                committed,
                incoming,
                last,
            })
        };
        assert_eq!(check(10, 7, 3, false), ReadCapacity);
        assert_eq!(check(10, 7, 3, true), Admit);
        assert_eq!(check(10, 8, 3, false), CapacityUnavailable);
        assert_eq!(check(u64::MAX, u64::MAX, 1, true), CapacityUnavailable);
    }

    #[test]
    fn require_explicit_exclusion_and_balance_even_when_absent() {
        use serde_json::{from_value, json};
        let job = json!({
            "kind": "job",
            "destination": "world",
            "output_ledger": "world",
            "job_id": 0
        });
        assert!(from_value::<super::Input>(job).is_err());
        let missing = json!({"kind": "balance"});
        assert!(from_value::<super::Input>(missing).is_err());
        let absent = json!({"kind": "balance", "balance": null});
        assert_eq!(decide(from_value(absent).unwrap()), ScanJobs { committed: 0 });
        let late = json!({"kind": "capacity", "capacity": 7, "balance": 0});
        assert!(from_value::<super::Input>(late).is_err());
    }
}
