//! Native due-claim ordering shared by Hot and the paid Tick.

use crate::{
    AgentClaimState,
    agent_claims::{AgentClaimFundingSplit, split_agent_claim_bond_refund},
};
use std::fmt;

pub(super) trait ClaimDueRead {
    type Error;

    fn funding(
        &mut self,
        claim: &AgentClaimState,
        amount: u64,
    ) -> Result<Option<AgentClaimFundingSplit>, Self::Error>;

    fn last_control_epoch(&mut self, target: &str) -> Result<u64, Self::Error>;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClaimTerminalDue {
    Release,
    Reclaim { reason: &'static str, arrears: u64 },
}

pub(super) struct ClaimTerminalAmounts {
    pub(super) collected: u64,
    pub(super) penalty: u64,
    pub(super) refunded: u64,
    pub(super) split: AgentClaimFundingSplit,
}

impl ClaimTerminalDue {
    pub(super) fn amounts(self, claim: &AgentClaimState) -> Result<ClaimTerminalAmounts, String> {
        let (collected, penalty, refunded) = match self {
            Self::Release => (0, 0, claim.locked_bond_amount),
            Self::Reclaim { arrears, .. } => {
                let collected = claim.locked_bond_amount.min(arrears);
                let remaining = claim.locked_bond_amount.saturating_sub(collected);
                let penalty =
                    remaining.saturating_mul(u64::from(claim.forced_reclaim_penalty_bps)) / 10_000;
                (collected, penalty, remaining.saturating_sub(penalty))
            }
        };
        let split = split_agent_claim_bond_refund(
            claim.claim_bond_locked_restricted_amount,
            claim.claim_bond_locked_liquid_amount,
            collected.saturating_add(penalty),
        )?;
        Ok(ClaimTerminalAmounts {
            collected,
            penalty,
            refunded,
            split,
        })
    }
}

pub(super) enum ClaimDue {
    Upkeep {
        charged_epochs: u64,
        amount: u64,
        funding: AgentClaimFundingSplit,
    },
    Grace {
        delinquent: u64,
        deadline: u64,
        arrears: u64,
    },
    IdleWarning {
        forced: u64,
    },
    Terminal(ClaimTerminalDue),
}

pub(super) enum ClaimDueError<'a, E> {
    Amount(ClaimDueAmountOverflow<'a>),
    Read(E),
}

pub(super) struct ClaimDueAmountOverflow<'a> {
    target: &'a str,
    upkeep: u64,
    charged_epochs: u64,
}

impl fmt::Display for ClaimDueAmountOverflow<'_> {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            target,
            upkeep,
            charged_epochs,
        } = self;
        write!(
            out,
            "agent claim upkeep overflow: target={target} upkeep_per_epoch={upkeep} charged_epochs={charged_epochs}"
        )
    }
}

pub(super) fn decide_due_claim<'a, R: ClaimDueRead>(
    epoch: u64,
    claim: &'a AgentClaimState,
    read: &mut R,
) -> Result<Option<ClaimDue>, ClaimDueError<'a, R::Error>> {
    let charged_epochs = epoch.saturating_sub(claim.upkeep_paid_through_epoch);
    if charged_epochs == 0 {
        return decide_release_or_idle(epoch, claim, read).map_err(ClaimDueError::Read);
    }
    let amount =
        claim
            .upkeep_per_epoch
            .checked_mul(charged_epochs)
            .ok_or(ClaimDueError::Amount(ClaimDueAmountOverflow {
                target: &claim.target_agent_id,
                upkeep: claim.upkeep_per_epoch,
                charged_epochs,
            }))?;
    if let Some(funding) = read.funding(claim, amount).map_err(ClaimDueError::Read)? {
        return Ok(Some(ClaimDue::Upkeep {
            charged_epochs,
            amount,
            funding,
        }));
    }
    if let Some(deadline) = claim.grace_deadline_epoch {
        return Ok(
            (epoch > deadline).then_some(ClaimDue::Terminal(ClaimTerminalDue::Reclaim {
                reason: "upkeep_delinquent",
                arrears: amount,
            })),
        );
    }
    Ok(Some(ClaimDue::Grace {
        delinquent: claim.upkeep_paid_through_epoch.saturating_add(1),
        deadline: epoch.saturating_add(claim.grace_epochs.saturating_sub(1)),
        arrears: amount,
    }))
}

pub(super) fn decide_release_or_idle<R: ClaimDueRead>(
    epoch: u64,
    claim: &AgentClaimState,
    read: &mut R,
) -> Result<Option<ClaimDue>, R::Error> {
    if claim
        .release_ready_at_epoch
        .is_some_and(|ready| epoch >= ready)
    {
        return Ok(Some(ClaimDue::Terminal(ClaimTerminalDue::Release)));
    }
    let last_control_epoch = read.last_control_epoch(&claim.target_agent_id)?;
    let idle_epochs = epoch.saturating_sub(last_control_epoch);
    if idle_epochs >= claim.forced_idle_reclaim_epochs {
        return Ok(Some(ClaimDue::Terminal(ClaimTerminalDue::Reclaim {
            reason: "idle_timeout",
            arrears: 0,
        })));
    }
    if idle_epochs >= claim.idle_warning_epochs && claim.idle_warning_emitted_at_epoch.is_none() {
        return Ok(Some(ClaimDue::IdleWarning {
            forced: last_control_epoch.saturating_add(claim.forced_idle_reclaim_epochs),
        }));
    }
    Ok(None)
}
