//! Shared first-denial rules for ordinary gameplay policy actions.
use crate::{Action, GovernanceProposalState, GovernanceProposalStatus, RejectReason};
use std::fmt;

const MAX_TAX: u16 = 10_000;
const MIN_CONTRACTS: u16 = 1;
const MAX_CONTRACTS: u16 = 64;
const MIN_VOTE_WEIGHT: u64 = 3;

#[derive(Clone, Copy)]
pub struct PolicyRequest<'a> {
    pub operator: &'a str,
    pub electricity_tax: u16,
    pub data_tax: u16,
    pub power_fee: u16,
    pub contract_quota: u16,
    pub blocked: &'a [String],
    pub forbidden: &'a [String],
}

impl<'a> PolicyRequest<'a> {
    pub fn from_action(action: &'a Action) -> Option<Self> {
        let Action::UpdateGameplayPolicy {
            operator_agent_id,
            electricity_tax_bps,
            data_tax_bps,
            power_trade_fee_bps,
            max_open_contracts_per_agent,
            blocked_agents,
            forbidden_location_ids,
        } = action
        else {
            return None;
        };
        Some(Self {
            operator: operator_agent_id,
            electricity_tax: *electricity_tax_bps,
            data_tax: *data_tax_bps,
            power_fee: *power_trade_fee_bps,
            contract_quota: *max_open_contracts_per_agent,
            blocked: blocked_agents,
            forbidden: forbidden_location_ids,
        })
    }
}

pub enum PolicyDenial<'a> {
    MissingAgent(&'a str),
    MissingAuthorization,
    Tax(&'static str),
    ContractQuota,
}

impl fmt::Display for PolicyDenial<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAgent(actor) => write!(f, "agent not found: {actor}"),
            Self::MissingAuthorization => write!(
                f,
                "update gameplay policy requires passed governance proposal total_weight >= {MIN_VOTE_WEIGHT}",
            ),
            Self::Tax(field) => write!(f, "{field} must be <= {MAX_TAX}"),
            Self::ContractQuota => write!(
                f,
                "max_open_contracts_per_agent must be within {MIN_CONTRACTS}..={MAX_CONTRACTS}",
            ),
        }
    }
}

impl PolicyDenial<'_> {
    pub fn hot_reason(self) -> RejectReason {
        match self {
            Self::MissingAgent(agent) => RejectReason::AgentNotFound {
                agent_id: agent.into(),
            },
            _ => RejectReason::RuleDenied {
                notes: vec![self.to_string()],
            },
        }
    }
}

pub fn authorizes(proposal: &GovernanceProposalState, operator: &str) -> bool {
    proposal.proposer_agent_id == operator
        && proposal.status == GovernanceProposalStatus::Passed
        && proposal.total_weight_at_finalize >= MIN_VOTE_WEIGHT
}

pub fn initial_checks<'a, M, E>(
    request: PolicyRequest<'a>,
    meter: &mut M,
    actor_exists: impl FnOnce(&str, &mut M) -> Result<bool, E>,
    authorized: impl FnOnce(&str, &mut M) -> Result<bool, E>,
) -> Result<Result<(), PolicyDenial<'a>>, E> {
    if !actor_exists(request.operator, meter)? {
        return Ok(Err(PolicyDenial::MissingAgent(request.operator)));
    }
    if !authorized(request.operator, meter)? {
        return Ok(Err(PolicyDenial::MissingAuthorization));
    }
    for (amount, field) in [
        (request.electricity_tax, "electricity_tax_bps"),
        (request.data_tax, "data_tax_bps"),
        (request.power_fee, "power_trade_fee_bps"),
    ] {
        if amount > MAX_TAX {
            return Ok(Err(PolicyDenial::Tax(field)));
        }
    }
    if !(MIN_CONTRACTS..=MAX_CONTRACTS).contains(&request.contract_quota) {
        return Ok(Err(PolicyDenial::ContractQuota));
    }
    Ok(Ok(()))
}
