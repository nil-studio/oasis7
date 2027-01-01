//! Treasury funding only. The host binds the signed action, currency.tx_fee
//! quote or historical event and one paid view. Keep native prepayments even
//! on early errors. Do not repeat reads when supplying a continuation.
//! Identity, chain guards, nonce/replay, conservation, diagnostics and atomic
//! publication remain independent host checks. No decision authorizes a write.
//!
//! For the three text probes only: trim first, then for huge IDs retain a
//! UTF-8 prefix over 64 bytes plus the final scalar. This preserves emptiness,
//! prefix whitespace and all possible bucket matches. Never use probes as
//! lookup keys. Intern complete IDs by exact equality for account comparisons.
use serde::{Deserialize, Serialize};

type Key = u64;
const GAS: &str = "gas_fee_treasury";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fees {
    #[serde(deserialize_with = "Option::deserialize")]
    fee_paid: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    fee_burned: Option<String>,
    #[serde(deserialize_with = "Option::deserialize")]
    fee_treasury: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Account {
    account_id: Key,
    liquid: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Supply {
    circulating: String,
    total: String,
    burned: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Balance {
    Unread {},
    Read {
        #[serde(deserialize_with = "Option::deserialize")]
        prior: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    funder: Key,
    bucket: String,
    amount: String,
    fees: Fees,
    // After the host checks nonce. A null account means missing. A null
    // supply means not yet supplied. Account ID uses raw stored bytes.
    #[serde(deserialize_with = "Option::deserialize")]
    account: Option<Account>,
    #[serde(deserialize_with = "Option::deserialize")]
    supply: Option<Supply>,
    target: Balance,
    gas: Balance,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Claim {
    #[serde(deserialize_with = "Option::deserialize")]
    owner_account: Option<Key>,
    claim_owner: Key,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Allocation {
    recipient: Key,
    claimed: String,
    allocated: String,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Input {
    // Front door before the nonce check and quote. Replay starts at Event.
    Action {
        funding_id: String,
        funder: String,
        bucket: String,
        amount: String,
    },
    Event {
        fees: Fees,
        funding_id: String,
        funder: String,
    },
    // After the host checks the reserved controller namespace.
    Target {
        bucket: String,
        amount: String,
    },
    Settle {
        request: Box<Settlement>,
    },
    // After Preview use effective policy_epoch and the native canonical
    // user-account parser. Pass post-debit liquid and both untouched balances.
    Pruning {
        minimum_deposit: String,
        ordinary: bool,
        liquid: String,
        vested: String,
        restricted: String,
    },
    Grant {
        issued: bool,
    },
    Claim {
        funder: Key,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Claim>,
    },
    Allocation {
        funder: Key,
        staged: bool,
        #[serde(deserialize_with = "Option::deserialize")]
        row: Option<Allocation>,
    },
    AccountAgain {
        present: bool,
    },
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decision {
    InvalidEncoding,
    IncompleteFees,
    FeeSplitOverflow,
    FeeMismatch,
    EmptyFundingId,
    EmptyFunder,
    EmptyTarget,
    ZeroAmount,
    CheckActionNonceThenQuote,
    EmptyRecipientBucket,
    NoncanonicalRecipient,
    UnsupportedRecipient,
    DirectTreasuryFunder,
    CheckAccountGuard,
    UnsupportedTarget,
    CheckNonceThenReadAccount,
    MissingAccount,
    AccountMismatch,
    DebitOverflow,
    InsufficientLiquid,
    ReadSupply,
    InsufficientCirculation,
    ReadTarget,
    TargetOverflow,
    InsufficientFeeCirculation,
    InsufficientBurnSupply,
    BurnOverflow,
    ReadGas,
    GasOverflow,
    CirculationExceedsTotal,
    // Sparse edits. Null gas means no separate gas key write. Preserve
    // total_issued, other balances and unrelated treasury entries.
    Preview {
        liquid: Box<str>,
        circulating: Box<str>,
        total: Box<str>,
        burned: Box<str>,
        target: Box<str>,
        gas: Option<Box<str>>,
    },
    ReadBaseGrant,
    NextBaseClaim,
    NextStagedAllocation,
    NextBaseAllocation,
    ReadAccountAgain,
    KeepAccount,
    PruneAccount,
    NoAccountEdit,
}

fn amount(text: &str) -> Result<u128, Decision> {
    if text.len() > 39
        || (text.len() > 1 && text.starts_with('0'))
        || !text.bytes().all(|b| b.is_ascii_digit())
    {
        return Err(Decision::InvalidEncoding);
    }
    text.parse().map_err(|_| Decision::InvalidEncoding)
}

fn fees(fields: &Fees) -> Result<(u128, u128, u128), Decision> {
    use self::Decision::*;
    match (&fields.fee_paid, &fields.fee_burned, &fields.fee_treasury) {
        (None, None, None) => Ok((0, 0, 0)),
        (Some(p), Some(b), Some(t)) => {
            let (paid, burn, credit) = (amount(p)?, amount(b)?, amount(t)?);
            if burn.checked_add(credit).ok_or(FeeSplitOverflow)? != paid {
                return Err(FeeMismatch);
            }
            Ok((paid, burn, credit))
        }
        _ => Err(IncompleteFees),
    }
}

fn allowed(bucket: &str) -> bool {
    matches!(
        bucket,
        "staking_reward_pool"
            | "node_service_reward_pool"
            | "ecosystem_pool"
            | "restricted_starter_claim_liveops_pool"
            | "security_reserve"
    )
}

fn event(fields: &Fees, funding_id: &str, funder: &str) -> Result<Decision, Decision> {
    use self::Decision::*;
    fees(fields)?;
    let funder = funder.trim();
    if funding_id.trim().is_empty() {
        return Err(EmptyFundingId);
    }
    if funder.is_empty() {
        return Err(EmptyFunder);
    }
    if let Some(raw) = funder.strip_prefix("treasury:") {
        let bucket = raw.trim();
        return Err(if bucket.is_empty() {
            EmptyRecipientBucket
        } else if raw != bucket {
            NoncanonicalRecipient
        } else if !allowed(bucket) {
            UnsupportedRecipient
        } else {
            DirectTreasuryFunder
        });
    }
    Ok(CheckAccountGuard)
}

fn prior(balance: Balance, unread: Decision) -> Result<Option<u128>, Decision> {
    match balance {
        Balance::Unread {} => Err(unread),
        Balance::Read { prior } => prior.as_deref().map(amount).transpose(),
    }
}

// The native helper prefers the current event's staged credit over a view
// read. GAS itself is NOT a legal funding target under this version.
fn route_gas(
    bucket: &str,
    target: u128,
    gas: Balance,
    credit: u128,
) -> Result<(u128, Option<u128>), Decision> {
    use self::Decision::*;
    if bucket == GAS {
        return Ok((target.checked_add(credit).ok_or(GasOverflow)?, None));
    }
    let before = prior(gas, ReadGas)?;
    if credit == 0 && before.is_none() {
        return Ok((target, None));
    }
    let next = before.unwrap_or(0).checked_add(credit).ok_or(GasOverflow)?;
    Ok((target, Some(next)))
}

fn settle(r: Settlement) -> Result<Decision, Decision> {
    use self::Decision::*;
    let (paid, burn, credit) = fees(&r.fees)?;
    let bucket = r.bucket.trim();
    if !allowed(bucket) {
        return Err(UnsupportedTarget);
    }
    let principal = amount(&r.amount)?;
    if principal == 0 {
        return Err(ZeroAmount);
    }
    let account = r.account.ok_or(MissingAccount)?;
    if account.account_id != r.funder {
        return Err(AccountMismatch);
    }
    let debit = principal.checked_add(paid).ok_or(DebitOverflow)?;
    let liquid = amount(&account.liquid)?
        .checked_sub(debit)
        .ok_or(InsufficientLiquid)?;
    let supply = r.supply.ok_or(ReadSupply)?;
    let mut circulating = amount(&supply.circulating)?
        .checked_sub(principal)
        .ok_or(InsufficientCirculation)?;
    let mut target = prior(r.target, ReadTarget)?
        .unwrap_or(0)
        .checked_add(principal)
        .ok_or(TargetOverflow)?;
    let mut total = amount(&supply.total)?;
    let mut burned = amount(&supply.burned)?;
    let mut gas = None;
    // An absent or all-zero triplet returns the funded supply immediately.
    if paid != 0 {
        circulating = circulating
            .checked_sub(paid)
            .ok_or(InsufficientFeeCirculation)?;
        total = total.checked_sub(burn).ok_or(InsufficientBurnSupply)?;
        burned = burned.checked_add(burn).ok_or(BurnOverflow)?;
        (target, gas) = route_gas(bucket, target, r.gas, credit)?;
        if circulating > total {
            return Err(CirculationExceedsTotal);
        }
    }
    Ok(Preview {
        liquid: liquid.to_string().into_boxed_str(),
        circulating: circulating.to_string().into_boxed_str(),
        total: total.to_string().into_boxed_str(),
        burned: burned.to_string().into_boxed_str(),
        target: target.to_string().into_boxed_str(),
        gas: gas.map(|v| v.to_string().into_boxed_str()),
    })
}

fn evaluate(input: Input) -> Result<Decision, Decision> {
    use self::{Decision::*, Input as I};

    Ok(match input {
        I::Action {
            funding_id,
            funder,
            bucket,
            amount: value,
        } => {
            if funding_id.trim().is_empty() {
                EmptyFundingId
            } else if funder.trim().is_empty() {
                EmptyFunder
            } else if bucket.trim().is_empty() {
                EmptyTarget
            } else if amount(&value)? == 0 {
                ZeroAmount
            } else {
                CheckActionNonceThenQuote
            }
        }
        I::Event {
            fees,
            funding_id,
            funder,
        } => return event(&fees, &funding_id, &funder),
        I::Target {
            bucket,
            amount: value,
        } => {
            if !allowed(bucket.trim()) {
                UnsupportedTarget
            } else if amount(&value)? == 0 {
                ZeroAmount
            } else {
                CheckNonceThenReadAccount
            }
        }
        I::Settle { request } => return settle(*request),
        I::Pruning {
            minimum_deposit,
            ordinary,
            liquid,
            vested,
            restricted,
        } => {
            if amount(&minimum_deposit)? > 0
                && ordinary
                && amount(&liquid)? == 0
                && amount(&vested)? == 0
                && amount(&restricted)? == 0
            {
                ReadBaseGrant
            } else {
                KeepAccount
            }
        }
        I::Grant { issued: true } => KeepAccount,
        I::Grant { issued: false } => NextBaseClaim,
        I::Claim { row: None, .. } => NextStagedAllocation,
        I::Claim {
            funder,
            row: Some(c),
        } => {
            if c.owner_account.unwrap_or(c.claim_owner) == funder {
                KeepAccount
            } else {
                NextBaseClaim
            }
        }
        // Scan edits followed by base, even for overlapping bucket keys.
        I::Allocation {
            funder,
            staged,
            row,
        } => match row {
            Some(b) if b.recipient == funder && amount(&b.claimed)? < amount(&b.allocated)? => {
                KeepAccount
            }
            Some(_) if staged => NextStagedAllocation,
            Some(_) => NextBaseAllocation,
            None if staged => NextBaseAllocation,
            None => ReadAccountAgain,
        },
        I::AccountAgain { present: true } => PruneAccount,
        I::AccountAgain { present: false } => NoAccountEdit,
    })
}

pub fn decide(input: Input) -> Decision {
    match evaluate(input) {
        Ok(step) | Err(step) => step,
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Account, Allocation, Balance, Claim, Decision, Decision::*, Fees, GAS, Input as I,
        Settlement, Supply, decide, route_gas,
    };

    fn split(paid: &str, burned: &str, treasury: &str) -> Fees {
        Fees {
            fee_paid: Some(paid.into()),
            fee_burned: Some(burned.into()),
            fee_treasury: Some(treasury.into()),
        }
    }

    fn absent() -> Fees {
        Fees {
            fee_paid: None,
            fee_burned: None,
            fee_treasury: None,
        }
    }

    fn read(value: Option<&str>) -> Balance {
        Balance::Read {
            prior: value.map(str::to_owned),
        }
    }

    fn request() -> Settlement {
        Settlement {
            funder: 7,
            bucket: "ecosystem_pool".into(),
            amount: "10".into(),
            fees: split("3", "1", "2"),
            account: Some(Account {
                account_id: 7,
                liquid: "30".into(),
            }),
            supply: Some(Supply {
                circulating: "100".into(),
                total: "120".into(),
                burned: "8".into(),
            }),
            target: read(Some("20")),
            gas: read(Some("5")),
        }
    }

    fn run(change: impl FnOnce(&mut Settlement)) -> Decision {
        let mut request = request();
        change(&mut request);
        decide(I::Settle {
            request: Box::new(request),
        })
    }

    #[test]
    fn event_triplet_errors_precede_blank_ids_and_reject_noncanonical_amounts() {
        let check = |fees| {
            decide(I::Event {
                fees,
                funding_id: " ".into(),
                funder: "".into(),
            })
        };
        let mut missing = absent();
        missing.fee_paid = Some("0".into());
        assert_eq!(check(missing), IncompleteFees);
        assert_eq!(check(split("0", "1", "0")), FeeMismatch);
        assert_eq!(check(split("1", &u128::MAX.to_string(), "1")), FeeSplitOverflow);
        assert_eq!(check(absent()), EmptyFundingId);
        for invalid in [
            "",
            "01",
            "-1",
            "+1",
            " 1",
            "340282366920938463463374607431768211456",
        ] {
            assert_eq!(run(|r| r.amount = invalid.into()), InvalidEncoding);
        }
    }

    #[test]
    fn action_does_not_preempt_quote_or_event_funder_gate() {
        let check = |funder: &str| {
            decide(I::Event {
                fees: absent(),
                funding_id: "x".into(),
                funder: funder.into(),
            })
        };
        let action = I::Action {
            funding_id: "x".into(),
            funder: "treasury:".into(),
            bucket: GAS.into(),
            amount: "1".into(),
        };
        assert_eq!(decide(action), CheckActionNonceThenQuote);
        assert_eq!(check(" treasury: "), EmptyRecipientBucket);
        assert_eq!(check("treasury: ecosystem_pool"), NoncanonicalRecipient);
        assert_eq!(check("treasury:gas_fee_treasury"), UnsupportedRecipient);
        assert_eq!(check(" treasury:ecosystem_pool "), DirectTreasuryFunder);
        assert_eq!(check(" user "), CheckAccountGuard);
    }

    #[test]
    fn direct_funding_uses_five_buckets_and_precedes_amount_check() {
        let check = |bucket: &str, value: &str| {
            decide(I::Target {
                bucket: bucket.into(),
                amount: value.into(),
            })
        };
        for bucket in [
            "staking_reward_pool",
            "node_service_reward_pool",
            " ecosystem_pool ",
            "restricted_starter_claim_liveops_pool",
            "security_reserve",
        ] {
            assert_eq!(check(bucket, "1"), CheckNonceThenReadAccount);
        }
        assert_eq!(check(GAS, "0"), UnsupportedTarget);
        assert_eq!(check("security_reserve", "0"), ZeroAmount);
        assert_eq!(run(|r| r.bucket = GAS.into()), UnsupportedTarget);
    }

    #[test]
    fn account_and_debit_checks_precede_supply_and_target() {
        assert_eq!(run(|r| r.account = None), MissingAccount);
        assert_eq!(run(|r| r.funder = 8), AccountMismatch);
        assert_eq!(run(|r| r.amount = u128::MAX.to_string()), DebitOverflow);
        assert_eq!(run(|r| r.amount = "28".into()), InsufficientLiquid);
        assert_eq!(run(|r| r.supply = None), ReadSupply);
        assert_eq!(run(|r| r.target = Balance::Unread {}), ReadTarget);
        let result = run(|r| {
            r.supply.as_mut().unwrap().circulating = "9".into();
            r.target = Balance::Unread {};
        });
        assert_eq!(result, InsufficientCirculation);
    }

    #[test]
    fn principal_credit_precedes_fee_sufficiency_then_burn_and_gas() {
        let max = u128::MAX.to_string();
        let check = |target, circulating: &str, total: &str, burned: &str| {
            run(|r| {
                r.target = target;
                r.supply = Some(Supply {
                    circulating: circulating.into(),
                    total: total.into(),
                    burned: burned.into(),
                });
                r.gas = Balance::Unread {};
            })
        };
        assert_eq!(check(read(Some(&max)), "10", "0", &max), TargetOverflow);
        assert_eq!(check(read(None), "12", "0", &max), InsufficientFeeCirculation);
        assert_eq!(check(read(None), "13", "0", &max), InsufficientBurnSupply);
        assert_eq!(check(read(None), "13", "1", &max), BurnOverflow);
        assert_eq!(check(read(None), "100", "1", "0"), ReadGas);
        assert_eq!(run(|r| r.gas = read(Some(&max))), GasOverflow);
        let invalid = run(|r| r.supply.as_mut().unwrap().total = "1".into());
        assert_eq!(invalid, CirculationExceedsTotal);
    }

    #[test]
    fn preview_accumulates_latest_bucket_and_burns_only_the_quoted_part() {
        assert_eq!(
            run(|_| {}),
            Preview {
                liquid: "17".into(),
                circulating: "87".into(),
                total: "119".into(),
                burned: "9".into(),
                target: "30".into(),
                gas: Some("7".into()),
            }
        );
        let next = run(|r| r.target = read(Some("30")));
        assert!(matches!(next, Preview { target, .. } if &*target == "40"));
        // Internal staged credit consumes no new read. This does not admit GAS.
        assert_eq!(route_gas(GAS, 30, Balance::Unread {}, 2), Ok((32, None)));
    }

    #[test]
    fn zero_fee_skips_gas_and_legacy_maximum_is_exact() {
        let max = u128::MAX.to_string();
        let check = |fees| {
            run(|r| {
                r.amount = max.clone();
                r.fees = fees;
                r.account.as_mut().unwrap().liquid = max.clone();
                r.supply.as_mut().unwrap().circulating = max.clone();
                r.target = read(None);
                r.gas = Balance::Unread {};
            })
        };
        let legacy = check(absent());
        assert_eq!(legacy, check(split("0", "0", "0")));
        assert!(matches!(legacy, Preview { target, gas: None, .. } if &*target == max.as_str()));
    }

    #[test]
    fn full_burn_retains_only_an_existing_gas_entry() {
        let check = |gas| {
            run(|r| {
                r.fees = split("3", "3", "0");
                r.gas = gas;
            })
        };
        assert_eq!(check(Balance::Unread {}), ReadGas);
        assert!(matches!(check(read(None)), Preview { gas: None, .. }));
        assert!(matches!(check(read(Some("0"))), Preview { gas: Some(v), .. } if &*v == "0"));
    }

    #[test]
    fn pruning_uses_the_policy_then_base_grant_and_claim_owners() {
        let check = |ordinary, restricted: &str| {
            decide(I::Pruning {
                minimum_deposit: "1".into(),
                ordinary,
                liquid: "0".into(),
                vested: "0".into(),
                restricted: restricted.into(),
            })
        };
        assert_eq!(check(false, "0"), KeepAccount);
        assert_eq!(check(true, "1"), KeepAccount);
        assert_eq!(check(true, "0"), ReadBaseGrant);
        assert_eq!(decide(I::Grant { issued: true }), KeepAccount);
        assert_eq!(decide(I::Grant { issued: false }), NextBaseClaim);
        let claim = |owner_account| {
            decide(I::Claim {
                funder: 7,
                row: Some(Claim {
                    owner_account,
                    claim_owner: 7,
                }),
            })
        };
        assert_eq!(claim(None), KeepAccount);
        assert_eq!(claim(Some(8)), NextBaseClaim);
    }

    #[test]
    fn unclaimed_base_bucket_still_protects_a_drained_account_after_edits() {
        let step = |staged, row| decide(I::Allocation { funder: 7, staged, row });
        let bucket = |claimed: &str| {
            Some(Allocation {
                recipient: 7,
                allocated: "2".into(),
                claimed: claimed.into(),
            })
        };
        assert_eq!(step(true, bucket("2")), NextStagedAllocation);
        assert_eq!(step(true, None), NextBaseAllocation);
        assert_eq!(step(false, bucket("1")), KeepAccount);
        assert_eq!(step(false, None), ReadAccountAgain);
        assert_eq!(decide(I::AccountAgain { present: true }), PruneAccount);
        assert_eq!(decide(I::AccountAgain { present: false }), NoAccountEdit);
    }
}
