//! Read-only SC32 owner quote shared by the runtime and state projection.
//! Bind to one authenticated snapshot, subject, payer pair and clock. Slots
//! are capability units, electricity and data. Keep authorization, stock
//! reads and all charges on the host. Never turn a failed read into null.
//! A missing explicit payer cannot fall through to the artifact owner.
//!
//! Upstream refers to the original reason/action pair on this request.
//! Detail is a reference to the exact nonempty trimmed observation. Neither
//! string nor owner identity crosses this boundary. Run Catalog separately
//! after validating the initial quote and validate the final view again.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Unknown,
    Insufficient,
    Degraded,
    Affordable,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Upstream,
    CapabilityBudgetAccountUnproven,
    ResourcePayerStockUnproven,
    CapabilityBudgetInsufficient,
    ResourceElectricityInsufficient,
    ResourceDataInsufficient,
    ResourceElectricityAndDataInsufficient,
    CapabilityBudgetAndResourceInsufficient,
    AuxiliaryObservationDegraded,
    BudgetAndResourcesSufficient,
    CatalogSnapshotUnprovenOrStale,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Quote {
    quoted: [i64; 3],
    remaining: [Option<i64>; 3],
    shortfalls: [i64; 3],
    status: Status,
    reason: Reason,
    detail: bool,
    until: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Derive {
        quoted: [i64; 3],
        remaining: [Option<i64>; 3],
        payer: bool,
        upstream: bool,
        detail: bool,
        tick: u64,
        until: u64,
    },
    Catalog {
        quote: Quote,
        tick: u64,
        stale: bool,
        catalog_until: u64,
    },
}

impl Quote {
    fn unknown(self, tick: u64, reason: Reason) -> Self {
        Self {
            status: Status::Unknown,
            reason,
            shortfalls: [0; 3],
            detail: false,
            until: if self.until < tick { 0 } else { self.until },
            ..self
        }
    }
}

pub fn decide(input: Input) -> Quote {
    use self::Reason::*;
    match input {
        Input::Catalog {
            mut quote,
            tick,
            stale,
            catalog_until,
        } => {
            if stale {
                return quote.unknown(tick, CatalogSnapshotUnprovenOrStale);
            }
            quote.until = quote.until.min(catalog_until);
            quote
        }
        Input::Derive {
            quoted,
            remaining,
            payer,
            upstream,
            detail,
            tick,
            until,
        } => {
            let mut quote = Quote {
                quoted: quoted.map(|v| v.max(0)),
                remaining: remaining.map(|v| v.map(|n| n.max(0))),
                shortfalls: [0; 3],
                status: Status::Affordable,
                reason: BudgetAndResourcesSufficient,
                detail,
                until,
            };
            if upstream {
                return quote.unknown(tick, Upstream);
            }
            let ledgers = if payer { 3 } else { 1 };
            for i in 0..ledgers {
                let Some(stock) = quote.remaining[i] else {
                    let reason = if i == 0 {
                        CapabilityBudgetAccountUnproven
                    } else {
                        ResourcePayerStockUnproven
                    };
                    return quote.unknown(tick, reason);
                };
                quote.shortfalls[i] = (quote.quoted[i] - stock).max(0);
            }
            if quote.shortfalls != [0; 3] {
                quote.status = Status::Insufficient;
                quote.reason = match quote.shortfalls {
                    [_, 0, 0] => CapabilityBudgetInsufficient,
                    [0, _, 0] => ResourceElectricityInsufficient,
                    [0, 0, _] => ResourceDataInsufficient,
                    [0, _, _] => ResourceElectricityAndDataInsufficient,
                    _ => CapabilityBudgetAndResourceInsufficient,
                };
            } else if detail {
                quote.status = Status::Degraded;
                quote.reason = AuxiliaryObservationDegraded;
            }
            quote
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Input, Quote, Reason::*, Status, decide};
    use serde_json::json;

    fn classify(remaining: [Option<i64>; 3], payer: bool, detail: bool) -> Quote {
        decide(Input::Derive {
            quoted: [5, 6, 7],
            remaining,
            payer,
            upstream: false,
            detail,
            tick: 9,
            until: 12,
        })
    }

    #[test]
    fn unproven_stock_clears_even_an_already_known_budget_gap() {
        let q = classify([None; 3], true, true);
        assert_eq!(q.reason, CapabilityBudgetAccountUnproven);
        for r in [[Some(1), None, Some(2)], [Some(1), Some(1), None]] {
            let q = classify(r, true, true);
            assert_eq!(q.reason, ResourcePayerStockUnproven);
            assert_eq!(q.status, Status::Unknown);
            assert_eq!(q.shortfalls, [0; 3]);
            assert!(!q.detail);
            assert_eq!(q.until, 12);
        }
    }

    #[test]
    fn no_resource_payer_means_only_capability_units_are_due() {
        let q = classify([Some(5), None, None], false, false);
        assert_eq!(q.status, Status::Affordable);
        assert_eq!(q.quoted, [5, 6, 7]);
        assert_eq!(q.shortfalls, [0; 3]);
        let q = classify([Some(5), None, None], false, true);
        assert_eq!(q.status, Status::Degraded);
        assert_eq!(q.reason, AuxiliaryObservationDegraded);
    }

    #[test]
    fn all_nonempty_shortfall_masks_take_priority_over_degradation() {
        for (mask, reason) in [
            (1, CapabilityBudgetInsufficient),
            (2, ResourceElectricityInsufficient),
            (3, CapabilityBudgetAndResourceInsufficient),
            (4, ResourceDataInsufficient),
            (5, CapabilityBudgetAndResourceInsufficient),
            (6, ResourceElectricityAndDataInsufficient),
            (7, CapabilityBudgetAndResourceInsufficient),
        ] {
            let stocks = [1, 2, 4].map(|bit| Some(if mask & bit != 0 { 1 } else { 9 }));
            let q = classify(stocks, true, true);
            assert_eq!((q.status, q.reason), (Status::Insufficient, reason));
            assert!(q.detail);
        }
    }

    #[test]
    fn clamp_before_subtracting_across_both_signed_extremes() {
        let q = decide(Input::Derive {
            quoted: [i64::MAX, i64::MIN, 0],
            remaining: [Some(i64::MIN), Some(i64::MAX), Some(0)],
            payer: true,
            upstream: false,
            detail: false,
            tick: 10,
            until: 9,
        });
        assert_eq!(q.quoted, [i64::MAX, 0, 0]);
        assert_eq!(q.remaining[0], Some(0));
        assert_eq!(q.shortfalls, [i64::MAX, 0, 0]);
        assert_eq!(q.until, 9);
    }

    #[test]
    fn upstream_precedes_absence_and_only_expired_unknowns_clear_the_tick() {
        for until in [8, 9] {
            let q = decide(Input::Derive {
                quoted: [0; 3],
                remaining: [None; 3],
                payer: true,
                upstream: true,
                detail: true,
                tick: 9,
                until,
            });
            assert_eq!(q.reason, Upstream);
            assert_eq!(q.until, if until == 8 { 0 } else { 9 });
        }
    }

    #[test]
    fn catalog_override_is_separate_from_derivation() {
        let quote = classify([Some(0); 3], true, true);
        let apply = |tick, stale| {
            decide(Input::Catalog {
                quote,
                tick,
                stale,
                catalog_until: 10,
            })
        };
        assert_eq!(apply(9, false).until, 10);
        assert_eq!(apply(9, true).until, 12);
        let stale = apply(13, true);
        assert_eq!(stale.reason, CatalogSnapshotUnprovenOrStale);
        assert_eq!(stale.shortfalls, [0; 3]);
        assert!(!stale.detail);
        assert_eq!(stale.until, 0);
    }

    #[test]
    fn catalog_never_revives_zero_or_preserves_a_stale_unknown_reason() {
        let mut quote = classify([None; 3], true, false);
        assert_eq!(quote.reason, CapabilityBudgetAccountUnproven);
        quote.until = 0;
        for stale in [false, true] {
            let result = decide(Input::Catalog {
                quote,
                tick: 9,
                stale,
                catalog_until: 11,
            });
            assert_eq!(result.until, 0);
            assert_eq!(result.status, Status::Unknown);
            let reason = if stale {
                CatalogSnapshotUnprovenOrStale
            } else {
                CapabilityBudgetAccountUnproven
            };
            assert_eq!(result.reason, reason);
        }
    }

    #[test]
    fn wire_requires_separate_ledgers_and_rejects_extra_payer_fields() {
        let mut action = json!({
            "kind":"derive","quoted":[5,6,7],"remaining":[5,6,7],
            "payer":true,"upstream":false,"detail":false,"tick":9,"until":12
        });
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        assert_eq!(result.status, Status::Affordable);
        action["remaining"] = json!([5, 6]);
        assert!(serde_json::from_value::<Input>(action.clone()).is_err());
        action["remaining"] = json!([5, 6, 7]);
        action["owner"] = json!(1);
        assert!(serde_json::from_value::<Input>(action).is_err());
    }
}
