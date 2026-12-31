//! Post/fill only. Keep Paged's eager paid projection. Bind every continuation
//! to the original request, snapshot, slot and prior result. Errors abort.
//! The dispatcher checks the pioneer lease before Keys. Direct helpers start
//! at Keys. Read the operation-specific receipt by raw request ID; null is a
//! successful miss. Compare typed ledger IDs in their canonical string wire.
//! A replay retains the registry write, with no transfers or new slot reads.
//!
//! The host verifies site authority (only a bound micro depot has the site
//! exception), actor and ledger colocation and write permission. Authenticate
//! the maker before counting every slot and the taker before pricing. Keep
//! material, payment and commit separate: only advance after successful
//! staging. IDs, nonce, balances, receipts and atomic rollback stay on host.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    SellMaterial, BuyMaterial,
}

#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Currency {
    Electricity, MainTokenOc,
}

impl Currency {
    fn asset(self) -> &'static str {
        match self {
            Self::Electricity => "electricity",
            Self::MainTokenOc => "main_token_oc",
        }
    }
}

// Only the exact fields checked on retry, excluding generated receipt data.
#[derive(PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Post {
    maker: String,
    beacon_id: String,
    site_id: String,
    ledger: String,
    side: Side,
    material_kind: String,
    qty: i64,
    currency: Currency,
    unit_price: i64,
    expires_at: u64,
}

#[derive(PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fill {
    taker: String,
    site_id: String,
    beacon_id: String,
    ledger: String,
    revision: u64,
    qty: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    site_id: String,
    maker: String,
    active_status: bool,
    remaining: i64,
    revision: u64,
    expires_at: u64,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Command { unbuilt_pioneer: bool },
    Keys {
        request_id: String,
        beacon_id: String,
        site_id: String,
        // Null for fill only.
        #[serde(deserialize_with = "Option::deserialize")]
        material_kind: Option<String>,
    },
    Posting {
        request: Post,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Post>,
    },
    PostId { occupied: bool },
    Count { same_site: bool, active_status: bool, remaining: i64, count: u64 },
    Lock { request: Post, bound_depot: bool, count: u64 },
    Filling {
        request: Fill,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Fill>,
    },
    Slot {
        request: Fill,
        now: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Row>,
    },
    Price { side: Side, qty: i64, unit_price: i64 },
    MaterialStaged { side: Side, currency: Currency, payment: i64 },
    Paid { side: Side, remaining: i64, locked: i64, revision: u64, qty: i64, payment: i64 },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    PioneerBlocked,
    CheckKeys,
    EmptyKey,
    ReadReceipt,
    Replay,
    Conflict,
    InvalidTerms,
    ReadPostId,
    AlreadyExists,
    VerifySiteAndMaker,
    Counted { count: u64 },
    SiteFull,
    LockOverflow,
    StageLock {
        asset: &'static str, locked: i64, micro_depot: bool, remaining: i64, revision: u64,
    },
    ReadSlot,
    MissingSlot,
    Inactive,
    Stale { actual: u64 },
    InvalidFill,
    VerifyTaker,
    PaymentOverflow,
    StageMaterial { route: &'static str, qty: i64, payment: i64 },
    InvalidPayment,
    StagePayment { route: &'static str, asset: &'static str, amount: i64 },
    LockUnderflow,
    Filled { remaining: i64, locked: i64, revision: u64, closed: bool },
    InvalidContinuation,
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    use self::Input as I;
    use self::Side::SellMaterial;
    match input {
        I::Command { unbuilt_pioneer: true } => PioneerBlocked,
        I::Command { unbuilt_pioneer: false } => CheckKeys,
        I::Keys { request_id, beacon_id, site_id, material_kind } => {
            if [request_id, beacon_id, site_id].iter().any(|s| s.trim().is_empty())
                || material_kind.is_some_and(|s| s.trim().is_empty())
            {
                EmptyKey
            } else {
                ReadReceipt
            }
        }
        I::Posting { request, now, receipt } => {
            if let Some(prior) = receipt {
                return if prior == request { Replay } else { Conflict };
            }
            if request.qty <= 0 || request.unit_price <= 0 || request.expires_at <= now {
                InvalidTerms
            } else {
                ReadPostId
            }
        }
        I::PostId { occupied: true } => AlreadyExists,
        I::PostId { occupied: false } => VerifySiteAndMaker,
        // Do not stop scanning at four or filter out a due but still open slot.
        I::Count { same_site, active_status, remaining, count } => {
            let add = u64::from(same_site && active_status && remaining > 0);
            match count.checked_add(add) {
                Some(count) => Counted { count },
                None => InvalidContinuation,
            }
        }
        I::Lock { request, bound_depot, count } => {
            if count >= 4 {
                return SiteFull;
            }
            if request.qty <= 0 || request.unit_price <= 0 {
                return InvalidContinuation;
            }
            let (asset, locked) = if request.side == SellMaterial {
                ("material", request.qty)
            } else {
                let Some(amount) = request.qty.checked_mul(request.unit_price) else {
                    return LockOverflow;
                };
                (request.currency.asset(), amount)
            };
            StageLock {
                asset, locked, micro_depot: bound_depot || request.site_id.contains("depot"),
                remaining: request.qty, revision: 1,
            }
        }
        I::Filling { request, receipt } => match receipt {
            None => ReadSlot,
            Some(prior) if prior == request => Replay,
            Some(_) => Conflict,
        },
        I::Slot { row: None, .. } => MissingSlot,
        I::Slot { request, now, row: Some(row) } => {
            if request.site_id != row.site_id || !row.active_status
                || row.remaining <= 0 || now >= row.expires_at
            {
                Inactive
            } else if request.revision != row.revision {
                Stale { actual: row.revision }
            } else if request.qty <= 0 || request.qty > row.remaining || row.maker == request.taker
            {
                InvalidFill
            } else {
                VerifyTaker
            }
        }
        I::Price { qty, .. } if qty <= 0 => InvalidContinuation,
        I::Price { side, qty, unit_price } => match qty.checked_mul(unit_price) {
            None => PaymentOverflow,
            Some(payment) => StageMaterial {
                route: if side == SellMaterial { "custody_to_taker" } else { "taker_to_maker" },
                qty, payment,
            },
        },
        I::MaterialStaged { side, currency, payment } => {
            if payment <= 0 {
                return InvalidPayment;
            }
            StagePayment {
                route: if side == SellMaterial { "taker_to_maker" } else { "custody_to_taker" },
                asset: currency.asset(), amount: payment,
            }
        }
        I::Paid { side, remaining, locked, revision, qty, payment } => {
            if qty <= 0 || qty > remaining || payment <= 0 {
                return InvalidContinuation;
            }
            let spent = if side == SellMaterial { qty } else { payment };
            let Some(locked) = locked.checked_sub(spent) else {
                return LockUnderflow;
            };
            Filled {
                remaining: remaining - qty, locked, revision: revision.saturating_add(1),
                closed: remaining == qty,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Currency::*, Decision::*, Fill, Input as I, Post, Row, Side, Side::*, decide};

    fn post(side: Side) -> Post {
        Post {
            maker: "m".into(), beacon_id: "b".into(), site_id: "depot-1".into(),
            ledger: "site:s".into(), side, material_kind: "ore".into(), qty: 3,
            currency: MainTokenOc, unit_price: 7, expires_at: 9,
        }
    }

    fn fill(qty: i64) -> Fill {
        Fill {
            taker: "t".into(), site_id: "s".into(), beacon_id: "b".into(),
            ledger: "agent:t".into(), revision: 2, qty,
        }
    }

    #[test]
    fn retries_precede_expiry_and_slot_reads() {
        assert_eq!(decide(I::Command { unbuilt_pioneer: true }), PioneerBlocked);
        let posting = |receipt| decide(I::Posting { request: post(BuyMaterial), now: 9, receipt });
        assert_eq!(posting(Some(post(BuyMaterial))), Replay);
        assert_eq!(posting(Some(post(SellMaterial))), Conflict);
        assert_eq!(posting(None), InvalidTerms);
        let filling = |receipt| decide(I::Filling { request: fill(1), receipt });
        assert_eq!(filling(Some(fill(1))), Replay);
        assert_eq!(filling(Some(fill(2))), Conflict);
        assert_eq!(filling(None), ReadSlot);
    }

    #[test]
    fn cap_precedes_buy_overflow_and_sell_only_locks_quantity() {
        let count = I::Count { same_site: true, active_status: true, remaining: 1, count: 3 };
        assert_eq!(decide(count), Counted { count: 4 });
        let lock = |side, count, unit_price| {
            let request = Post { unit_price, ..post(side) };
            decide(I::Lock { request, bound_depot: false, count })
        };
        assert_eq!(lock(BuyMaterial, 4, i64::MAX), SiteFull);
        assert_eq!(lock(BuyMaterial, 3, i64::MAX), LockOverflow);
        assert!(matches!(lock(SellMaterial, 3, i64::MAX), StageLock {
            asset: "material", locked: 3, micro_depot: true, ..
        }));
        assert!(matches!(lock(BuyMaterial, 0, 7), StageLock {
            asset: "main_token_oc", locked: 21, ..
        }));
    }

    #[test]
    fn expiry_before_revision_before_quantity_or_self_fill() {
        let check = |now, revision, qty, maker: &str| {
            let row = Row {
                site_id: "s".into(), maker: maker.into(), active_status: true,
                remaining: 3, revision, expires_at: 5,
            };
            decide(I::Slot { request: fill(qty), now, row: Some(row) })
        };
        assert_eq!(check(5, 1, 0, "t"), Inactive);
        assert_eq!(check(4, 1, 0, "t"), Stale { actual: 1 });
        assert_eq!(check(4, 2, 1, "t"), InvalidFill);
        assert_eq!(check(4, 2, 4, "m"), InvalidFill);
        assert_eq!(check(4, 2, 3, "m"), VerifyTaker);
    }

    #[test]
    fn payment_validation_follows_delivery() {
        let price = |unit_price| decide(I::Price { side: SellMaterial, qty: 2, unit_price });
        assert_eq!(price(i64::MAX), PaymentOverflow);
        assert_eq!(price(0), StageMaterial { route: "custody_to_taker", qty: 2, payment: 0 });
        let pay = |payment| decide(I::MaterialStaged {
            side: SellMaterial, currency: Electricity, payment,
        });
        assert_eq!(pay(0), InvalidPayment);
        let expected = StagePayment { route: "taker_to_maker", asset: "electricity", amount: 6 };
        assert_eq!(pay(6), expected);
    }

    #[test]
    fn signed_escrow_updates_after_both_transfers() {
        let paid = |side, locked, qty| decide(I::Paid {
            side, remaining: 3, locked, revision: u64::MAX, qty, payment: qty * 7,
        });
        assert_eq!(paid(BuyMaterial, i64::MIN, 1), LockUnderflow);
        assert_eq!(paid(BuyMaterial, 6, 1), Filled {
            remaining: 2, locked: -1, revision: u64::MAX, closed: false,
        });
        assert_eq!(paid(SellMaterial, 3, 3), Filled {
            remaining: 0, locked: 0, revision: u64::MAX, closed: true,
        });
    }
}
