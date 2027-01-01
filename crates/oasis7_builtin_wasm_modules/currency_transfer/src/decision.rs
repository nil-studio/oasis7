//! MainTokenTransferred. The host binds this private sequence to one event,
//! fee quote, policy epoch and monetary view. It meters reads, enforces
//! protocol guards, signatures and nonce replay, restores diagnostics from
//! the original fields and checks conservation before one atomic publication.
//! A rejected step or a control failure discards all intermediate results.
//! Account handles intern exact bytes with zero reserved for the empty string.
//! Trim the endpoints only, never the row IDs or claim/bucket owner fields.
use serde::{Deserialize, Serialize};

const BEACON: &str = "__m4_escrow_beacon_oc__:";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
pub struct Amount(u128);

impl TryFrom<String> for Amount {
    type Error = &'static str;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.len() > 39
            || (value.len() > 1 && value.starts_with('0'))
            || !value.bytes().all(|b| b.is_ascii_digit())
        {
            return Err("noncanonical amount");
        }
        value.parse().map(Self).map_err(|_| "invalid amount")
    }
}

impl From<Amount> for String {
    fn from(value: Amount) -> Self {
        value.0.to_string()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Fees {
    fee_paid: Amount,
    fee_burned: Amount,
    fee_treasury: Amount,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    circulating: Amount,
    total: Amount,
    total_burned: Amount,
}

#[derive(Clone, Copy, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    id: u64,
    liquid: Amount,
    vested: Amount,
    restricted: Amount,
}

impl Account {
    fn total(self) -> Option<u128> {
        self.liquid.0.checked_add(self.vested.0)?.checked_add(self.restricted.0)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Grant {
    Issued,
    Expired,
    Revoked,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Only these optional fields may be omitted. No fee is a valid event.
    Resolve {
        fee_paid: Option<Amount>,
        fee_burned: Option<Amount>,
        fee_treasury: Option<Amount>,
    },
    Endpoints { from: u64, to: u64 },
    // After both public account guards, before checking nonce and replay.
    Transfer { amount: Amount },
    Source {
        from: u64,
        amount: Amount,
        fee_paid: Amount,
        #[serde(deserialize_with = "Option::deserialize")]
        account: Option<Account>,
    },
    Target {
        to: u64,
        amount: Amount,
        #[serde(deserialize_with = "Option::deserialize")]
        account: Option<Account>,
    },
    // Reuse the target row and credited liquid. Prefix is the first 24
    // characters of the trimmed destination. Minimum is effective at epoch.
    Deposit {
        prefix: String,
        #[serde(deserialize_with = "Option::deserialize")]
        before: Option<Account>,
        target_liquid: Amount,
        minimum: Amount,
        fees: Fees,
    },
    SupplyRead { supply: Supply, fees: Fees },
    // Use the returned supply. Null means a missing gas_fee_treasury key.
    Treasury {
        supply: Supply,
        fee_treasury: Amount,
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<Amount>,
    },
    // Re-read effective minimum. Source has its post-debit liquid balance.
    Pruning {
        minimum: Amount,
        canonical_user: bool,
        source: Account,
    },
    GrantRead {
        #[serde(deserialize_with = "Option::deserialize")]
        status: Option<Grant>,
    },
    Claim {
        from: u64,
        #[serde(deserialize_with = "Option::deserialize")]
        owner_account: Option<u64>,
        claim_owner: u64,
    },
    ClaimsEnd {},
    // Visit edits then base without deduplicating shadowed keys.
    Bucket {
        from: u64,
        recipient: u64,
        claimed: Amount,
        allocated: Amount,
    },
    BucketsEnd {},
    SourceAgain { found: bool },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    IncompleteFeeFields,
    FeeSplitOverflow,
    FeeMismatch,
    EmptySource,
    EmptyTarget,
    SameAccount,
    ZeroAmount,
    SourceMissing,
    SourceKeyMismatch,
    DebitOverflow,
    InsufficientLiquid,
    TargetKeyMismatch,
    TargetLiquidOverflow,
    TargetTotalOverflow,
    BelowMinimum { resulting_balance: Amount },
    InsufficientCirculating,
    InsufficientTotal,
    BurnedOverflow,
    TreasuryOverflow,
    CirculatingExceedsTotal,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    Denied { reason: Reason },
    CheckEndpoints { fees: Fees },
    VerifyPublicAccounts,
    VerifyNonceThenReadSource,
    ReadTarget { source_liquid: Amount },
    ReadMinimum { target_liquid: Amount },
    ReadSupply,
    ReadGasTreasury { supply: Supply },
    // Null means no write. Some zero is a real update.
    ReadPruningPolicy {
        supply: Option<Supply>,
        gas_fee_treasury: Option<Amount>,
    },
    ReadGrant,
    NextClaim,
    NextBucket,
    ReadSourceAgain,
    // All three final paths still write the credited target and nonce.
    KeepSource,
    PruneSource,
    OmitSource,
}

fn deny(reason: Reason) -> Decision {
    Decision::Denied { reason }
}

fn split(fees: Fees) -> Result<(), Reason> {
    match fees.fee_burned.0.checked_add(fees.fee_treasury.0) {
        None => Err(Reason::FeeSplitOverflow),
        Some(sum) if sum != fees.fee_paid.0 => Err(Reason::FeeMismatch),
        Some(_) => Ok(()),
    }
}

fn deposit(
    prefix: &str,
    before: Option<Account>,
    target_liquid: Amount,
    minimum: Amount,
    fees: Fees,
) -> Decision {
    use self::{Decision::*, Reason::*};
    let after = Account { liquid: target_liquid, ..before.unwrap_or_default() };
    let Some(total) = after.total() else {
        return deny(TargetTotalOverflow);
    };
    if minimum.0 > 0
        && !prefix.starts_with(BEACON)
        && before.and_then(Account::total).is_none_or(|prior| prior == 0)
        && total < minimum.0
    {
        return deny(BelowMinimum { resulting_balance: Amount(total) });
    }
    // The embedded settlement rechecks zero paid before split overflow.
    if fees == Fees::default() {
        return ReadPruningPolicy { supply: None, gas_fee_treasury: None };
    }
    if fees.fee_paid.0 == 0 {
        return deny(FeeMismatch);
    }
    match split(fees) {
        Ok(()) => ReadSupply,
        Err(reason) => deny(reason),
    }
}

fn settle(supply: Supply, fees: Fees) -> Decision {
    use self::Reason::*;
    let Some(circulating) = supply.circulating.0.checked_sub(fees.fee_paid.0) else {
        return deny(InsufficientCirculating);
    };
    let Some(total) = supply.total.0.checked_sub(fees.fee_burned.0) else {
        return deny(InsufficientTotal);
    };
    let Some(burned) = supply.total_burned.0.checked_add(fees.fee_burned.0) else {
        return deny(BurnedOverflow);
    };
    Decision::ReadGasTreasury {
        supply: Supply {
            circulating: Amount(circulating),
            total: Amount(total),
            total_burned: Amount(burned),
        },
    }
}

fn treasury(supply: Supply, delta: Amount, prior: Option<Amount>) -> Decision {
    let gas_fee_treasury = if delta.0 != 0 || prior.is_some() {
        let Some(balance) = prior.unwrap_or_default().0.checked_add(delta.0) else {
            return deny(Reason::TreasuryOverflow);
        };
        Some(Amount(balance))
    } else {
        None
    };
    if supply.circulating.0 > supply.total.0 {
        return deny(Reason::CirculatingExceedsTotal);
    }
    Decision::ReadPruningPolicy { supply: Some(supply), gas_fee_treasury }
}

pub fn decide(input: Input) -> Decision {
    use self::{Decision::*, Input as I, Reason::*};
    match input {
        I::Resolve { fee_paid, fee_burned, fee_treasury } => {
            let fees = match (fee_paid, fee_burned, fee_treasury) {
                (None, None, None) => Fees::default(),
                (Some(fee_paid), Some(fee_burned), Some(fee_treasury)) => {
                    Fees { fee_paid, fee_burned, fee_treasury }
                }
                _ => return deny(IncompleteFeeFields),
            };
            match split(fees) {
                Ok(()) => CheckEndpoints { fees },
                Err(reason) => deny(reason),
            }
        }
        I::Endpoints { from: 0, .. } => deny(EmptySource),
        I::Endpoints { to: 0, .. } => deny(EmptyTarget),
        I::Endpoints { from, to } if from == to => deny(SameAccount),
        I::Endpoints { .. } => VerifyPublicAccounts,
        I::Transfer { amount: Amount(0) } => deny(ZeroAmount),
        I::Transfer { .. } => VerifyNonceThenReadSource,
        I::Source { from, amount, fee_paid, account } => {
            let Some(row) = account else {
                return deny(SourceMissing);
            };
            if row.id != from {
                return deny(SourceKeyMismatch);
            }
            let Some(debit) = amount.0.checked_add(fee_paid.0) else {
                return deny(DebitOverflow);
            };
            match row.liquid.0.checked_sub(debit) {
                Some(next) => ReadTarget { source_liquid: Amount(next) },
                None => deny(InsufficientLiquid),
            }
        }
        I::Target { to, amount, account } => {
            if account.is_some_and(|row| row.id != to) {
                return deny(TargetKeyMismatch);
            }
            match account.unwrap_or_default().liquid.0.checked_add(amount.0) {
                Some(next) => ReadMinimum { target_liquid: Amount(next) },
                None => deny(TargetLiquidOverflow),
            }
        }
        I::Deposit { prefix, before, target_liquid, minimum, fees } => {
            deposit(&prefix, before, target_liquid, minimum, fees)
        }
        I::SupplyRead { supply, fees } => settle(supply, fees),
        I::Treasury { supply, fee_treasury, prior } => treasury(supply, fee_treasury, prior),
        I::Pruning { minimum, canonical_user, source } => {
            if minimum.0 > 0 && canonical_user && source.total() == Some(0) {
                ReadGrant
            } else {
                KeepSource
            }
        }
        I::GrantRead { status: Some(Grant::Issued) } => KeepSource,
        I::GrantRead { .. } => NextClaim,
        I::Claim { from, owner_account, claim_owner } => {
            if owner_account.unwrap_or(claim_owner) == from {
                KeepSource
            } else {
                NextClaim
            }
        }
        I::ClaimsEnd {} => NextBucket,
        I::Bucket { from, recipient, claimed, allocated } => {
            if from == recipient && claimed.0 < allocated.0 {
                KeepSource
            } else {
                NextBucket
            }
        }
        I::BucketsEnd {} => ReadSourceAgain,
        I::SourceAgain { found: true } => PruneSource,
        I::SourceAgain { found: false } => OmitSource,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Account, Amount as A, BEACON, Decision::*, Fees, Grant, Input as I, Reason::*, Supply,
        decide, deny,
    };
    use serde_json::json;

    fn account(id: u64, liquid: u128) -> Account {
        Account { id, liquid: A(liquid), ..Account::default() }
    }

    fn fees() -> Fees {
        Fees { fee_paid: A(7), fee_burned: A(5), fee_treasury: A(2) }
    }

    fn supply(circulating: u128, total: u128, burned: u128) -> Supply {
        Supply { circulating: A(circulating), total: A(total), total_burned: A(burned) }
    }

    #[test]
    fn only_canonical_decimal_strings_cross_the_wire() {
        for bad in ["", "01", "+1", "-1", " 7", "340282366920938463463374607431768211456"] {
            assert!(serde_json::from_value::<A>(json!(bad)).is_err());
        }
        assert!(serde_json::from_value::<A>(json!(1)).is_err());
        let max = u128::MAX.to_string();
        let action = json!({"kind":"target","to":2,"amount":max,"account":null});
        let bytes = serde_cbor::to_vec(&action).unwrap();
        let result = decide(serde_cbor::from_slice(&bytes).unwrap());
        let expected = json!({"kind":"read_minimum","target_liquid":max});
        assert_eq!(serde_json::to_value(result).unwrap(), expected);
    }

    #[test]
    fn embedded_fields_are_resolved_before_endpoints() {
        let step = |fee_paid, fee_burned, fee_treasury| {
            decide(I::Resolve { fee_paid, fee_burned, fee_treasury })
        };
        assert_eq!(step(None, None, None), CheckEndpoints { fees: Fees::default() });
        assert_eq!(step(None, Some(A(0)), None), deny(IncompleteFeeFields));
        assert_eq!(step(Some(A(0)), Some(A(u128::MAX)), Some(A(1))), deny(FeeSplitOverflow));
        assert_eq!(step(Some(A(0)), Some(A(1)), Some(A(0))), deny(FeeMismatch));
        assert_eq!(step(Some(A(7)), Some(A(5)), Some(A(2))), CheckEndpoints { fees: fees() });
        assert_eq!(decide(I::Endpoints { from: 0, to: 0 }), deny(EmptySource));
        assert_eq!(decide(I::Endpoints { from: 1, to: 0 }), deny(EmptyTarget));
        assert_eq!(decide(I::Endpoints { from: 1, to: 1 }), deny(SameAccount));
        assert_eq!(decide(I::Endpoints { from: 1, to: 2 }), VerifyPublicAccounts);
        assert_eq!(decide(I::Transfer { amount: A(0) }), deny(ZeroAmount));
        assert_eq!(decide(I::Transfer { amount: A(1) }), VerifyNonceThenReadSource);
    }

    #[test]
    fn source_identity_precedes_debit_and_only_liquid_funds_count() {
        let step = |account, amount| {
            decide(I::Source { from: 1, amount: A(amount), fee_paid: A(7), account })
        };
        assert_eq!(step(None, u128::MAX), deny(SourceMissing));
        assert_eq!(step(Some(account(2, 12)), u128::MAX), deny(SourceKeyMismatch));
        let mut row = account(1, 12);
        row.vested = A(100);
        assert_eq!(step(Some(row), u128::MAX), deny(DebitOverflow));
        assert_eq!(step(Some(row), 6), deny(InsufficientLiquid));
        assert_eq!(step(Some(row), 5), ReadTarget { source_liquid: A(0) });
    }

    #[test]
    fn target_key_and_total_overflow_precede_exemptions() {
        let credit = |id| {
            decide(I::Target { to: 2, amount: A(1), account: Some(account(id, u128::MAX)) })
        };
        assert_eq!(credit(1), deny(TargetKeyMismatch));
        assert_eq!(credit(2), deny(TargetLiquidOverflow));
        let mut row = account(2, 0);
        row.restricted = A(u128::MAX);
        let step = I::Deposit {
            prefix: BEACON.into(),
            before: Some(row),
            target_liquid: A(1),
            minimum: A(0),
            fees: fees(),
        };
        assert_eq!(decide(step), deny(TargetTotalOverflow));
    }

    #[test]
    fn exact_beacon_prefix_and_positive_prior_total_exempt_dust() {
        let step = |prefix: &str, before, liquid| {
            decide(I::Deposit {
                prefix: prefix.into(),
                before,
                target_liquid: A(liquid),
                minimum: A(10),
                fees: fees(),
            })
        };
        let dust = deny(BelowMinimum { resulting_balance: A(1) });
        assert_eq!(step("__m4_escrow_beacon_oc__", None, 1), dust);
        assert_eq!(step(BEACON, None, 1), ReadSupply);
        assert_eq!(step("a", None, 10), ReadSupply);
        let mut row = account(2, 0);
        assert_eq!(step("a", Some(row), 1), dust);
        row.restricted = A(1);
        assert_eq!(step("a", Some(row), 1), ReadSupply);
        let zero = super::deposit("a", None, A(1), A(0), Fees::default());
        assert_eq!(zero, ReadPruningPolicy { supply: None, gas_fee_treasury: None });
    }

    #[test]
    fn supply_checks_circulating_then_total_then_burned() {
        let step = |supply| decide(I::SupplyRead { supply, fees: fees() });
        assert_eq!(step(supply(6, 4, u128::MAX)), deny(InsufficientCirculating));
        assert_eq!(step(supply(7, 4, u128::MAX)), deny(InsufficientTotal));
        assert_eq!(step(supply(7, 5, u128::MAX)), deny(BurnedOverflow));
        assert_eq!(step(supply(70, 90, 1)), ReadGasTreasury { supply: supply(63, 85, 6) });
        let settled = I::Treasury {
            supply: supply(63, 85, 6),
            prior: Some(A(3)),
            fee_treasury: A(2),
        };
        assert_eq!(
            decide(settled),
            ReadPruningPolicy {
                supply: Some(supply(63, 85, 6)),
                gas_fee_treasury: Some(A(5)),
            }
        );
    }

    #[test]
    fn gas_bucket_overflow_first_and_absence_differs_from_zero() {
        let step = |supply, prior, fee_treasury| {
            decide(I::Treasury { supply, prior, fee_treasury })
        };
        let invalid = supply(9, 8, 0);
        assert_eq!(step(invalid, Some(A(u128::MAX)), A(1)), deny(TreasuryOverflow));
        assert_eq!(step(invalid, None, A(1)), deny(CirculatingExceedsTotal));
        let valid = supply(8, 8, 1);
        for prior in [None, Some(A(0)), Some(A(3))] {
            assert_eq!(
                step(valid, prior, A(0)),
                ReadPruningPolicy { supply: Some(valid), gas_fee_treasury: prior }
            );
        }
    }

    #[test]
    fn pruning_only_probes_grants_for_drained_ordinary_users() {
        let step = |minimum, canonical_user, source| {
            decide(I::Pruning { minimum: A(minimum), canonical_user, source })
        };
        let mut row = account(1, 0);
        assert_eq!(step(0, true, row), KeepSource);
        assert_eq!(step(1, false, row), KeepSource);
        assert_eq!(step(1, true, row), ReadGrant);
        row.vested = A(1);
        assert_eq!(step(1, true, row), KeepSource);
        assert_eq!(decide(I::GrantRead { status: Some(Grant::Issued) }), KeepSource);
        assert_eq!(decide(I::GrantRead { status: Some(Grant::Expired) }), NextClaim);
    }

    #[test]
    fn claims_prefer_explicit_owner_then_check_both_bucket_streams() {
        let claim = |owner_account| decide(I::Claim { from: 1, owner_account, claim_owner: 1 });
        assert_eq!(claim(None), KeepSource);
        assert_eq!(claim(Some(0)), NextClaim);
        assert_eq!(decide(I::ClaimsEnd {}), NextBucket);
        let bucket = |claimed| {
            decide(I::Bucket { from: 1, recipient: 1, claimed: A(claimed), allocated: A(9) })
        };
        assert_eq!(bucket(9), NextBucket);
        assert_eq!(bucket(8), KeepSource);
        assert_eq!(decide(I::BucketsEnd {}), ReadSourceAgain);
        assert_eq!(decide(I::SourceAgain { found: true }), PruneSource);
        assert_eq!(decide(I::SourceAgain { found: false }), OmitSource);
    }
}
