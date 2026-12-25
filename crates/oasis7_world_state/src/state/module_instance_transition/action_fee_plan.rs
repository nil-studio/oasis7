//! Borrowed, allocation-free plan for an ordinary module action fee.
use crate::WorldError;
use crate::WorldTime;
use oasis7_agent_api::{
    world_action::ResourceKind,
    world_resource::{ResourceStock, StockError, checked_resource_remove_v1},
};
use std::{collections::BTreeMap, fmt};

const NEGATIVE_PREFIX: &str = "module action fee must be >= 0, got ";
const DEBIT_PREFIX: &str = "module action fee debit failed: agent=";
const DEBIT_KIND_PREFIX: &str = " kind=";
const DEBIT_AMOUNT_PREFIX: &str = " amount=";
const DEBIT_ERROR_PREFIX: &str = " err=";
const MAX_I64_DECIMAL_BYTES: usize = 20;
const MAX_RESOURCE_KIND_DEBUG_BYTES: usize = "Electricity".len();
const STOCK_DEBUG_NEGATIVE_PREFIX: &str = "NegativeAmount { amount: ";
const STOCK_DEBUG_OVERFLOW_PREFIX: &str = "Overflow { kind: ";
const STOCK_DEBUG_INSUFFICIENT_PREFIX: &str = "Insufficient { kind: ";
const STOCK_DEBUG_CURRENT: &str = ", current: ";
const STOCK_DEBUG_DELTA: &str = ", delta: ";
const STOCK_DEBUG_REQUESTED: &str = ", requested: ";
const STOCK_DEBUG_AVAILABLE: &str = ", available: ";
const STOCK_DEBUG_SUFFIX: &str = " }";

// Reopen this profile if ResourceKind gains variants or StockError changes
// fields. The renderer below intentionally uses their derived Debug syntax.
const _: fn(ResourceKind) = |kind| match kind {
    ResourceKind::Data | ResourceKind::Electricity => (),
};
const _: fn(&StockError) = |error| match error {
    StockError::NegativeAmount { amount } => {
        let _: i64 = *amount;
    }
    StockError::Overflow {
        kind,
        current,
        delta,
    } => {
        let _: ResourceKind = *kind;
        let _: i64 = *current;
        let _: i64 = *delta;
    }
    StockError::Insufficient {
        kind,
        requested,
        available,
    } => {
        let _: ResourceKind = *kind;
        let _: i64 = *requested;
        let _: i64 = *available;
    }
};

fn checked_sum(parts: &[usize]) -> Option<usize> {
    parts
        .iter()
        .try_fold(0usize, |total, part| total.checked_add(*part))
}

fn maximum_stock_error_debug_bytes() -> Option<usize> {
    let negative = checked_sum(&[
        STOCK_DEBUG_NEGATIVE_PREFIX.len(),
        MAX_I64_DECIMAL_BYTES,
        STOCK_DEBUG_SUFFIX.len(),
    ])?;
    let overflow = checked_sum(&[
        STOCK_DEBUG_OVERFLOW_PREFIX.len(),
        MAX_RESOURCE_KIND_DEBUG_BYTES,
        STOCK_DEBUG_CURRENT.len(),
        MAX_I64_DECIMAL_BYTES,
        STOCK_DEBUG_DELTA.len(),
        MAX_I64_DECIMAL_BYTES,
        STOCK_DEBUG_SUFFIX.len(),
    ])?;
    let insufficient = checked_sum(&[
        STOCK_DEBUG_INSUFFICIENT_PREFIX.len(),
        MAX_RESOURCE_KIND_DEBUG_BYTES,
        STOCK_DEBUG_REQUESTED.len(),
        MAX_I64_DECIMAL_BYTES,
        STOCK_DEBUG_AVAILABLE.len(),
        MAX_I64_DECIMAL_BYTES,
        STOCK_DEBUG_SUFFIX.len(),
    ])?;
    Some(negative.max(overflow).max(insufficient))
}

#[derive(Clone, Copy)]
pub struct ModuleActionFeeRequest<'a> {
    pub agent_id: &'a str,
    pub fee_kind: ResourceKind,
    pub fee_amount: i64,
    pub now: WorldTime,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleActionFeeWork {
    ValidateAmount,
    ReadResourceStockMetadata,
    ReadResourceStock { entries: usize },
    UpdateLastActive,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModuleActionFeePlan<'a> {
    pub agent_id: &'a str,
    pub fee_kind: ResourceKind,
    pub fee_amount: i64,
    /// `None` means the original zero-fee path did not touch the stock map.
    pub actor_balance_after: Option<i64>,
    /// `None` means the original zero-fee path did not touch treasury.
    pub treasury_after: Option<i64>,
    pub last_active: WorldTime,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModuleActionFeeFailure<'a> {
    NegativeAmount {
        amount: i64,
    },
    AgentNotFound {
        agent_id: &'a str,
    },
    Debit {
        agent_id: &'a str,
        kind: ResourceKind,
        amount: i64,
        error: StockError,
    },
}

impl ModuleActionFeeFailure<'_> {
    /// Maximum UTF-8 bytes emitted by this failure's renderer, or `None` if
    /// the checked bound overflows. AgentNotFound renders only its borrowed ID;
    /// `into_world_error` still preserves the typed AgentNotFound variant.
    pub fn maximum_display_bytes(&self) -> Option<usize> {
        match self {
            Self::NegativeAmount { .. } => {
                checked_sum(&[NEGATIVE_PREFIX.len(), MAX_I64_DECIMAL_BYTES])
            }
            Self::AgentNotFound { agent_id } => Some(agent_id.len()),
            Self::Debit { agent_id, .. } => checked_sum(&[
                DEBIT_PREFIX.len(),
                agent_id.len(),
                DEBIT_KIND_PREFIX.len(),
                MAX_RESOURCE_KIND_DEBUG_BYTES,
                DEBIT_AMOUNT_PREFIX.len(),
                MAX_I64_DECIMAL_BYTES,
                DEBIT_ERROR_PREFIX.len(),
                maximum_stock_error_debug_bytes()?,
            ]),
        }
    }

    /// Allocates only at the caller's final business-error boundary. Failure
    /// text comes from the same renderer exposed through `Display`.
    pub fn into_world_error(self) -> WorldError {
        match &self {
            Self::NegativeAmount { .. } | Self::Debit { .. } => {
                WorldError::ResourceBalanceInvalid {
                    reason: self.to_string(),
                }
            }
            Self::AgentNotFound { agent_id } => WorldError::AgentNotFound {
                agent_id: (*agent_id).to_owned(),
            },
        }
    }
}

impl fmt::Display for ModuleActionFeeFailure<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NegativeAmount { amount } => {
                formatter.write_str(NEGATIVE_PREFIX)?;
                write!(formatter, "{amount}")
            }
            // This renderer is the allocation-free template, not the
            // formatting of the enclosing WorldError enum.
            Self::AgentNotFound { agent_id } => formatter.write_str(agent_id),
            Self::Debit {
                agent_id,
                kind,
                amount,
                error,
            } => {
                formatter.write_str(DEBIT_PREFIX)?;
                formatter.write_str(agent_id)?;
                formatter.write_str(DEBIT_KIND_PREFIX)?;
                write!(formatter, "{kind:?}")?;
                formatter.write_str(DEBIT_AMOUNT_PREFIX)?;
                write!(formatter, "{amount}")?;
                formatter.write_str(DEBIT_ERROR_PREFIX)?;
                write!(formatter, "{error:?}")
            }
        }
    }
}

/// Keeps the original failure order while letting callers meter source reads.
/// The actor and treasury callbacks run only at their original logical phases.
pub fn prepare_module_action_fee_plan<'agent, 'stock, E, W, A, T>(
    request: ModuleActionFeeRequest<'agent>,
    mut work: W,
    actor_stock: A,
    treasury: T,
) -> Result<Result<ModuleActionFeePlan<'agent>, ModuleActionFeeFailure<'agent>>, E>
where
    W: FnMut(ModuleActionFeeWork) -> Result<(), E>,
    A: FnOnce(&'agent str) -> Result<Option<&'stock ResourceStock>, E>,
    T: FnOnce(ResourceKind) -> Result<i64, E>,
{
    work(ModuleActionFeeWork::ValidateAmount)?;
    if request.fee_amount < 0 {
        return Ok(Err(ModuleActionFeeFailure::NegativeAmount {
            amount: request.fee_amount,
        }));
    }

    let Some(stock) = actor_stock(request.agent_id)? else {
        return Ok(Err(ModuleActionFeeFailure::AgentNotFound {
            agent_id: request.agent_id,
        }));
    };

    let (actor_balance_after, treasury_after) = if request.fee_amount > 0 {
        // ResourceKind is a closed two-variant key. Charge a BTree lookup
        // bound derived from the actual map height before ResourceStock::get
        // and the shared checked removal kernel inspect it.
        work(ModuleActionFeeWork::ReadResourceStockMetadata)?;
        let entries = stock.amounts.len();
        work(ModuleActionFeeWork::ReadResourceStock { entries })?;
        let current = stock.get(request.fee_kind);
        let after = match checked_resource_remove_v1(request.fee_kind, current, request.fee_amount)
        {
            Ok(after) => after,
            Err(error) => {
                return Ok(Err(ModuleActionFeeFailure::Debit {
                    agent_id: request.agent_id,
                    kind: request.fee_kind,
                    amount: request.fee_amount,
                    error,
                }));
            }
        };
        let balance = treasury(request.fee_kind)?;
        (
            Some(after),
            Some(balance.saturating_add(request.fee_amount)),
        )
    } else {
        (None, None)
    };

    work(ModuleActionFeeWork::UpdateLastActive)?;
    Ok(Ok(ModuleActionFeePlan {
        agent_id: request.agent_id,
        fee_kind: request.fee_kind,
        fee_amount: request.fee_amount,
        actor_balance_after,
        treasury_after,
        last_active: request.now,
    }))
}

/// Preserve the original typed WorldError boundary for the Hot consumer.
pub(super) fn apply_hot_module_action_fee_plan(
    mut cell: crate::AgentCell,
    plan: ModuleActionFeePlan<'_>,
) -> Result<(crate::AgentCell, BTreeMap<ResourceKind, i64>), WorldError> {
    let mut treasury = BTreeMap::new();
    if plan.actor_balance_after.is_some() {
        // Keep ResourceStock's actual remove/set behavior, including removing
        // a zero balance entry. Planning used the same checked arithmetic to
        // retain the typed failure before treasury lookup.
        cell.state
            .resources
            .remove(plan.fee_kind, plan.fee_amount)
            .map_err(|error| {
                ModuleActionFeeFailure::Debit {
                    agent_id: plan.agent_id,
                    kind: plan.fee_kind,
                    amount: plan.fee_amount,
                    error,
                }
                .into_world_error()
            })?;
        if let Some(balance) = plan.treasury_after {
            treasury.insert(plan.fee_kind, balance);
        }
    }
    cell.last_active = plan.last_active;
    Ok((cell, treasury))
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "action_fee_plan_tests.rs"]
mod tests;
