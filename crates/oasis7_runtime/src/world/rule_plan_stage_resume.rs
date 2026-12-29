//! Cumulative stage ledger and in-process handoff. The host must authenticate the parent, frozen
//! input and staged record independently of this token. This is neither a
//! durable recovery format nor permission to skip a stage or publish results.

use super::{
    LogicalBudgetArithmetic, LogicalBudgetPort, LogicalUsage, PortError, PreparedRuleStagePlan,
    RuleHashV1, VerifiedActiveRulePlan, WorldError,
};
use crate::world::{
    GovernedRuleCut,
    paid_rule_budget_scope::{PaidControlBacking, PaidRuleBudgetError, PaidRuleBudgetScope},
};

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) struct StageLogicalLedger {
    inner: LogicalBudgetArithmetic,
}

impl StageLogicalLedger {
    pub(crate) fn new(limit: LogicalUsage) -> Self {
        Self {
            inner: LogicalBudgetArithmetic::new(limit),
        }
    }

    /// Transfer settled accounting once. The host must independently establish
    /// the next read point, domain authority and control backing.
    pub(in crate::world) fn into_paid_scope<B: PaidControlBacking>(
        self,
        ctx: &mut B,
    ) -> Result<PaidRuleBudgetScope<'_, B>, PaidRuleBudgetError> {
        if self.inner.outstanding() != LogicalUsage::default() {
            return Err(PortError::Refused.into());
        }
        PaidRuleBudgetScope::new_with_ledger(ctx, self.inner)
    }

    #[cfg(test)]
    pub(crate) fn accounting(&self) -> LogicalBudgetArithmetic {
        self.inner
    }
}

impl LogicalBudgetPort for StageLogicalLedger {
    type Reservation = LogicalUsage;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<Self::Reservation, PortError> {
        self.inner.reserve(upper)?;
        Ok(upper)
    }

    fn settle(
        &mut self,
        reservation: Self::Reservation,
        actual: LogicalUsage,
    ) -> Result<(), PortError> {
        self.inner.settle(reservation, actual)
    }

    fn release(&mut self, reservation: Self::Reservation) {
        let _ = self.inner.settle(reservation, LogicalUsage::default());
    }
}

/// Host-selected predecessor and identity of this candidate's ordered input.
/// Height, journal length and simulation time alone cannot identify a retry.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::world) struct StageCandidate<'a> {
    pub parent: GovernedRuleCut<'a>,
    pub input_digest: RuleHashV1,
}

/// Keep the original limit, paid counters and peak together. Only the identity
/// is copyable. A restarted process cannot manufacture a token from totals.
pub(in crate::world) struct PausedStageBudget<'a> {
    plan: &'a VerifiedActiveRulePlan,
    candidate: StageCandidate<'a>,
    staged_record: RuleHashV1,
    ledger: StageLogicalLedger,
}

impl<'a> PausedStageBudget<'a> {
    /// Only a fresh candidate runs the prefix. The staged record must bind
    /// the exact private generation after that prefix and the FIFO.
    pub(in crate::world) fn run_prefix<T>(
        prepared: &PreparedRuleStagePlan<'a>,
        candidate: StageCandidate<'a>,
        run: impl FnOnce(&mut StageLogicalLedger) -> Result<(T, RuleHashV1), WorldError>,
    ) -> Result<(T, Self), WorldError> {
        let plan = prepared.plan;
        let mut ledger = StageLogicalLedger::new(plan.host_usage());
        let (result, staged_record) = run(&mut ledger)?;
        if ledger.inner.outstanding() != LogicalUsage::default() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "cannot pause RulePlan with outstanding reservations".to_owned(),
            });
        }
        Ok((
            result,
            Self {
                plan,
                candidate,
                staged_record,
                ledger,
            },
        ))
    }

    /// Consume once. Require the original verified capability even for a
    /// byte-identical rebind. If unavailable, the host must reject this path
    /// and resolve the original decision before considering a full rebuild.
    pub(in crate::world) fn resume_after_fifo(
        paused: Option<Self>,
        prepared: &PreparedRuleStagePlan<'_>,
        candidate: StageCandidate<'_>,
        staged_record: RuleHashV1,
    ) -> Result<StageLogicalLedger, WorldError> {
        match paused {
            Some(state)
                if std::ptr::eq(state.plan, prepared.plan)
                    && state.candidate == candidate
                    && state.staged_record == staged_record =>
            {
                Ok(state.ledger)
            }
            _ => Err(WorldError::DistributedValidationFailed {
                reason: "missing or mismatched RulePlan stage continuation".to_owned(),
            }),
        }
    }
}
