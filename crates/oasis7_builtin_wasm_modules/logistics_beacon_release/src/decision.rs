//! The host binds each step to one snapshot and request. Null means a paid
//! miss. Failed reads abort. Cancel checks the receipt before the live slot.
//! It deliberately has no clock guard, including on the expiry tick.
//!
//! Use Clock for the Paged pre-scan, the full due scan and the read-side
//! time filter. BeforeExpiry still requires the observer visibility checks.
//! Freeze embedded beacon IDs in outer key order. Re-read each ID without
//! deduplication or a second clock check, retaining its original index.
//! PayExpiryStep requires successful before_step on that row before Expire.
//! The host stages the transfer before the terminal edit and receipt, and
//! owns identity, deterministic IDs, nonce, ledger checks and batch rollback.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Deserialize, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Active,
    Closed,
    Cancelled,
    Expired,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    SellMaterial,
    BuyMaterial,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Currency {
    Electricity,
    MainTokenOc,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Escrow {
    side: Side,
    settlement_currency: Currency,
    locked_escrow_balance: i64,
    revision: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    site_id: String,
    maker_owner_id: String,
    status: Status,
    remaining_qty: i64,
    escrow: Escrow,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    maker_owner_id: String,
    site_id: String,
    beacon_id: String,
    previous_revision: u64,
    terminal_status: Status,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    Cancel {
        request_id: String,
        beacon_id: String,
        site_id: String,
    },
    CancelReceipt {
        maker: String,
        site_id: String,
        beacon_id: String,
        expected_revision: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        receipt: Option<Receipt>,
    },
    CancelSlot {
        maker: String,
        site_id: String,
        expected_revision: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        slot: Option<Slot>,
    },
    Clock {
        status: Status,
        remaining_qty: i64,
        now: u64,
        expires_at_tick: u64,
    },
    ExpiryLookup { present: bool },
    Expire { escrow: Escrow },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    EmptyKey,
    ReadReceipt,
    RequestConflict,
    ReplayReceipt,
    ReadSlot,
    MissingSlot,
    CannotCancel,
    RevisionConflict { actual: u64 },
    Inactive,
    BeforeExpiry,
    Due,
    SkipMissing,
    PayExpiryStep,
    Release {
        transfer: &'static str,
        released_escrow_balance: i64,
        previous_revision: u64,
        new_revision: u64,
        remaining_qty: i64,
        locked_escrow_balance: i64,
        terminal_status: Status,
    },
}

fn active(status: Status, quantity: i64) -> bool {
    status == Status::Active && quantity > 0
}

fn release(row: Escrow, terminal_status: Status) -> Decision {
    let transfer = match (row.side, row.settlement_currency) {
        _ if row.locked_escrow_balance <= 0 => "none",
        (Side::SellMaterial, _) => "material",
        (Side::BuyMaterial, Currency::Electricity) => "electricity",
        (Side::BuyMaterial, Currency::MainTokenOc) => "main_token_oc",
    };
    Decision::Release {
        transfer,
        released_escrow_balance: row.locked_escrow_balance,
        previous_revision: row.revision,
        new_revision: row.revision.saturating_add(1),
        remaining_qty: 0,
        locked_escrow_balance: 0,
        terminal_status,
    }
}

pub fn decide(input: Input) -> Decision {
    use self::Decision::*;
    match input {
        Input::Cancel { request_id, beacon_id, site_id } => {
            if [request_id, beacon_id, site_id].iter().any(|id| id.trim().is_empty()) {
                EmptyKey
            } else {
                ReadReceipt
            }
        }
        Input::CancelReceipt { receipt: None, .. } => ReadSlot,
        Input::CancelReceipt {
            maker, site_id, beacon_id, expected_revision, receipt: Some(r),
        } => {
            if r.maker_owner_id == maker && r.site_id == site_id && r.beacon_id == beacon_id
                && r.previous_revision == expected_revision
                && r.terminal_status == Status::Cancelled
            {
                ReplayReceipt
            } else {
                RequestConflict
            }
        }
        Input::CancelSlot { slot: None, .. } => MissingSlot,
        Input::CancelSlot { maker, site_id, expected_revision, slot: Some(s) } => {
            if s.site_id != site_id || s.maker_owner_id != maker
                || !active(s.status, s.remaining_qty)
            {
                CannotCancel
            } else if s.escrow.revision != expected_revision {
                RevisionConflict { actual: s.escrow.revision }
            } else {
                release(s.escrow, Status::Cancelled)
            }
        }
        Input::Clock { status, remaining_qty, now, expires_at_tick } => {
            if !active(status, remaining_qty) {
                Inactive
            } else if now >= expires_at_tick {
                Due
            } else {
                BeforeExpiry
            }
        }
        Input::ExpiryLookup { present: false } => SkipMissing,
        Input::ExpiryLookup { present: true } => PayExpiryStep,
        Input::Expire { escrow } => release(escrow, Status::Expired),
    }
}

#[cfg(test)]
mod tests {
    use super::{Currency::*, Decision::*, Side::*, Status::*};
    use super::{Escrow, Input as I, Receipt, Slot, decide};

    #[test]
    fn empty_keys_stop_before_receipt_lookup() {
        let check = |id: &str| decide(I::Cancel {
            request_id: id.into(), beacon_id: "b".into(), site_id: "s".into(),
        });
        assert_eq!(check(" \t"), EmptyKey);
        assert_eq!(check(" x "), ReadReceipt);
    }

    #[test]
    fn only_exact_cancellation_replays_without_slot_access() {
        let lookup = |receipt| decide(I::CancelReceipt {
            maker: "m".into(), site_id: "s".into(), beacon_id: "b".into(),
            expected_revision: 3, receipt,
        });
        let prior = |id: &str, previous_revision, terminal_status| Some(Receipt {
            maker_owner_id: "m".into(), site_id: "s".into(), beacon_id: id.into(),
            previous_revision, terminal_status,
        });
        assert_eq!(lookup(None), ReadSlot);
        assert_eq!(lookup(prior("b", 3, Cancelled)), ReplayReceipt);
        assert_eq!(lookup(prior("b ", 3, Cancelled)), RequestConflict);
        assert_eq!(lookup(prior("b", 4, Cancelled)), RequestConflict);
        assert_eq!(lookup(prior("b", 3, Expired)), RequestConflict);
    }

    #[test]
    fn cancellation_checks_owner_and_activity_before_revision() {
        let cancel = |slot| decide(I::CancelSlot {
            maker: "m".into(), site_id: "s".into(), expected_revision: 3, slot,
        });
        let row = |maker: &str, remaining_qty, revision| Some(Slot {
            site_id: "s".into(), maker_owner_id: maker.into(), status: Active, remaining_qty,
            escrow: Escrow {
                side: SellMaterial, settlement_currency: Electricity,
                locked_escrow_balance: 7, revision,
            },
        });
        assert_eq!(cancel(None), MissingSlot);
        assert_eq!(cancel(row("m ", 1, 4)), CannotCancel);
        assert_eq!(cancel(row("m", 0, 4)), CannotCancel);
        assert_eq!(cancel(row("m", 1, 4)), RevisionConflict { actual: 4 });
        assert!(matches!(cancel(row("m", 1, 3)), Release {
            transfer: "material", released_escrow_balance: 7,
            previous_revision: 3, new_revision: 4, terminal_status: Cancelled, ..
        }));
    }

    #[test]
    fn expiry_and_visibility_have_complementary_clocks() {
        let clock = |status, remaining_qty, now| decide(I::Clock {
            status, remaining_qty, now, expires_at_tick: 9,
        });
        assert_eq!(clock(Active, 1, 8), BeforeExpiry);
        assert_eq!(clock(Active, 1, 9), Due);
        assert_eq!(clock(Active, 0, 9), Inactive);
        for status in [Closed, Expired, Cancelled] {
            assert_eq!(clock(status, 1, u64::MAX), Inactive);
        }
        assert_eq!(decide(I::ExpiryLookup { present: false }), SkipMissing);
        assert_eq!(decide(I::ExpiryLookup { present: true }), PayExpiryStep);
    }

    #[test]
    fn locked_balance_drives_refund_even_at_revision_limit() {
        for (side, settlement_currency, amount, transfer) in [
            (SellMaterial, MainTokenOc, 5, "material"),
            (BuyMaterial, Electricity, 8, "electricity"),
            (BuyMaterial, MainTokenOc, 9, "main_token_oc"),
            (BuyMaterial, MainTokenOc, 0, "none"),
            (SellMaterial, Electricity, -1, "none"),
        ] {
            let escrow = Escrow {
                side, settlement_currency, locked_escrow_balance: amount, revision: u64::MAX,
            };
            assert_eq!(decide(I::Expire { escrow }), Release {
                transfer, released_escrow_balance: amount, previous_revision: u64::MAX,
                new_revision: u64::MAX, remaining_qty: 0, locked_escrow_balance: 0,
                terminal_status: Expired,
            });
        }
    }
}
