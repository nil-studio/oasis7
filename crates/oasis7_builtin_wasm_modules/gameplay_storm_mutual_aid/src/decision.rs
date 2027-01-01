//! One paid snapshot, one row per call. Bind steps to the exact prior result,
//! raw identifiers, original Rust BTreeMap order and unscaled OC units. Host
//! owns authentication, proof and lineage verification, receipt validation,
//! conservation, journal replay and atomic publication. Never infer absence
//! from a failed read. InvalidStep invalidates the whole transaction.
//!
//! Preserve the adapter's account lookup even on contribution retry. Fresh
//! claims pass its SC32 and beacon proof checks before entering the ledger.
//! Start gates the ledger. Before the first index use native semantic_fp JSON,
//! which omits current time and available balances. Compare only the matching
//! operation's fingerprint. Replay returns the original result without writes.
//!
//! Funding is the standalone liquid OC eligibility rule for all three
//! coordination escrows. Eligible locks nothing by itself. For storm
//! contributions reread the pool after funding. Use Add for every value
//! starting at the locked amount, validate the lock receipt, then Add to the
//! principal and record it. Claims scan all verified losses starting at the
//! new loss, then Add to that claimant. Insert pool lineage, global lineage,
//! then request. Never filter or trim any key when storing or matching.
//!
//! At close Add all contributions from zero. For each distribution, scan all
//! weights from zero before Allocate, even with an empty pot. Retain positive
//! rows only. PayFull copies those rows. Otherwise Share every retained row,
//! using the raw principal lexical rank as ordinal. Store even zero floors.
//! Merge ascending rank keys globally before Dust and increment the first
//! N entries. Keep the map in raw key order. After Prorate surplus is zero.
//! Route claims surplus back through the same algorithm on contributions.
//! Sum payout then refund maps before Receipt. Settle the pool, store receipt
//! then result. Transfer payouts before refunds. Neither mints resources.
use serde::{Deserialize, Deserializer, Serialize, Serializer};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Oc(u128);

impl<'de> Deserialize<'de> for Oc {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        if s.len() > 39
            || (s.len() > 1 && s.starts_with('0'))
            || !s.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(serde::de::Error::custom("noncanonical OC"));
        }
        s.parse().map(Oc).map_err(serde::de::Error::custom)
    }
}

impl Serialize for Oc {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(&self.0)
    }
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Contribute,
    Claim,
    Settle,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Table {
    Claims,
    Settlements,
    Receipts,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Request,
    Pool,
    Region,
    Contributor,
    Claimant,
    Lineage,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Terms {
    region: u64,
    opens: u64,
    closes: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Start {
        active: bool,
        op: Op,
    },
    Index {
        op: Op,
        table: Table,
        found: bool,
    },
    Retry {
        same: bool,
    },
    Identifier {
        op: Op,
        field: Field,
        blank: bool,
    },
    Window {
        opens: u64,
        closes: u64,
        now: u64,
    },
    Existing {
        requested: Terms,
        stored: Terms,
    },
    Funding {
        attempted: Oc,
        requested: Oc,
        liquid: Oc,
        restricted: Oc,
        held: Oc,
    },
    Loss {
        verified: Oc,
    },
    Lineage {
        consumed: bool,
    },
    Pool {
        op: Op,
        found: bool,
    },
    Status {
        op: Op,
        settled: bool,
    },
    Close {
        now: u64,
        closes: u64,
    },
    Add {
        total: Oc,
        amount: Oc,
    },
    Weight {
        blank: bool,
        total: Oc,
        amount: Oc,
    },
    Allocate {
        pot: Oc,
        total: Oc,
    },
    Share {
        pot: Oc,
        total: Oc,
        amount: Oc,
        ordinal: u64,
        distributed: Oc,
    },
    Dust {
        pot: Oc,
        distributed: Oc,
        host32: bool,
    },
    Bonus {
        left: u64,
        prior: Oc,
    },
    Surplus {
        refund: bool,
        amount: Oc,
    },
    Receipt {
        pool_blank: bool,
        payout: Oc,
        refund: Oc,
    },
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidStep,
    LegacyRuleModeDisabled,
    Fingerprint {
        first: Table,
    },
    ReadIndex {
        table: Table,
    },
    Compare,
    Replay,
    SemanticConflict,
    ReadId {
        field: Field,
    },
    InvalidIdentifier,
    ReadWindow,
    InvalidTimeWindow,
    ReadPool,
    ReadTerms,
    ReadStatus,
    ReadFunding,
    EscrowNotFound,
    EscrowNotOpen,
    EscrowNotExpired,
    RestrictedBalanceNotEligibleForEscrow,
    InvalidEscrowAmount,
    InsufficientLiquidOc,
    Eligible {
        locked: Oc,
    },
    ReadLoss,
    ReadGlobalLineage,
    DuplicateStormReceiptLineage,
    ScanLosses,
    ReadClose,
    SumContributions,
    ArithmeticOverflow,
    Sum {
        total: Oc,
    },
    Skip,
    Retain {
        total: Oc,
    },
    PayNone {
        surplus: Oc,
    },
    PayFull {
        surplus: Oc,
    },
    Prorate,
    Floor {
        amount: Oc,
        distributed: Oc,
        rank: (String, u64),
    },
    IncrementFirst {
        count: u64,
    },
    Update {
        amount: Oc,
        left: u64,
    },
    ScanRefunds {
        pot: Oc,
    },
    SumPayoutsThenRefunds,
    SettlementReceipt {
        locked_in_oc: Oc,
        payout_out_oc: Oc,
        refunded_out_oc: Oc,
    },
}

// Preconditions: 0 < a < d, 0 < b <= d. Each prefix quotient is at most a.
// Reduce each doubling and addition before it could overflow a u128.
fn floor_rem(a: u128, b: u128, d: u128) -> (u128, u128) {
    if let Some(product) = a.checked_mul(b) {
        return (product / d, product % d);
    }
    let (mut q, mut r) = (0u128, 0u128);
    for bit in (0..128).rev() {
        q <<= 1;
        if r >= d - r {
            r -= d - r;
            q += 1;
        } else {
            r += r;
        }
        if b >> bit & 1 != 0 {
            if r >= d - a {
                r -= d - a;
                q += 1;
            } else {
                r += a;
            }
        }
    }
    (q, r)
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Field::*;
    use self::Input as I;
    use self::Op::*;
    use self::Table::*;
    match input {
        I::Start { active: false, .. } => LegacyRuleModeDisabled,
        I::Start { op, .. } => Fingerprint {
            first: match op {
                Contribute | Claim => Claims,
                Settle => Settlements,
            },
        },
        I::Index { op, table, found } => {
            if found {
                return match (op, table) {
                    (Contribute, Receipts) | (Claim, Claims) | (Settle, Settlements) => Compare,
                    _ => SemanticConflict,
                };
            }
            let table = match (op, table) {
                (Contribute, Claims) | (Claim, Receipts) => Settlements,
                (Contribute, Settlements) | (Claim, Claims) | (Settle, Settlements) => Receipts,
                (Settle, Receipts) => Claims,
                _ => return ReadId { field: Request },
            };
            ReadIndex { table }
        }
        I::Retry { same: true } => Replay,
        I::Retry { same: false } => SemanticConflict,
        I::Identifier { blank: true, .. } => InvalidIdentifier,
        I::Identifier { op, field, .. } => match (op, field) {
            (Contribute, Request) => ReadId { field: Pool },
            (Contribute, Pool) => ReadId { field: Region },
            (Contribute, Region) => ReadId { field: Contributor },
            (Contribute, Contributor) => ReadWindow,
            (Claim, Request) => ReadId { field: Claimant },
            (Claim, Claimant) => ReadId { field: Lineage },
            (Claim, Lineage) => ReadLoss,
            (Settle, Request) => ReadPool,
            _ => InvalidStep,
        },
        I::Window { opens, closes, now } => {
            if closes <= opens {
                InvalidTimeWindow
            } else if now < opens || now >= closes {
                EscrowNotOpen
            } else {
                ReadPool
            }
        }
        I::Pool { op, found } => match (op, found) {
            (Contribute, false) => ReadFunding,
            (Contribute, true) => ReadTerms,
            (_, false) => EscrowNotFound,
            (_, true) => ReadStatus,
        },
        I::Existing { requested, stored } => {
            if stored.region != requested.region
                || stored.opens != requested.opens
                || stored.closes != requested.closes
            {
                SemanticConflict
            } else {
                ReadStatus
            }
        }
        I::Status { settled: true, .. } => EscrowNotOpen,
        I::Status { op, .. } => match op {
            Contribute => ReadFunding,
            Claim => ScanLosses,
            Settle => ReadClose,
        },
        I::Funding {
            attempted,
            requested,
            liquid,
            restricted,
            held,
        } => {
            if attempted.0 != 0 {
                return RestrictedBalanceNotEligibleForEscrow;
            }
            if requested.0 == 0 {
                return InvalidEscrowAmount;
            }
            if requested.0 <= liquid.0 {
                return Eligible { locked: requested };
            }
            let combined = liquid.0.saturating_add(restricted.0).saturating_add(held.0);
            if combined >= requested.0 {
                RestrictedBalanceNotEligibleForEscrow
            } else {
                InsufficientLiquidOc
            }
        }
        I::Loss { verified: Oc(0) } => InvalidEscrowAmount,
        I::Loss { .. } => ReadGlobalLineage,
        I::Lineage { consumed: true } => DuplicateStormReceiptLineage,
        I::Lineage { consumed: false } => ReadPool,
        I::Close { now, closes } if now < closes => EscrowNotExpired,
        I::Close { .. } => SumContributions,
        I::Add { total, amount } => match total.0.checked_add(amount.0) {
            Some(n) => Sum { total: Oc(n) },
            None => ArithmeticOverflow,
        },
        I::Weight { blank: true, .. } => InvalidIdentifier,
        I::Weight { amount: Oc(0), .. } => Skip,
        I::Weight { amount, total, .. } => match total.0.checked_add(amount.0) {
            Some(n) => Retain { total: Oc(n) },
            None => ArithmeticOverflow,
        },
        I::Allocate { pot, total } => {
            if total.0 == 0 || pot.0 == 0 {
                PayNone { surplus: pot }
            } else if total.0 <= pot.0 {
                PayFull {
                    surplus: Oc(pot.0 - total.0),
                }
            } else {
                Prorate
            }
        }
        I::Share {
            pot,
            total,
            amount,
            ordinal,
            distributed,
        } => {
            if pot.0 == 0 || pot.0 >= total.0 || amount.0 == 0 || amount.0 > total.0 {
                return InvalidStep;
            }
            let (q, rem) = floor_rem(pot.0, amount.0, total.0);
            let Some(sum) = distributed.0.checked_add(q) else {
                return ArithmeticOverflow;
            };
            Floor {
                amount: Oc(q),
                distributed: Oc(sum),
                rank: (format!("{:039}", u128::MAX - rem), ordinal),
            }
        }
        I::Dust {
            pot,
            distributed,
            host32,
        } => {
            let Some(rest) = pot.0.checked_sub(distributed.0) else {
                return ArithmeticOverflow;
            };
            let max = if host32 {
                u64::from(u32::MAX)
            } else {
                u64::MAX
            };
            if rest > u128::from(max) {
                return ArithmeticOverflow;
            }
            IncrementFirst { count: rest as u64 }
        }
        I::Bonus { left: 0, .. } => InvalidStep,
        I::Bonus { left, prior } => match prior.0.checked_add(1) {
            Some(n) => Update {
                amount: Oc(n),
                left: left - 1,
            },
            None => ArithmeticOverflow,
        },
        I::Surplus { amount: Oc(0), .. } => SumPayoutsThenRefunds,
        I::Surplus { refund: true, .. } => ArithmeticOverflow,
        I::Surplus { amount, .. } => ScanRefunds { pot: amount },
        I::Receipt {
            pool_blank: true, ..
        } => InvalidIdentifier,
        I::Receipt { payout, refund, .. } => SettlementReceipt {
            locked_in_oc: Oc(0),
            payout_out_oc: payout,
            refunded_out_oc: refund,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::Decision::*;
    use super::Input as I;
    use super::Op::*;
    use super::Table::*;
    use super::*;
    use serde_json::json;

    #[test]
    fn only_own_hits_compare_and_settlement_replays_before_escrow() {
        let index = |op, table, found| decide(I::Index { op, table, found });
        assert_eq!(index(Contribute, Claims, true), SemanticConflict);
        assert_eq!(index(Contribute, Receipts, true), Compare);
        assert_eq!(index(Claim, Claims, true), Compare);
        assert_eq!(index(Settle, Settlements, true), Compare);
        let next = ReadIndex { table: Receipts };
        assert_eq!(index(Settle, Settlements, false), next);
        assert_eq!(index(Settle, Receipts, true), SemanticConflict);
        assert_eq!(decide(I::Retry { same: true }), Replay);
        assert_eq!(decide(I::Retry { same: false }), SemanticConflict);
    }

    #[test]
    fn funding_rejects_attempts_before_zero_and_classifies_shortfalls() {
        let fund = |attempted, requested, restricted| {
            decide(I::Funding {
                attempted: Oc(attempted),
                requested: Oc(requested),
                liquid: Oc(5),
                restricted: Oc(restricted),
                held: Oc(1),
            })
        };
        let blocked = RestrictedBalanceNotEligibleForEscrow;
        assert_eq!(fund(1, 0, 0), blocked);
        assert_eq!(fund(0, 0, 0), InvalidEscrowAmount);
        assert_eq!(fund(0, 5, 2), Eligible { locked: Oc(5) });
        assert_eq!(fund(0, 7, 1), blocked);
        assert_eq!(fund(0, u128::MAX, u128::MAX), blocked);
        assert_eq!(fund(0, 8, 1), InsufficientLiquidOc);
    }

    #[test]
    fn close_is_exclusive_for_contributions_and_inclusive_for_settlement() {
        let opens = 3;
        let closes = 5;
        let window = |now| decide(I::Window { opens, closes, now });
        assert_eq!(window(3), ReadPool);
        assert_eq!(window(5), EscrowNotOpen);
        assert_eq!(decide(I::Close { now: 4, closes }), EscrowNotExpired);
        assert_eq!(decide(I::Close { now: 5, closes }), SumContributions);
        let terms = |region| Terms {
            region,
            opens,
            closes,
        };
        let requested = terms(1);
        let stored = terms(2);
        assert_eq!(decide(I::Existing { requested, stored }), SemanticConflict);
    }

    #[test]
    fn global_lineage_before_pool_and_no_claim_clock_gate() {
        let loss = |n| decide(I::Loss { verified: Oc(n) });
        assert_eq!(loss(0), InvalidEscrowAmount);
        assert_eq!(loss(1), ReadGlobalLineage);
        let used = decide(I::Lineage { consumed: true });
        assert_eq!(used, DuplicateStormReceiptLineage);
        let status = |settled| decide(I::Status { op: Claim, settled });
        assert_eq!(status(true), EscrowNotOpen);
        assert_eq!(status(false), ScanLosses);
    }

    #[test]
    fn scan_even_when_pot_empty_and_validate_keys_before_zero() {
        let weight = |blank, n| {
            decide(I::Weight {
                blank,
                total: Oc(u128::MAX),
                amount: Oc(n),
            })
        };
        assert_eq!(weight(true, 0), InvalidIdentifier);
        assert_eq!(weight(false, 0), Skip);
        assert_eq!(weight(false, 1), ArithmeticOverflow);
        let pot = Oc(0);
        let total = Oc(1);
        assert_eq!(decide(I::Allocate { pot, total }), PayNone { surplus: pot });
    }

    #[test]
    fn insufficient_pool_retains_zero_floors_and_breaks_ties_by_raw_order() {
        let share = |ordinal, amount| {
            let Floor { amount, rank, .. } = decide(I::Share {
                pot: Oc(1),
                total: Oc(9),
                amount: Oc(amount),
                ordinal,
                distributed: Oc(0),
            }) else {
                panic!()
            };
            assert_eq!(amount, Oc(0));
            rank
        };
        assert!(share(1, 4) < share(0, 1));
        assert!(share(1, 4) < share(2, 4));
        let prior = Oc(0);
        let bonus = I::Bonus { left: 1, prior };
        let amount = Oc(1);
        assert_eq!(decide(bonus), Update { amount, left: 0 });
    }

    #[test]
    fn exact_wide_product_including_near_the_unsigned_limit() {
        let max = u128::MAX;
        assert_eq!(floor_rem(max - 1, max - 1, max), (max - 2, 1));
        assert_eq!(floor_rem(max - 1, max, max), (max - 1, 0));
        assert_eq!(floor_rem(100, 60, 180), (33, 60));
    }

    #[test]
    fn equal_claims_leave_one_unit_after_three_floors() {
        let dust = |distributed| {
            decide(I::Dust {
                pot: Oc(100),
                distributed: Oc(distributed),
                host32: true,
            })
        };
        assert_eq!(dust(99), IncrementFirst { count: 1 });
        assert_eq!(dust(101), ArithmeticOverflow);
    }

    #[test]
    fn only_positive_surplus_gets_a_second_pass() {
        let pot = Oc(10);
        let total = Oc(4);
        let surplus = Oc(6);
        assert_eq!(decide(I::Allocate { pot, total }), PayFull { surplus });
        let route = |refund, amount| decide(I::Surplus { refund, amount });
        assert_eq!(route(false, surplus), ScanRefunds { pot: surplus });
        assert_eq!(route(true, surplus), ArithmeticOverflow);
        assert_eq!(route(false, Oc(0)), SumPayoutsThenRefunds);
    }

    #[test]
    fn decimal_wire_is_lossless_and_closed() {
        let max = u128::MAX.to_string();
        let mut action = json!({"kind":"add","total":max,"amount":"0"});
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"sum","total":max});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
        for bad in [json!(0), json!("00"), json!("+1"), json!("")] {
            action["amount"] = bad;
            assert!(serde_json::from_value::<I>(action.clone()).is_err());
        }
        action["amount"] = json!("0");
        action["approved"] = json!(true);
        assert!(serde_json::from_value::<I>(action).is_err());
    }
}
