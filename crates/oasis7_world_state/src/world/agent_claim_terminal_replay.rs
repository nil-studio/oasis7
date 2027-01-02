//! Borrowed monetary replay for native terminal agent claims.

use crate::{
    AgentClaimState, DomainEvent, MainTokenAccountBalance, MainTokenSupplyState,
    RestrictedStarterClaimGrantState,
    agent_claims::{ClaimBondRefundFailure, checked_claim_bond_refund},
    main_token::{
        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM,
        MAIN_TOKEN_TREASURY_BUCKET_SLASH as SLASH, RestrictedStarterClaimGrantStatus,
        RestrictedStarterClaimRefundSink as Sink,
    },
};
use std::fmt;

#[inline]
fn into_u128<T: Into<u128>>(v: T) -> u128 {
    v.into()
}

/// A reader supplies the earlier accepted facts at the original outer keys.
/// The Actor existence check precedes claim replay, as in Hot publication.
pub struct ClaimTerminalRead<'a> {
    pub claim: Option<&'a AgentClaimState>,
    pub account: Option<&'a MainTokenAccountBalance>,
    pub supply: &'a MainTokenSupplyState,
    pub grant: Option<&'a RestrictedStarterClaimGrantState>,
}

#[derive(Debug)]
pub struct TerminalClaimAccount<'a> {
    pub account_id: &'a str,
    pub liquid: u128,
    pub vested: u128,
    pub restricted: u128,
    pub fee_grant: u128,
}

#[derive(Debug)]
pub struct AgentClaimTerminalPlan<'a> {
    pub account: Option<TerminalClaimAccount<'a>>,
    pub supply: MainTokenSupplyState,
    /// Absolute, unique writes in native application order. A written zero
    /// is present. Refunds to Ecosystem or Slash use that same slot.
    pub treasury: [Option<(&'a str, u128)>; 3],
}

#[derive(Debug)]
pub enum AgentClaimTerminalReplayError<'a, E> {
    Rule(ClaimTerminalFailure<'a>),
    Source(E),
}

#[derive(Debug)]
pub struct ClaimTerminalFailure<'a>(Failure<'a>);

#[derive(Debug)]
enum Failure<'a> {
    WrongEvent,
    MissingClaim(&'a str),
    Owner {
        operation: &'static str,
        target: &'a str,
        owner: &'a str,
        actor: &'a str,
    },
    ReleaseTotal {
        target: &'a str,
        expected: u128,
        actual: u128,
    },
    ReclaimSettlement {
        target: &'a str,
        collected: u128,
        penalty: u128,
        refund: u128,
    },
    Bond(ClaimBondRefundFailure),
    Provenance {
        operation: &'static str,
        target: &'a str,
        restricted: u128,
        liquid: u128,
        total: u128,
    },
    Sink {
        operation: &'static str,
        target: &'a str,
        expected_sink: Sink,
        expected_bucket: &'a str,
        sink: Sink,
        bucket: &'a str,
    },
    TreasuryOverflow {
        bucket: &'a str,
        amount: u128,
    },
    RestrictedOverflow {
        actor: &'a str,
        current: u128,
        amount: u128,
    },
    CirculatingRefundOverflow {
        operation: &'static str,
        target: &'a str,
        liquid: u128,
        restricted: u128,
    },
    LiquidOverflow {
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
}

impl<'a, E> From<Failure<'a>> for AgentClaimTerminalReplayError<'a, E> {
    fn from(value: Failure<'a>) -> Self {
        Self::Rule(ClaimTerminalFailure(value))
    }
}

impl fmt::Display for ClaimTerminalFailure<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.0 {
            Failure::WrongEvent => {
                out.write_str("claim terminal preparation requires a supported event")
            }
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
            Failure::ReleaseTotal {
                target,
                expected,
                actual,
            } => write!(
                out,
                "agent claim release refund mismatch: target={target} expected={expected} actual={actual}"
            ),
            Failure::ReclaimSettlement {
                target,
                collected,
                penalty,
                refund,
            } => write!(
                out,
                "agent claim reclaim settlement mismatch: target={target} collected={collected} penalty={penalty} refund={refund}"
            ),
            Failure::Bond(reason) => reason.fmt(out),
            Failure::Provenance {
                operation,
                target,
                restricted,
                liquid,
                total,
            } => write!(
                out,
                "agent claim {operation} refund provenance mismatch: target={target} restricted={restricted} liquid={liquid} total={total}"
            ),
            Failure::Sink {
                operation,
                target,
                expected_sink,
                expected_bucket,
                sink,
                bucket,
            } => write!(
                out,
                "agent claim {operation} restricted refund sink mismatch: target={target} expected={expected_sink:?}/{expected_bucket} actual={sink:?}/{bucket}"
            ),
            Failure::TreasuryOverflow { bucket, amount } => {
                write!(
                    out,
                    "main token treasury overflow: bucket={bucket} amount={amount}"
                )
            }
            Failure::RestrictedOverflow {
                actor,
                current,
                amount,
            } => write!(
                out,
                "restricted starter claim credit overflow: account={actor} current={current} amount={amount}"
            ),
            Failure::CirculatingRefundOverflow {
                operation,
                target,
                liquid,
                restricted,
            } => write!(
                out,
                "agent claim {operation} circulating refund overflow: target={target} liquid={liquid} restricted={restricted}"
            ),
            Failure::LiquidOverflow {
                actor,
                current,
                amount,
            } => write!(
                out,
                "main token liquid credit overflow: account={actor} current={current} amount={amount}"
            ),
            Failure::CirculatingOverflow { current, amount } => write!(
                out,
                "main token circulating supply overflow: current={current} amount={amount}"
            ),
            Failure::CirculatingExceedsTotal { circulating, total } => write!(
                out,
                "main token circulating exceeds total supply: circulating={circulating} total={total}"
            ),
        }
    }
}

#[derive(Clone, Copy)]
enum TerminalKind {
    Release,
    Reclaim {
        arrears: u128,
        collected: u128,
        penalty: u128,
    },
}

impl TerminalKind {
    fn label(self) -> &'static str {
        match self {
            Self::Release => "release",
            Self::Reclaim { .. } => "reclaim",
        }
    }
}

#[derive(Clone, Copy)]
struct Refund<'a> {
    total: u128,
    restricted: u128,
    liquid: u128,
    sink: Sink,
    bucket: &'a str,
}

/// The real retained event and the outer keys it reads and updates.
pub struct AgentClaimTerminalEvent<'a> {
    actor: &'a str,
    target: &'a str,
    epoch: u64,
    kind: TerminalKind,
    refund: Refund<'a>,
}

impl<'a> AgentClaimTerminalEvent<'a> {
    pub fn from_domain_event(event: &'a DomainEvent) -> Result<Self, ClaimTerminalFailure<'a>> {
        let (actor, target, epoch, kind, total, restricted, liquid, sink, bucket) = match event {
            DomainEvent::AgentClaimReleased {
                claimer_agent_id,
                target_agent_id,
                released_at_epoch,
                refunded_bond_amount,
                refunded_bond_restricted_amount,
                refunded_bond_liquid_amount,
                refunded_bond_restricted_sink,
                refunded_bond_restricted_sink_bucket_id,
            } => (
                claimer_agent_id,
                target_agent_id,
                *released_at_epoch,
                TerminalKind::Release,
                into_u128(*refunded_bond_amount),
                into_u128(*refunded_bond_restricted_amount),
                into_u128(*refunded_bond_liquid_amount),
                *refunded_bond_restricted_sink,
                refunded_bond_restricted_sink_bucket_id,
            ),
            DomainEvent::AgentClaimReclaimed {
                claimer_agent_id,
                target_agent_id,
                reclaimed_at_epoch,
                upkeep_arrears_amount,
                collected_upkeep_amount,
                penalty_amount,
                refunded_bond_amount,
                refunded_bond_restricted_amount,
                refunded_bond_liquid_amount,
                refunded_bond_restricted_sink,
                refunded_bond_restricted_sink_bucket_id,
                ..
            } => (
                claimer_agent_id,
                target_agent_id,
                *reclaimed_at_epoch,
                TerminalKind::Reclaim {
                    arrears: into_u128(*upkeep_arrears_amount),
                    collected: into_u128(*collected_upkeep_amount),
                    penalty: into_u128(*penalty_amount),
                },
                into_u128(*refunded_bond_amount),
                into_u128(*refunded_bond_restricted_amount),
                into_u128(*refunded_bond_liquid_amount),
                *refunded_bond_restricted_sink,
                refunded_bond_restricted_sink_bucket_id,
            ),
            _ => return Err(ClaimTerminalFailure(Failure::WrongEvent)),
        };
        Ok(Self {
            actor,
            target,
            epoch,
            kind,
            refund: Refund {
                total,
                restricted,
                liquid,
                sink,
                bucket,
            },
        })
    }

    pub fn publication(&self) -> (&'a str, &'a str, u64) {
        (self.actor, self.target, self.epoch)
    }

    /// Read treasury balances lazily in native replay order. A paid caller
    /// charges the borrowed evidence string lengths and each treasury lookup.
    /// A failed plan exposes no writes.
    pub fn prepare<E>(
        &self,
        read: ClaimTerminalRead<'a>,
        mut treasury_balance: impl FnMut(&str) -> Result<u128, E>,
    ) -> Result<AgentClaimTerminalPlan<'a>, AgentClaimTerminalReplayError<'a, E>> {
        let claim = read.claim.ok_or(Failure::MissingClaim(self.target))?;
        if claim.claim_owner_id != self.actor {
            return Err(Failure::Owner {
                operation: self.kind.label(),
                target: self.target,
                owner: &claim.claim_owner_id,
                actor: self.actor,
            }
            .into());
        }
        let (collected, penalty) = self.validate_amounts(claim)?;
        self.validate_refund(claim, read.grant, collected.saturating_add(penalty))?;
        let mut plan = AgentClaimTerminalPlan {
            account: read.account.map(|row| TerminalClaimAccount {
                account_id: &row.account_id,
                liquid: row.liquid_balance,
                vested: row.vested_balance,
                restricted: row.restricted_starter_claim_balance,
                fee_grant: row.restricted_fee_grant_balance,
            }),
            supply: read.supply.clone(),
            treasury: [None; 3],
        };
        if collected > 0 {
            plan.add_treasury(ECOSYSTEM, collected, &mut treasury_balance)?;
        }
        if penalty > 0 {
            plan.add_treasury(SLASH, penalty, &mut treasury_balance)?;
        }
        let funding_actor = claim.owner_account_id.as_deref().unwrap_or(self.actor);
        if matches!(self.kind, TerminalKind::Release) || self.refund.total > 0 {
            self.apply_refund(&mut plan, funding_actor, &mut treasury_balance)?;
        }
        Ok(plan)
    }

    fn validate_amounts(&self, claim: &AgentClaimState) -> Result<(u128, u128), Failure<'a>> {
        match self.kind {
            TerminalKind::Release => {
                if self.refund.total != claim.locked_bond_amount {
                    return Err(Failure::ReleaseTotal {
                        target: self.target,
                        expected: claim.locked_bond_amount,
                        actual: self.refund.total,
                    });
                }
                Ok((0, 0))
            }
            TerminalKind::Reclaim {
                arrears,
                collected,
                penalty,
            } => {
                let expected_collected = claim.locked_bond_amount.min(arrears);
                let remaining = claim.locked_bond_amount.saturating_sub(expected_collected);
                let expected_penalty =
                    remaining.saturating_mul(u128::from(claim.forced_reclaim_penalty_bps)) / 10_000;
                if expected_collected != collected
                    || expected_penalty != penalty
                    || remaining.saturating_sub(expected_penalty) != self.refund.total
                {
                    return Err(Failure::ReclaimSettlement {
                        target: self.target,
                        collected,
                        penalty,
                        refund: self.refund.total,
                    });
                }
                Ok((collected, penalty))
            }
        }
    }

    fn validate_refund(
        &self,
        claim: &'a AgentClaimState,
        grant: Option<&'a RestrictedStarterClaimGrantState>,
        consumed: u128,
    ) -> Result<(), Failure<'a>> {
        let expected = checked_claim_bond_refund(
            claim.claim_bond_locked_restricted_amount,
            claim.claim_bond_locked_liquid_amount,
            consumed,
        )
        .map_err(Failure::Bond)?;
        let Refund {
            total,
            restricted,
            liquid,
            sink,
            bucket,
        } = self.refund;
        if expected.restricted_amount != restricted
            || expected.liquid_amount != liquid
            || restricted.saturating_add(liquid) != total
        {
            return Err(Failure::Provenance {
                operation: self.kind.label(),
                target: self.target,
                restricted,
                liquid,
                total,
            });
        }
        let (expected_sink, expected_bucket) = claim_terminal_refund_source(claim, grant);
        let expected_bucket = expected_bucket.unwrap_or_default();
        if sink != expected_sink || bucket != expected_bucket {
            return Err(Failure::Sink {
                operation: self.kind.label(),
                target: self.target,
                expected_sink,
                expected_bucket,
                sink,
                bucket,
            });
        }
        Ok(())
    }

    fn apply_refund<E>(
        &self,
        plan: &mut AgentClaimTerminalPlan<'a>,
        funding_actor: &'a str,
        treasury_balance: &mut impl FnMut(&str) -> Result<u128, E>,
    ) -> Result<(), AgentClaimTerminalReplayError<'a, E>> {
        let Refund {
            restricted,
            liquid,
            sink,
            bucket,
            ..
        } = self.refund;
        let mut circulating = liquid;
        if sink == Sink::BeneficiaryRestrictedBalance {
            let account = plan.account_for_credit(funding_actor);
            account.restricted =
                account
                    .restricted
                    .checked_add(restricted)
                    .ok_or(Failure::RestrictedOverflow {
                        actor: funding_actor,
                        current: account.restricted,
                        amount: restricted,
                    })?;
            circulating =
                circulating
                    .checked_add(restricted)
                    .ok_or(Failure::CirculatingRefundOverflow {
                        operation: self.kind.label(),
                        target: self.target,
                        liquid,
                        restricted,
                    })?;
        } else {
            plan.add_treasury(bucket, restricted, treasury_balance)?;
        }
        let account = plan.account_for_credit(funding_actor);
        account.liquid = account
            .liquid
            .checked_add(liquid)
            .ok_or(Failure::LiquidOverflow {
                actor: funding_actor,
                current: account.liquid,
                amount: liquid,
            })?;
        let previous = plan.supply.circulating_supply;
        plan.supply.circulating_supply =
            previous
                .checked_add(circulating)
                .ok_or(Failure::CirculatingOverflow {
                    current: previous,
                    amount: circulating,
                })?;
        if plan.supply.circulating_supply > plan.supply.total_supply {
            return Err(Failure::CirculatingExceedsTotal {
                circulating: plan.supply.circulating_supply,
                total: plan.supply.total_supply,
            }
            .into());
        }
        Ok(())
    }
}

/// The bond source takes precedence over any current grant. An explicit empty
/// retained bucket remains present just as it does in the native event.
pub fn claim_terminal_refund_source<'a>(
    claim: &'a AgentClaimState,
    grant: Option<&'a RestrictedStarterClaimGrantState>,
) -> (Sink, Option<&'a str>) {
    if let Some(bucket) = claim
        .claim_bond_restricted_source_treasury_bucket_id
        .as_deref()
    {
        return (Sink::SourceTreasuryBucket, Some(bucket));
    }
    match grant {
        Some(grant)
            if matches!(
                grant.status,
                RestrictedStarterClaimGrantStatus::Expired
                    | RestrictedStarterClaimGrantStatus::Revoked
            ) =>
        {
            (
                Sink::SourceTreasuryBucket,
                Some(grant.source_treasury_bucket_id.as_str()),
            )
        }
        _ => (Sink::BeneficiaryRestrictedBalance, None),
    }
}

impl<'a> AgentClaimTerminalPlan<'a> {
    fn add_treasury<E>(
        &mut self,
        bucket: &'a str,
        amount: u128,
        treasury_balance: &mut impl FnMut(&str) -> Result<u128, E>,
    ) -> Result<(), AgentClaimTerminalReplayError<'a, E>> {
        let slot = self
            .treasury
            .iter_mut()
            .find(|slot| slot.is_none_or(|(key, _)| key == bucket))
            .expect("claim terminal replay touches at most three treasury buckets");
        let current = match *slot {
            Some((_, balance)) => balance,
            None => treasury_balance(bucket).map_err(AgentClaimTerminalReplayError::Source)?,
        };
        let next = current
            .checked_add(amount)
            .ok_or(Failure::TreasuryOverflow { bucket, amount })?;
        *slot = Some((bucket, next));
        Ok(())
    }

    fn account_for_credit(&mut self, actor: &'a str) -> &mut TerminalClaimAccount<'a> {
        self.account.get_or_insert(TerminalClaimAccount {
            account_id: actor,
            liquid: 0,
            vested: 0,
            restricted: 0,
            fee_grant: 0,
        })
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "agent_claim_terminal_replay_tests.rs"]
mod tests;
