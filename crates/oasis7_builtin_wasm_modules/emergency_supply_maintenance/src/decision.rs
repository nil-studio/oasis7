//! RefreshEvidence and Close share an authorization but have different
//! authority requirements. Use exact per-frame equality keys and reread
//! the staged need balance on *every* allocation, including zero amounts.
//! Host binds governance, actor, argument IDs, ordered cursors and the paid
//! snapshot. Missing required history or any read, VM, cancellation or
//! budget error aborts the frame. Never turn these into a business denial.
//! Discard the entire staged release on failure. No activation rights.
use serde::{Deserialize, Serialize};

type Key = u64;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Refresh,
    Close,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Authorization {
    active: bool,
    provider: Key,
    expires: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Evidence {
    lineage: Key,
    #[serde(deserialize_with = "Option::deserialize")]
    last_start: Option<u64>,
}

impl Evidence {
    fn end(&self) -> Option<u64> {
        self.last_start?.checked_add(60)
    }
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Begin {
        operation: Operation,
        actor: Key,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        authorization: Option<Authorization>,
    },
    Replacement { present: bool },
    // After emergency.supply_evidence returns Valid (either recovered flag).
    Validated {
        authorization_region: Key,
        new_region: Key,
        old: Evidence,
        new: Evidence,
    },
    // Only the business result of emergency.supply_authorization Execute,
    // including recovery, overflow, current sources and freshness.
    Activity { active: bool },
    Batch { target: Key, authorization: Key },
    Allocation { reserved: i64, quantity: i64 },
    Refund { provider_electricity: i64, remaining: i64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Inactive,
    MissingAuthority,
    ReadReplacement,
    InvalidEvidence,
    ValidateObservations { require_shortage: bool },
    ScopeMismatch,
    ReplaceEvidence,
    CheckActivity,
    ScanBatches,
    NextBatch,
    ScanAllocations,
    InvalidHistory,
    Release { reserved: i64, allocation: i64 },
    NumericOverflow,
    Close { electricity: i64, active: bool, remaining: i64 },
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Begin { authorization: None, .. } => Inactive,
        Input::Begin { operation, actor, now, authorization: Some(a) } => {
            if !a.active {
                return MissingAuthority;
            }
            match operation {
                Operation::Refresh if actor == a.provider && now < a.expires => ReadReplacement,
                Operation::Refresh => MissingAuthority,
                Operation::Close if actor == a.provider => ScanBatches,
                Operation::Close => CheckActivity,
            }
        }
        Input::Replacement { present: false } => InvalidEvidence,
        Input::Replacement { present: true } => ValidateObservations { require_shortage: false },
        Input::Validated { authorization_region, new_region, old, new } => {
            if new_region != authorization_region || new.lineage != old.lineage
                || new.end() <= old.end()
            {
                ScopeMismatch
            } else {
                ReplaceEvidence
            }
        }
        Input::Activity { active: true } => MissingAuthority,
        Input::Activity { active: false } => ScanBatches,
        Input::Batch { target, authorization } => {
            if target == authorization { ScanAllocations } else { NextBatch }
        }
        Input::Allocation { reserved, quantity } => {
            // Unlike the native -=, impossible arithmetic must not wrap.
            match reserved.checked_sub(quantity) {
                Some(reserved) => Release { reserved, allocation: 0 },
                None => InvalidHistory,
            }
        }
        Input::Refund { provider_electricity, remaining } => {
            // checked_resource_add_v1 tests the final balance even on zero.
            if remaining < 0 {
                return NumericOverflow;
            }
            match provider_electricity.checked_add(remaining) {
                Some(electricity) if electricity >= 0 => Close {
                    electricity, active: false, remaining: 0,
                },
                _ => NumericOverflow,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Authorization, Decision::*, Evidence, Input::*, Operation, decide};

    fn begin(operation: Operation, active: bool, actor: u64, now: u64) -> super::Decision {
        decide(Begin {
            operation, actor, now,
            authorization: Some(Authorization { active, provider: 7, expires: 480 }),
        })
    }

    #[test]
    fn absent_and_inactive_are_distinct() {
        for operation in [Operation::Refresh, Operation::Close] {
            assert_eq!(decide(Begin { operation, actor: 7, now: 0, authorization: None }), Inactive);
        }
        assert_eq!(begin(Operation::Refresh, false, 7, 0), MissingAuthority);
        assert_eq!(begin(Operation::Close, false, 7, 500), MissingAuthority);
    }

    #[test]
    fn refresh_does_not_require_start_or_shortage() {
        use Operation::Refresh;
        assert_eq!(begin(Refresh, true, 7, 0), ReadReplacement);
        assert_eq!(begin(Refresh, true, 7, 479), ReadReplacement);
        assert_eq!(begin(Refresh, true, 7, 480), MissingAuthority);
        assert_eq!(begin(Refresh, true, 6, 1), MissingAuthority);
        assert_eq!(decide(Replacement { present: false }), InvalidEvidence);
        assert_eq!(decide(Replacement { present: true }),
                   ValidateObservations { require_shortage: false });
    }

    #[test]
    fn region_from_authorization_and_lineage_from_old_evidence() {
        let check = |new_region, lineage, last_start, prior| decide(Validated {
            authorization_region: 1, new_region,
            old: Evidence { lineage: 3, last_start: prior },
            new: Evidence { lineage, last_start },
        });
        assert_eq!(check(2, 3, Some(120), Some(60)), ScopeMismatch);
        assert_eq!(check(1, 4, Some(120), Some(60)), ScopeMismatch);
        assert_eq!(check(1, 3, Some(60), Some(60)), ScopeMismatch);
        assert_eq!(check(1, 3, Some(0), Some(60)), ScopeMismatch);
        assert_eq!(check(1, 3, Some(120), Some(60)), ReplaceEvidence);
        assert_eq!(check(1, 3, Some(120), None), ReplaceEvidence);
        assert_eq!(check(1, 3, Some(120), Some(u64::MAX)), ReplaceEvidence);
    }

    #[test]
    fn only_nonprovider_needs_current_activity_check() {
        assert_eq!(begin(Operation::Close, true, 7, 1), ScanBatches);
        assert_eq!(begin(Operation::Close, true, 7, 480), ScanBatches);
        assert_eq!(begin(Operation::Close, true, 8, 1), CheckActivity);
        assert_eq!(begin(Operation::Close, true, 8, 480), CheckActivity);
        assert_eq!(decide(Activity { active: true }), MissingAuthority);
        assert_eq!(decide(Activity { active: false }), ScanBatches);
    }

    #[test]
    fn release_each_matching_batch_against_staged_balance() {
        assert_eq!(decide(Batch { target: 1, authorization: 2 }), NextBatch);
        assert_eq!(decide(Batch { target: 1, authorization: 1 }), ScanAllocations);
        let release = |reserved, quantity| decide(Allocation { reserved, quantity });
        let Release { reserved, allocation } = release(11, 6) else { panic!() };
        assert_eq!((reserved, allocation), (5, 0));
        assert_eq!(release(reserved, 5), Release { reserved: 0, allocation: 0 });
        assert_eq!(release(5, 0), Release { reserved: 5, allocation: 0 });
        assert_eq!(release(i64::MIN, 1), InvalidHistory);
    }

    #[test]
    fn refund_checks_legacy_negative_final_balance_and_overflow() {
        let check = |provider_electricity, remaining| decide(Refund { provider_electricity, remaining });
        let closed = |electricity| Close { electricity, active: false, remaining: 0 };
        assert_eq!(check(4, -1), NumericOverflow);
        assert_eq!(check(i64::MAX, 1), NumericOverflow);
        assert_eq!(check(-2, 1), NumericOverflow);
        assert_eq!(check(-2, 2), closed(0));
        assert_eq!(check(1, 0), closed(1));
        assert_eq!(check(3, 7), closed(10));
    }
}
