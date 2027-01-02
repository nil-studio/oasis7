//! Borrowed checked monetary replay for a native AgentClaimed event.
use crate::{
    DomainEvent, MainTokenAccountBalance, MainTokenSupplyState,
    agent_claims::{
        AgentClaimFundingFailure, auto_restricted_starter_claim_amount,
        checked_claim_upfront_funding,
    },
    main_token::{
        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM,
        MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL as LIVEOPS,
    },
};
use std::fmt;

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

/// Earlier accepted absolute values at the native account and treasury keys.
pub struct ClaimMonetaryRead<'a> {
    pub account: Option<&'a MainTokenAccountBalance>,
    pub supply: &'a MainTokenSupplyState,
    pub liveops: u128,
    pub ecosystem: u128,
    pub active_restricted_grant: bool,
}

/// Detached result. The account ID may borrow a historical alias from the
/// retained row even though publication uses the action's actual account key.
#[derive(Debug)]
pub struct AgentClaimMonetaryPlan<'a> {
    pub account_id: &'a str,
    pub liquid: u128,
    pub vested: u128,
    pub restricted: u128,
    pub fee_grant: u128,
    pub supply: MainTokenSupplyState,
    pub liveops_after: Option<u128>,
    pub ecosystem_after: u128,
}

#[derive(Debug)]
pub struct AgentClaimMonetaryFailure<'a>(Failure<'a>);

#[derive(Debug)]
enum Failure<'a> {
    WrongEvent,
    NonPositiveCost(&'a str),
    EpochMismatch {
        target: &'a str,
        claimed: u64,
        paid: u64,
    },
    UpfrontOverflow {
        target: &'a str,
        activation: u128,
        bond: u128,
        upkeep: u128,
    },
    Funding(AgentClaimFundingFailure),
    AutoMismatch {
        target: &'a str,
        expected: u128,
        actual: u128,
        source: Option<&'a str>,
        reported: Option<&'a str>,
    },
    SplitMismatch {
        target: &'a str,
        slot: u8,
        restricted: u128,
        liquid: u128,
        bond_restricted: u128,
        bond_liquid: u128,
    },
    TreasuryShort {
        current: u128,
        amount: u128,
    },
    RestrictedOverflow {
        actor: &'a str,
        current: u128,
        amount: u128,
    },
    CirculatingOverflow {
        current: u128,
        amount: u128,
    },
    CirculatingExceedsTotal {
        circulating: u128,
        total: u128,
    },
    MissingAccount(&'a str),
    RestrictedShort {
        actor: &'a str,
        current: u128,
        amount: u128,
    },
    LiquidShort {
        actor: &'a str,
        current: u128,
        amount: u128,
    },
    CirculatingShort {
        circulating: u128,
        amount: u128,
    },
    BurnShort {
        total: u128,
        amount: u128,
    },
    BurnOverflow {
        current: u128,
        amount: u128,
    },
    TreasuryAmountOverflow {
        target: &'a str,
        activation: u128,
        upkeep: u128,
    },
    TreasuryCreditOverflow {
        amount: u128,
    },
}

impl fmt::Display for AgentClaimMonetaryFailure<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Failure::WrongEvent => {
                out.write_str("claim monetary preparation requires AgentClaimed")
            }
            Failure::NonPositiveCost(target) => {
                write!(out, "agent claim costs must be positive: target={target}")
            }
            Failure::EpochMismatch {
                target,
                claimed,
                paid,
            } => write!(
                out,
                "agent claim upkeep epoch mismatch: target={target} claimed={claimed} paid_through={paid}"
            ),
            Failure::UpfrontOverflow {
                target,
                activation,
                bond,
                upkeep,
            } => write!(
                out,
                "agent claim upfront overflow: target={target} activation={activation} bond={bond} upkeep={upkeep}"
            ),
            Failure::Funding(reason) => fmt::Display::fmt(reason, out),
            Failure::AutoMismatch {
                target,
                expected,
                actual,
                source,
                reported,
            } => write!(
                out,
                "agent claim auto funding mismatch: target={target} expected_amount={expected} actual_amount={actual} expected_bucket={source:?} actual_bucket={reported:?}"
            ),
            Failure::SplitMismatch {
                target,
                slot,
                restricted,
                liquid,
                bond_restricted,
                bond_liquid,
            } => write!(
                out,
                "agent claim funding split mismatch: target={target} slot={slot} upfront_restricted={restricted} upfront_liquid={liquid} bond_restricted={bond_restricted} bond_liquid={bond_liquid}"
            ),
            Failure::TreasuryShort { current, amount } => write!(
                out,
                "main token treasury insufficient: bucket={LIVEOPS} balance={current} amount={amount}"
            ),
            Failure::RestrictedOverflow {
                actor,
                current,
                amount,
            } => write!(
                out,
                "restricted starter claim credit overflow: account={actor} current={current} amount={amount}"
            ),
            Failure::CirculatingOverflow { current, amount } => write!(
                out,
                "main token circulating supply overflow: current={current} amount={amount}"
            ),
            Failure::CirculatingExceedsTotal { circulating, total } => write!(
                out,
                "main token circulating exceeds total supply: circulating={circulating} total={total}"
            ),
            Failure::MissingAccount(actor) => write!(out, "main token account not found: {actor}"),
            Failure::RestrictedShort {
                actor,
                current,
                amount,
            } => write!(
                out,
                "restricted starter claim balance insufficient: account={actor} balance={current} amount={amount}"
            ),
            Failure::LiquidShort {
                actor,
                current,
                amount,
            } => write!(
                out,
                "main token liquid balance insufficient: account={actor} balance={current} amount={amount}"
            ),
            Failure::CirculatingShort {
                circulating,
                amount,
            } => write!(
                out,
                "main token circulating supply insufficient: circulating={circulating} amount={amount}"
            ),
            Failure::BurnShort { total, amount } => write!(
                out,
                "main token total supply insufficient for burn: total={total} burn={amount}"
            ),
            Failure::BurnOverflow { current, amount } => write!(
                out,
                "main token total_burned overflow: current={current} burn={amount}"
            ),
            Failure::TreasuryAmountOverflow {
                target,
                activation,
                upkeep,
            } => write!(
                out,
                "agent claim treasury overflow: target={target} activation_treasury={activation} upkeep={upkeep}"
            ),
            Failure::TreasuryCreditOverflow { amount } => write!(
                out,
                "main token treasury overflow: bucket={ECOSYSTEM} amount={amount}"
            ),
        }
    }
}

impl<'a> From<Failure<'a>> for AgentClaimMonetaryFailure<'a> {
    fn from(failure: Failure<'a>) -> Self {
        Self(failure)
    }
}

/// Run the original native monetary replay after the event's identity and
/// exact quote fields have been validated. All dynamic data is borrowed.
pub fn prepare_agent_claim_monetary_replay<'a>(
    event: &'a DomainEvent,
    read: ClaimMonetaryRead<'a>,
) -> Result<AgentClaimMonetaryPlan<'a>, AgentClaimMonetaryFailure<'a>> {
    let DomainEvent::AgentClaimed {
        claimer_agent_id: actor,
        target_agent_id: target,
        slot_index: slot,
        activation_fee_amount: activation,
        activation_fee_burn_amount: burn,
        activation_fee_treasury_amount: treasury_activation,
        claim_bond_amount: bond,
        upfront_restricted_spent_amount: restricted_spent,
        upfront_liquid_spent_amount: liquid_spent,
        auto_issued_restricted_amount: reported_auto,
        auto_issued_restricted_source_treasury_bucket_id: reported_source,
        claim_bond_locked_restricted_amount: bond_restricted,
        claim_bond_locked_liquid_amount: bond_liquid,
        upkeep_per_epoch: upkeep,
        claimed_at_epoch: claimed,
        upkeep_paid_through_epoch: paid,
        owner_account_id,
        ..
    } = event
    else {
        return Err(Failure::WrongEvent.into());
    };
    let funding_actor = owner_account_id.as_deref().unwrap_or(actor.as_str());
    let activation = into_u128(*activation);
    let burn = into_u128(*burn);
    let treasury_activation = into_u128(*treasury_activation);
    let bond = into_u128(*bond);
    let restricted_spent = into_u128(*restricted_spent);
    let liquid_spent = into_u128(*liquid_spent);
    let reported_auto = into_u128(*reported_auto);
    let bond_restricted = into_u128(*bond_restricted);
    let bond_liquid = into_u128(*bond_liquid);
    let upkeep = into_u128(*upkeep);
    if activation == 0 || bond == 0 || upkeep == 0 {
        return Err(Failure::NonPositiveCost(target).into());
    }
    if paid < claimed {
        return Err(Failure::EpochMismatch {
            target,
            claimed: *claimed,
            paid: *paid,
        }
        .into());
    }
    let upfront = activation
        .checked_add(bond)
        .and_then(|value| value.checked_add(upkeep))
        .ok_or(Failure::UpfrontOverflow {
            target,
            activation,
            bond,
            upkeep,
        })?;
    let liquid = read.account.map_or(0, |row| row.liquid_balance);
    let mut restricted = read
        .account
        .map_or(0, |row| row.restricted_starter_claim_balance);
    let auto = auto_restricted_starter_claim_amount(
        *slot,
        liquid,
        restricted,
        read.liveops,
        upfront,
        read.active_restricted_grant,
    );
    let funding = checked_claim_upfront_funding(
        *slot,
        liquid,
        restricted.saturating_add(auto),
        activation,
        bond,
        upkeep,
    )
    .map_err(Failure::Funding)?;
    let source = (auto > 0 && funding.claim_bond.restricted_amount > 0).then_some(LIVEOPS);
    if auto != reported_auto || source != reported_source.as_deref() {
        return Err(Failure::AutoMismatch {
            target,
            expected: auto,
            actual: reported_auto,
            source,
            reported: reported_source.as_deref(),
        }
        .into());
    }
    if funding.upfront.restricted_amount != restricted_spent
        || funding.upfront.liquid_amount != liquid_spent
        || funding.claim_bond.restricted_amount != bond_restricted
        || funding.claim_bond.liquid_amount != bond_liquid
    {
        return Err(Failure::SplitMismatch {
            target,
            slot: *slot,
            restricted: restricted_spent,
            liquid: liquid_spent,
            bond_restricted,
            bond_liquid,
        }
        .into());
    }

    let mut supply = read.supply.clone();
    let mut account_id = read.account.map(|row| row.account_id.as_str());
    let liveops_after =
        if auto > 0 {
            let balance = read
                .liveops
                .checked_sub(auto)
                .ok_or(Failure::TreasuryShort {
                    current: read.liveops,
                    amount: auto,
                })?;
            account_id = account_id.or(Some(funding_actor));
            restricted = restricted
                .checked_add(auto)
                .ok_or(Failure::RestrictedOverflow {
                    actor: funding_actor,
                    current: restricted,
                    amount: auto,
                })?;
            supply.circulating_supply = supply.circulating_supply.checked_add(auto).ok_or(
                Failure::CirculatingOverflow {
                    current: supply.circulating_supply,
                    amount: auto,
                },
            )?;
            if supply.circulating_supply > supply.total_supply {
                return Err(Failure::CirculatingExceedsTotal {
                    circulating: supply.circulating_supply,
                    total: supply.total_supply,
                }
                .into());
            }
            Some(balance)
        } else {
            None
        };
    let account_id = account_id.ok_or(Failure::MissingAccount(funding_actor))?;
    restricted = restricted
        .checked_sub(restricted_spent)
        .ok_or(Failure::RestrictedShort {
            actor: funding_actor,
            current: restricted,
            amount: restricted_spent,
        })?;
    let liquid = liquid
        .checked_sub(liquid_spent)
        .ok_or(Failure::LiquidShort {
            actor: funding_actor,
            current: liquid,
            amount: liquid_spent,
        })?;
    supply.circulating_supply =
        supply
            .circulating_supply
            .checked_sub(upfront)
            .ok_or(Failure::CirculatingShort {
                circulating: supply.circulating_supply,
                amount: upfront,
            })?;
    supply.total_supply = supply
        .total_supply
        .checked_sub(burn)
        .ok_or(Failure::BurnShort {
            total: supply.total_supply,
            amount: burn,
        })?;
    supply.total_burned = supply
        .total_burned
        .checked_add(burn)
        .ok_or(Failure::BurnOverflow {
            current: supply.total_burned,
            amount: burn,
        })?;
    let treasury =
        treasury_activation
            .checked_add(upkeep)
            .ok_or(Failure::TreasuryAmountOverflow {
                target,
                activation: treasury_activation,
                upkeep,
            })?;
    let ecosystem_after = read
        .ecosystem
        .checked_add(treasury)
        .ok_or(Failure::TreasuryCreditOverflow { amount: treasury })?;
    Ok(AgentClaimMonetaryPlan {
        account_id,
        liquid,
        vested: read.account.map_or(0, |row| row.vested_balance),
        restricted,
        fee_grant: read
            .account
            .map_or(0, |row| row.restricted_fee_grant_balance),
        supply,
        liveops_after,
        ecosystem_after,
    })
}

#[cfg(test)]
#[path = "agent_claim_monetary_replay_tests.rs"]
mod tests;
