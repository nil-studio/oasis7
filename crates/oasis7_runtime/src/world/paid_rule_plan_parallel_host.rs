//! Runtime multi-group bounded parallel `RulePlan` host (#9170, #9174).
//!
//! Parallel counterpart to [`super::plan_host::execute_serial_rule_plan_on_backing`]
//! executing each group's DAG via [`PaidParallelRuleRunner`] and
//! [`oasis7_wasm_orchestrator::CompiledCandidate::stage_parallel_plan`] over the
//! shared [`PaidPlanHostCore`] while preserving identical [`ControlBudgetFloor`],
//! [`LaterBounds`], topological settlement, `[orig_start..orig_end)` subscriber
//! routing, and deterministic [`VerifiedRulePlanExecutionEvidence`]
//! (`Active-Path-Impact: None`).

use super::{
    COUNTER_BYTES, COUNTER_WORK, LaterBounds, PaidControlBacking, PaidRuleBudgetError,
    PaidRuleBudgetScope,
    parallel_adapter::PaidParallelRuleRunner,
    plan_evidence::{
        IndexedControlFloorBacking, VerifiedGroupExecutionEvidence,
        VerifiedRulePlanExecutionEvidence,
    },
    plan_host::{
        AtomicCancel, PaidPlanHostCore, PreparedGroupMetadata, RulePlanFrameCallbacks,
        SharedGroupState,
    },
    runtime_adapter::{PaidRuleAdapterError, RecordedRuleCallReceipt, RetainedRuleRows},
    terminal::TerminalBudget,
};
use crate::world::{
    capability_authorization_command_stage::RawCommandWorker,
    governed_rule_plan_binding::VerifiedActiveRulePlan,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryReservation, OrdinaryReservation, ReservedValue};
use oasis7_wasm_abi::{
    CanonicalCborWorkV1,
    rule_plan::{RuleGroupV1, RuleHashV1},
};
use oasis7_wasm_orchestrator::{
    CancellationPort, ColumnSpec, ExecutionBinding, LogicalBudgetArithmetic, LogicalUsage,
    ParallelLimits, ParallelPlanHost, ParallelStage, PortError, SerialCallSite, SerialGroupInputs,
    TerminalSpec, WireNode,
};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::atomic::{AtomicBool, Ordering},
};

pub(super) struct PreparedPlanHostBudget {
    pub(super) _phase_scratch: MemoryReservation,
    pub(super) evidence_fee: MemoryReservation,
    pub(super) held_ordinary: OrdinaryReservation,
    pub(super) ledger: LogicalBudgetArithmetic,
    pub(super) tail_outstanding: LogicalUsage,
    pub(super) plan_work_events_upper: LogicalUsage,
    pub(super) completed_groups: Vec<VerifiedGroupExecutionEvidence>,
}

pub(super) fn reserve_plan_host_budget<R, W, C>(
    backing: &mut IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>,
    plan: &VerifiedActiveRulePlan,
    precomputed: &[PreparedGroupMetadata],
    logical_limit: LogicalUsage,
    later_bounds: LaterBounds,
) -> Result<PreparedPlanHostBudget, PaidRuleAdapterError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let bad = |p: PortError| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(p));
    let mut max_nodes = 0usize;
    let mut max_cols = 0usize;
    let mut max_sinks = 0usize;
    let mut max_gid = 0usize;
    let mut work_upper = 0u64;
    let mut orig_events_upper = 0u64;
    for ((g, proj_g), pre_g) in plan
        .plan()
        .groups
        .iter()
        .zip(plan.verified_groups())
        .zip(precomputed)
    {
        let cols = proj_g
            .source_ranges
            .len()
            .checked_add(
                proj_g
                    .nodes
                    .iter()
                    .try_fold(0usize, |acc, n| acc.checked_add(n.outputs.len()))
                    .ok_or_else(|| bad(PortError::Limit))?,
            )
            .ok_or_else(|| bad(PortError::Limit))?;
        max_nodes = max_nodes.max(g.nodes.len());
        max_cols = max_cols.max(cols);
        max_sinks = max_sinks.max(g.sinks.len());
        max_gid = max_gid.max(g.group_id.len());

        let mut group_work = proj_g.other_work;
        for (proj_n, pre_n) in proj_g.nodes.iter().zip(&pre_g.nodes) {
            let node_work = pre_n
                .effective_limits
                .batches
                .checked_mul(proj_n.work_per_call)
                .ok_or_else(|| bad(PortError::Limit))?;
            group_work = group_work
                .checked_add(node_work)
                .ok_or_else(|| bad(PortError::Limit))?;
        }
        work_upper = work_upper
            .checked_add(group_work)
            .ok_or_else(|| bad(PortError::Limit))?;
        orig_events_upper = orig_events_upper
            .checked_add(proj_g.original_events)
            .ok_or_else(|| bad(PortError::Limit))?;
    }
    let max_host_scratch = max_nodes
        .checked_mul(size_of::<WireNode<'_>>() + size_of::<SerialCallSite<'_>>())
        .and_then(|n| n.checked_add(max_cols.checked_mul(size_of::<ColumnSpec<'_>>())?))
        .and_then(|n| n.checked_add(max_sinks.checked_mul(size_of::<TerminalSpec<'_>>())?))
        .and_then(|n| n.checked_add(max_gid))
        .ok_or_else(|| bad(PortError::Limit))?;

    let evidence_bytes = plan
        .plan()
        .groups
        .iter()
        .try_fold(0usize, |acc, g| {
            acc.checked_add(size_of::<VerifiedGroupExecutionEvidence>())
                .and_then(|n| n.checked_add(g.group_id.len()))
        })
        .and_then(|n| n.checked_add(size_of::<VerifiedRulePlanExecutionEvidence>()))
        .ok_or_else(|| bad(PortError::Limit))?;
    let phase_bytes = size_of::<LaterBounds>()
        .checked_add(4 * COUNTER_BYTES)
        .and_then(|n| n.checked_add(max_host_scratch))
        .ok_or_else(|| bad(PortError::Limit))?;
    backing.charge_work(
        9 * COUNTER_WORK + 1 + ((phase_bytes + evidence_bytes) as u64).div_ceil(64),
        (phase_bytes + evidence_bytes) as u64,
    )?;
    let phase_scratch = backing.reserve_ordinary(phase_bytes)?;
    let evidence_fee = backing.reserve_ordinary(evidence_bytes)?;

    let mut ledger = LogicalBudgetArithmetic::new(logical_limit);
    for upper in [
        later_bounds.fifo,
        later_bounds.due,
        later_bounds.commit_preparation,
    ] {
        backing.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
        ledger
            .reserve(upper)
            .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;
    }
    let tail_outstanding = ledger.outstanding();

    let plan_work_events_upper = LogicalUsage {
        work: work_upper,
        original_events: orig_events_upper,
        ..LogicalUsage::default()
    };
    backing.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
    ledger
        .reserve(plan_work_events_upper)
        .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;

    let held_ordinary = backing.lock_ordinary_floor()?;
    let mut completed_groups = Vec::new();
    completed_groups
        .try_reserve_exact(plan.plan().groups.len())
        .map_err(|_| bad(PortError::Limit))?;
    Ok(PreparedPlanHostBudget {
        _phase_scratch: phase_scratch,
        evidence_fee,
        held_ordinary,
        ledger,
        tail_outstanding,
        plan_work_events_upper,
        completed_groups,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn finalize_plan_host_evidence<R, W, C>(
    backing: &mut IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>,
    plan: &VerifiedActiveRulePlan,
    execution_id: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    mut post_rules_ledger: LogicalBudgetArithmetic,
    tail_outstanding: LogicalUsage,
    plan_work_events_upper: LogicalUsage,
    completed_groups: Vec<VerifiedGroupExecutionEvidence>,
    call_receipts: Vec<ReservedValue<RecordedRuleCallReceipt>>,
    evidence_fee: MemoryReservation,
) -> Result<(VerifiedRulePlanExecutionEvidence, LogicalBudgetArithmetic), PaidRuleAdapterError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let bad = |p: PortError| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(p));
    let mut actual_work = 0u64;
    let mut actual_orig_events = 0u64;
    for ((g_ev, proj_g), raw_g) in completed_groups
        .iter()
        .zip(plan.verified_groups())
        .zip(&plan.plan().groups)
    {
        actual_work = actual_work
            .checked_add(proj_g.other_work)
            .ok_or_else(|| bad(PortError::Limit))?;
        let emitted = g_ev
            .original_events_end
            .checked_sub(g_ev.original_events_start)
            .ok_or_else(|| bad(PortError::InvalidData))? as u64;
        if emitted > proj_g.original_events {
            return Err(bad(PortError::Limit));
        }
        actual_orig_events = actual_orig_events
            .checked_add(emitted)
            .ok_or_else(|| bad(PortError::Limit))?;
        for r in &call_receipts {
            if r.group_id == raw_g.group_id
                && let Some(pos) = raw_g.nodes.iter().position(|n| n.node_id == r.node_id)
                && let Some(proj_n) = proj_g.nodes.get(pos)
            {
                actual_work = actual_work
                    .checked_add(proj_n.work_per_call)
                    .ok_or_else(|| bad(PortError::Limit))?;
            }
        }
    }
    backing.charge_work(COUNTER_WORK, 0)?;
    post_rules_ledger
        .settle(
            plan_work_events_upper,
            LogicalUsage {
                work: actual_work,
                original_events: actual_orig_events,
                ..LogicalUsage::default()
            },
        )
        .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;

    if post_rules_ledger.outstanding() != tail_outstanding {
        return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
    }
    backing.verify_floor_intact()?;

    let used = post_rules_ledger.used();
    let reserved_live_peak = post_rules_ledger.reserved_live_peak();
    let evidence = VerifiedRulePlanExecutionEvidence {
        execution_version: plan.execution_version(),
        activation_id: plan.activation_id(),
        governing_manifest_hash: plan.governing_manifest_hash(),
        metering_schedule_hash: plan.metering_schedule_hash(),
        plan_hash: plan.plan_hash(),
        execution_id,
        time,
        initial_journal_height,
        groups: completed_groups,
        call_receipts,
        used,
        reserved_live_peak,
        _evidence_fee: evidence_fee,
    };
    Ok((evidence, post_rules_ledger))
}

struct PaidParallelPlanHost<'plan, 'shared, 'worker, F> {
    core: PaidPlanHostCore<'plan, 'shared, F, PaidParallelRuleRunner<'worker>>,
    parallel: ParallelLimits,
}

impl<'worker, 'id, 's, 'b, B, F> ParallelPlanHost<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for PaidParallelPlanHost<'_, '_, 'worker, F>
where
    B: PaidControlBacking,
    F: RulePlanFrameCallbacks,
{
    type Runner = PaidParallelRuleRunner<'worker>;

    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'a>, ParallelStage<'a, Self::Runner>), PortError> {
        let (preparation, max_nodes, max_columns, max_positions, arena_bytes, binding, limits) =
            self.core.prepare_group_entry(index, group, cancellation)?;
        let inputs = SerialGroupInputs {
            nodes: &self.core.current_nodes,
            specs: &self.core.current_specs,
            preparation,
            max_nodes,
            max_columns,
            max_positions,
            arena_bytes,
        };
        let stage = ParallelStage {
            binding,
            sites: &self.core.current_sites,
            source: &mut self.core.source_adapter,
            parallel: self.parallel,
            runner: &mut self.core.runner,
            terminals: &self.core.current_terminals,
            limits,
            sink: &mut self.core.sink_adapter,
        };
        Ok((inputs, stage))
    }
}

pub(in crate::world) struct ParallelRulePlanHostOutcome {
    pub evidence: VerifiedRulePlanExecutionEvidence,
    pub tail_ledger: LogicalBudgetArithmetic,
    pub held_ordinary: OrdinaryReservation,
    pub peak_in_flight: usize,
}

/// Execute a complete multi-group governed [`VerifiedActiveRulePlan`] using
/// [`PaidParallelRuleRunner`] with bounded `max_in_flight` concurrency while
/// preserving [`LaterBounds`], [`ControlBudgetFloor`], and topological settlement.
#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn execute_parallel_rule_plan_on_backing<R, W, C, F>(
    backing: &mut IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>,
    stop: &AtomicBool,
    plan: &VerifiedActiveRulePlan,
    precomputed: &[PreparedGroupMetadata],
    execution_id: RuleHashV1,
    initial_read_point: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    logical_limit: LogicalUsage,
    later_bounds: LaterBounds,
    worker: &RawCommandWorker<'_>,
    cbor_work: CanonicalCborWorkV1,
    max_in_flight: usize,
    callbacks: F,
) -> Result<ParallelRulePlanHostOutcome, PaidRuleAdapterError>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    F: RulePlanFrameCallbacks,
{
    if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
        return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
    }
    if max_in_flight == 0 {
        return Err(PaidRuleBudgetError::Logical(PortError::InvalidData).into());
    }

    let prepared =
        reserve_plan_host_budget(backing, plan, precomputed, logical_limit, later_bounds)?;
    #[cfg(any(test, feature = "test-support"))]
    let _widths = super::runtime_adapter::width_scope();
    let runner = PaidParallelRuleRunner::new(worker, cbor_work)?;
    let initial_binding = ExecutionBinding {
        execution: execution_id,
        plan: plan.plan_hash(),
        candidate_read_point: initial_read_point,
    };
    let shared = RefCell::new(SharedGroupState {
        callbacks,
        in_callback: false,
        active_group_index: None,
        last_frozen_rows: 0,
        sidecar_error: None,
    });
    let mut scope = PaidRuleBudgetScope::new_with_ledger(backing, prepared.ledger)?;
    let mut host = PaidParallelPlanHost {
        core: PaidPlanHostCore::new(
            plan,
            precomputed,
            initial_binding,
            time,
            initial_journal_height,
            stop,
            &shared,
            runner,
            prepared.completed_groups,
        ),
        parallel: ParallelLimits { max_in_flight },
    };

    let worker_cancelled = worker.cancelled;
    let stage_res = scope.with_terminal_budget(stop, |term_budget| {
        let mut cancel = AtomicCancel {
            stop,
            worker_stop: worker_cancelled,
        };
        plan.compiled().stage_parallel_plan(
            &initial_binding,
            &mut host,
            term_budget,
            &mut cancel,
        )?;
        host.core.flush_pending_group(&mut cancel)?;
        cancel.check()
    });

    if let Err(budget_err) = stage_res {
        let sidecar = shared
            .try_borrow_mut()
            .ok()
            .and_then(|mut g| g.sidecar_error.take());
        if let Some(sidecar_err) = sidecar {
            host.core.runner.poison();
            return Err(sidecar_err);
        }
        return Err(host.core.runner.promote_budget_error(budget_err));
    }

    if stop.load(Ordering::Acquire) || worker_cancelled.load(Ordering::Acquire) {
        host.core.runner.poison();
        return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
    }

    let post_rules_ledger = scope.into_ledger();
    if host.core.completed_groups.len() != plan.plan().groups.len()
        || host.core.pending_group.is_some()
    {
        host.core.runner.poison();
        return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
    }

    let peak_in_flight = host.core.runner.peak_in_flight();
    let call_receipts = host.core.runner.into_receipts();
    let (evidence, settled_ledger) = finalize_plan_host_evidence(
        backing,
        plan,
        execution_id,
        time,
        initial_journal_height,
        post_rules_ledger,
        prepared.tail_outstanding,
        prepared.plan_work_events_upper,
        host.core.completed_groups,
        call_receipts,
        prepared.evidence_fee,
    )?;
    Ok(ParallelRulePlanHostOutcome {
        evidence,
        tail_ledger: settled_ledger,
        held_ordinary: prepared.held_ordinary,
        peak_in_flight,
    })
}
