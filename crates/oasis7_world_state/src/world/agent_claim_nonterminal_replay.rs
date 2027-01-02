//! Borrowed replay for upkeep, grace and idle warnings on retained claims.

use crate::{
    AgentClaimState, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState,
    agent_claims::{AgentClaimFundingFailure, checked_claim_spend},
};
use std::fmt;

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

/// Earlier accepted values at the event's claim and owner account keys. The
/// caller checks that the Actor exists before preparing replay.
pub struct ClaimUpkeepRead<'a> {
    pub claim: Option<&'a AgentClaimState>,
    pub account: Option<&'a MainTokenAccountBalance>,
    pub supply: &'a MainTokenSupplyState,
}

#[derive(Debug)]
pub struct ClaimUpkeepPlan<'a> {
    pub account_id: &'a str,
    pub liquid: u128,
    pub vested: u128,
    pub restricted: u128,
    pub fee_grant: u128,
    pub supply: MainTokenSupplyState,
    pub ecosystem: u128,
    pub settled_at_epoch: u64,
    pub activate_owner: bool,
    paid_through: u64,
}

impl ClaimUpkeepPlan<'_> {
    pub fn apply_claim(&self, claim: &mut AgentClaimState) {
        claim.upkeep_paid_through_epoch = self.paid_through;
        claim.delinquent_since_epoch = None;
        claim.grace_deadline_epoch = None;
    }
}

#[derive(Debug)]
pub enum ClaimUpkeepReplayError<'a, E> {
    Rule(ClaimNonterminalFailure<'a>),
    Source(E),
}

#[derive(Debug)]
pub struct ClaimNonterminalFailure<'a>(Failure<'a>);

#[derive(Debug)]
enum Failure<'a> {
    WrongEvent(&'static str),
    MissingClaim(&'a str),
    Owner {
        operation: &'static str,
        target: &'a str,
        owner: &'a str,
        actor: &'a str,
    },
    NonPositiveUpkeep(&'a str),
    UpkeepOverflow {
        target: &'a str,
        upkeep: u128,
        epochs: u64,
    },
    UpkeepMismatch {
        target: &'a str,
        expected: u128,
        actual: u128,
    },
    Funding(AgentClaimFundingFailure),
    SplitMismatch {
        target: &'a str,
        slot: u8,
        restricted: u128,
        liquid: u128,
    },
    MissingAccount(&'a str),
    RestrictedShort {
        actor: &'a str,
        balance: u128,
        amount: u128,
    },
    LiquidShort {
        actor: &'a str,
        balance: u128,
        amount: u128,
    },
    CirculatingShort {
        current: u128,
        amount: u128,
    },
    TreasuryOverflow {
        amount: u128,
    },
    UnsupportedActivity,
    NonPositiveArrears(&'a str),
    GraceEpoch {
        target: &'a str,
        delinquent: u64,
        deadline: u64,
    },
    WarningEpoch {
        target: &'a str,
        warning: u64,
        forced: u64,
    },
}

impl<'a> From<Failure<'a>> for ClaimNonterminalFailure<'a> {
    fn from(value: Failure<'a>) -> Self {
        Self(value)
    }
}

impl<'a, E> From<Failure<'a>> for ClaimUpkeepReplayError<'a, E> {
    fn from(value: Failure<'a>) -> Self {
        Self::Rule(value.into())
    }
}

impl fmt::Display for ClaimNonterminalFailure<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Failure::WrongEvent(reason) => out.write_str(reason),
            Failure::MissingClaim(target) => write!(out, "agent claim not found: target={target}"),
            Failure::Owner {
                operation,
                target,
                owner,
                actor,
            } => write!(
                out,
                "agent claim {operation} owner mismatch: target={target} owner={owner} claimer={actor}"
            ),
            Failure::NonPositiveUpkeep(target) => write!(
                out,
                "agent claim upkeep settlement must be positive: target={target}"
            ),
            Failure::UpkeepOverflow {
                target,
                upkeep,
                epochs,
            } => write!(
                out,
                "agent claim upkeep overflow: target={target} upkeep={upkeep} epochs={epochs}"
            ),
            Failure::UpkeepMismatch {
                target,
                expected,
                actual,
            } => write!(
                out,
                "agent claim upkeep mismatch: target={target} expected={expected} actual={actual}"
            ),
            Failure::Funding(reason) => reason.fmt(out),
            Failure::SplitMismatch {
                target,
                slot,
                restricted,
                liquid,
            } => write!(
                out,
                "agent claim upkeep funding split mismatch: target={target} slot={slot} restricted={restricted} liquid={liquid}"
            ),
            Failure::MissingAccount(actor) => {
                write!(out, "main token account not found: {actor}")
            }
            Failure::RestrictedShort {
                actor,
                balance,
                amount,
            } => write!(
                out,
                "restricted starter claim balance insufficient: account={actor} balance={balance} amount={amount}"
            ),
            Failure::LiquidShort {
                actor,
                balance,
                amount,
            } => write!(
                out,
                "main token liquid balance insufficient: account={actor} balance={balance} amount={amount}"
            ),
            Failure::CirculatingShort { current, amount } => write!(
                out,
                "main token circulating supply insufficient: circulating={current} amount={amount}"
            ),
            Failure::TreasuryOverflow { amount } => {
                let bucket = crate::MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL;
                write!(
                    out,
                    "main token treasury overflow: bucket={bucket} amount={amount}"
                )
            }
            Failure::UnsupportedActivity => out.write_str("unsupported_claim_activity_contract"),
            Failure::NonPositiveArrears(target) => write!(
                out,
                "agent claim grace arrears must be positive: target={target}"
            ),
            Failure::GraceEpoch {
                target,
                delinquent,
                deadline,
            } => write!(
                out,
                "agent claim grace epoch mismatch: target={target} delinquent={delinquent} deadline={deadline}"
            ),
            Failure::WarningEpoch {
                target,
                warning,
                forced,
            } => write!(
                out,
                "agent claim idle warning epoch mismatch: target={target} warning={warning} forced={forced}"
            ),
        }
    }
}

fn claim_owner<'a>(
    claim: &'a AgentClaimState,
    actor: &'a str,
    target: &'a str,
    operation: &'static str,
) -> Result<(), Failure<'a>> {
    if claim.claim_owner_id == actor {
        Ok(())
    } else {
        Err(Failure::Owner {
            operation,
            target,
            owner: &claim.claim_owner_id,
            actor,
        })
    }
}

/// Select the native upkeep writes. Ecosystem is read only after checked
/// balance and supply debits. A paid caller charges evidence string lengths
/// and that treasury lookup before using the resulting detached plan.
pub fn prepare_claim_upkeep_replay<'a, E>(
    event: &'a DomainEvent,
    read: ClaimUpkeepRead<'a>,
    ecosystem_balance: impl FnOnce() -> Result<u128, E>,
) -> Result<ClaimUpkeepPlan<'a>, ClaimUpkeepReplayError<'a, E>> {
    let DomainEvent::AgentClaimUpkeepSettled {
        activity_contract_version,
        claimer_agent_id: actor,
        target_agent_id: target,
        settled_at_epoch,
        charged_epochs,
        amount,
        restricted_spent_amount,
        liquid_spent_amount,
        upkeep_paid_through_epoch,
    } = event
    else {
        return Err(
            Failure::WrongEvent("claim upkeep replay requires AgentClaimUpkeepSettled").into(),
        );
    };
    let claim = read.claim.ok_or(Failure::MissingClaim(target))?;
    claim_owner(claim, actor, target, "upkeep")?;
    let amount = into_u128(*amount);
    let restricted_spent_amount = into_u128(*restricted_spent_amount);
    let liquid_spent_amount = into_u128(*liquid_spent_amount);
    if *charged_epochs == 0 || amount == 0 {
        return Err(Failure::NonPositiveUpkeep(target).into());
    }
    let expected = claim
        .upkeep_per_epoch
        .checked_mul(u128::from(*charged_epochs))
        .ok_or(Failure::UpkeepOverflow {
            target,
            upkeep: claim.upkeep_per_epoch,
            epochs: *charged_epochs,
        })?;
    if expected != amount {
        return Err(Failure::UpkeepMismatch {
            target,
            expected,
            actual: amount,
        }
        .into());
    }
    let liquid = read.account.map_or(0, |row| row.liquid_balance);
    let restricted = read
        .account
        .map_or(0, |row| row.restricted_starter_claim_balance);
    let funding = checked_claim_spend(claim.slot_index, liquid, restricted, amount)
        .map_err(Failure::Funding)?;
    if funding.restricted_amount != restricted_spent_amount
        || funding.liquid_amount != liquid_spent_amount
    {
        return Err(Failure::SplitMismatch {
            target,
            slot: claim.slot_index,
            restricted: restricted_spent_amount,
            liquid: liquid_spent_amount,
        }
        .into());
    }
    let funding_actor = claim.owner_account_id.as_deref().unwrap_or(actor);
    let account = read.account.ok_or(Failure::MissingAccount(funding_actor))?;
    let restricted_after =
        restricted
            .checked_sub(restricted_spent_amount)
            .ok_or(Failure::RestrictedShort {
                actor: funding_actor,
                balance: restricted,
                amount: restricted_spent_amount,
            })?;
    let liquid_after = liquid
        .checked_sub(liquid_spent_amount)
        .ok_or(Failure::LiquidShort {
            actor: funding_actor,
            balance: liquid,
            amount: liquid_spent_amount,
        })?;
    let mut supply = read.supply.clone();
    supply.circulating_supply =
        supply
            .circulating_supply
            .checked_sub(amount)
            .ok_or(Failure::CirculatingShort {
                current: supply.circulating_supply,
                amount,
            })?;
    let ecosystem = ecosystem_balance()
        .map_err(ClaimUpkeepReplayError::Source)?
        .checked_add(amount)
        .ok_or(Failure::TreasuryOverflow { amount })?;
    if *activity_contract_version > 1 {
        return Err(Failure::UnsupportedActivity.into());
    }
    Ok(ClaimUpkeepPlan {
        account_id: &account.account_id,
        liquid: liquid_after,
        vested: account.vested_balance,
        restricted: restricted_after,
        fee_grant: account.restricted_fee_grant_balance,
        supply,
        ecosystem,
        settled_at_epoch: *settled_at_epoch,
        activate_owner: *activity_contract_version == 0,
        paid_through: *upkeep_paid_through_epoch,
    })
}

#[derive(Debug)]
pub enum ClaimWarningUpdate {
    Grace { delinquent: u64, deadline: u64 },
    Idle { warning: u64 },
}

impl ClaimWarningUpdate {
    pub fn apply(self, claim: &mut AgentClaimState) {
        match self {
            Self::Grace {
                delinquent,
                deadline,
            } => {
                claim.delinquent_since_epoch = Some(delinquent);
                claim.grace_deadline_epoch = Some(deadline);
            }
            Self::Idle { warning } => claim.idle_warning_emitted_at_epoch = Some(warning),
        }
    }
}

/// The inputs have already passed Actor existence and raw target lookup.
/// These recorded warnings update only the claim; activity, treasury, and
/// the global due-epoch marker are unaffected.
pub fn prepare_claim_grace_or_warning<'a>(
    event: &'a DomainEvent,
    claim: &'a AgentClaimState,
) -> Result<ClaimWarningUpdate, ClaimNonterminalFailure<'a>> {
    match event {
        DomainEvent::AgentClaimEnteredGrace {
            claimer_agent_id: actor,
            target_agent_id: target,
            delinquent_since_epoch: delinquent,
            grace_deadline_epoch: deadline,
            upkeep_arrears_amount,
        } => {
            claim_owner(claim, actor, target, "grace")?;
            if *upkeep_arrears_amount == 0 {
                return Err(Failure::NonPositiveArrears(target).into());
            }
            if deadline < delinquent {
                return Err(Failure::GraceEpoch {
                    target,
                    delinquent: *delinquent,
                    deadline: *deadline,
                }
                .into());
            }
            Ok(ClaimWarningUpdate::Grace {
                delinquent: *delinquent,
                deadline: *deadline,
            })
        }
        DomainEvent::AgentClaimIdleWarning {
            claimer_agent_id: actor,
            target_agent_id: target,
            warning_emitted_at_epoch: warning,
            forced_reclaim_at_epoch: forced,
        } => {
            claim_owner(claim, actor, target, "idle warning")?;
            if forced < warning {
                return Err(Failure::WarningEpoch {
                    target,
                    warning: *warning,
                    forced: *forced,
                }
                .into());
            }
            Ok(ClaimWarningUpdate::Idle { warning: *warning })
        }
        _ => Err(Failure::WrongEvent(
            "claim warning replay requires a grace or idle warning event",
        )
        .into()),
    }
}

#[cfg(test)]
#[path = "agent_claim_nonterminal_replay_tests.rs"]
mod tests;
