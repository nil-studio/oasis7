//! Bounded parallel DAG scheduling and deterministic topological merge (#9174).
//!
//! Extends the serial group/plan staging pipeline without introducing a second
//! plan interpreter or altering batch boundaries:
//! - Only dependency-ready nodes within the same batch may run concurrently,
//!   bounded by `ParallelLimits::max_in_flight`.
//! - Logical budget admission, settlement, column retirement/publication,
//!   terminal staging, and canonical first-error selection strictly follow
//!   declared topological order (`0..group.nodes.len()`).
//! - When an earlier in-flight call's unreleased reservation or temporary local
//!   resource cap prevents admitting the next ready node, `ParallelAdmit::WaitForEarlier`
//!   waits for earlier settlements and falls back toward serial execution
//!   without altering batch boundaries or prematurely failing.
//! - Out-of-order completions remain in private batch-local slots until all
//!   earlier nodes have settled; any failure aborts remaining in-flight tickets
//!   and releases all unsettled reservations before returning the earliest
//!   declaration-order error.

use crate::{
    BatchRange, BorrowedCandidate, CancellationPort, ColumnArena, CompiledCandidate,
    ConsumerSchedule, ExecutionBinding, FrozenRows, LogicalBudgetPort, PortError, PreparedGroup,
    ReservedTerminalGroup, SerialCallSite, SerialColumnLayout, SerialGroupInputs, SinkPort,
    SourcePort, TerminalGroupLimits, TerminalSpec,
    rule_plan::{RuleGroupV1, RuleInputRefV1, RuleNodeV1},
    serial_group::{check_sites_spec, check_terminals_spec, prepare_serial},
};
use std::borrow::Borrow;

/// Caller-supplied concurrency ceiling for one group or plan wave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParallelLimits {
    /// Maximum number of concurrently in-flight node calls within one batch (`>= 1`).
    pub max_in_flight: usize,
}

/// Result of attempting to admit the next declaration-ordered ready node.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParallelAdmit<T> {
    /// Logical upper bound reserved and call dispatched under `T`.
    Dispatched(T),
    /// Temporary logical reservation scarcity (held by an earlier unsettled
    /// call) or local host concurrency saturation. The scheduler waits for an
    /// earlier in-flight call to complete and settle before retrying.
    ///
    /// Returning `WaitForEarlier` when no earlier unsettled call exists is
    /// rejected immediately as `PortError::Limit` to prevent livelock.
    WaitForEarlier,
}

/// Host-supplied bounded parallel execution port over a single logical ledger.
pub trait ParallelNodeRunner<B: LogicalBudgetPort, R: Borrow<FrozenRows> = FrozenRows> {
    /// Opaque handle for an admitted, currently in-flight call.
    type Ticket;
    /// Opaque private result (or captured failure) holding any unsettled
    /// reservation until topological settlement reaches this node.
    type Completion;

    #[expect(
        clippy::too_many_arguments,
        reason = "Parallel admission binds the shared ledger, declaration index, call site, batch range, borrowed input slices, unsettled-prefix flag, and cancellation explicitly."
    )]
    fn admit(
        &mut self,
        budget: &mut B,
        node_index: usize,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        has_unsettled_earlier: bool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<Self::Ticket>, PortError>;

    /// Wait until at least one currently in-flight node finishes and return its
    /// `(node_index, Completion)` without settling logical usage out of order.
    ///
    /// Contract:
    /// - Per-node execution failures (guest traps, per-call worker wall-clock
    ///   timeouts `PortError::Unavailable`, malformed outputs) MUST be captured
    ///   inside `Ok((node_index, Self::Completion))` and surfaced only when
    ///   `settle` runs in declaration order, never returned as `Err(...)` here.
    /// - Returning `Ok((node_index, completion))` transfers reservation ownership
    ///   from `Self::Ticket` to `completion`.
    /// - Returning `Err(...)` is reserved for host-wide wave aborts (such as
    ///   cancellation while polling) and must leave all still-`InFlight` tickets
    ///   intact for `abort_in_flight` cleanup.
    fn wait_one(
        &mut self,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(usize, Self::Completion), PortError>;

    /// Verify and decode a completed node's output and settle its logical usage
    /// in strict declaration order.
    ///
    /// Contract: implementations MUST consume, settle, or cancel/release
    /// `completion`'s logical reservation on **both `Ok` and `Err`** returns, and
    /// must inspect any captured worker failure before polling post-delivery
    /// cancellation so a concurrent stop flag cannot mask a deterministic VM trap.
    fn settle(
        &mut self,
        budget: &mut B,
        node_index: usize,
        site: &SerialCallSite<'_>,
        completion: Self::Completion,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<R, PortError>;

    /// Terminate an in-flight call and release its reservation after an earlier
    /// node fails or cancellation aborts the wave.
    fn abort_in_flight(&mut self, budget: &mut B, node_index: usize, ticket: Self::Ticket);

    /// Release any reservation and drop private buffers for an out-of-order
    /// completion that was superseded by an earlier node failure.
    fn discard_completed(
        &mut self,
        budget: &mut B,
        node_index: usize,
        completion: Self::Completion,
    );
}

pub struct ParallelStage<'a, P: ?Sized> {
    pub binding: ExecutionBinding,
    /// One independently authenticated call site per declared node.
    pub sites: &'a [SerialCallSite<'a>],
    pub source: &'a mut dyn SourcePort,
    pub parallel: ParallelLimits,
    pub runner: &'a mut P,
    pub terminals: &'a [TerminalSpec<'a>],
    pub limits: TerminalGroupLimits,
    pub sink: &'a mut dyn SinkPort,
}

/// Multi-group host lending each group's ports only after the preceding group's
/// private staging completes.
pub trait ParallelPlanHost<B: LogicalBudgetPort, R: Borrow<FrozenRows> = FrozenRows> {
    type Runner: ParallelNodeRunner<B, R>;

    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'a>, ParallelStage<'a, Self::Runner>), PortError>;
}

impl CompiledCandidate {
    /// Walk canonical group order with bounded within-batch DAG parallelism on
    /// a single host-owned ledger. Errors discard the entire private candidate.
    pub fn stage_parallel_plan<B, R, H>(
        &self,
        initial: &ExecutionBinding,
        host: &mut H,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError>
    where
        B: LogicalBudgetPort,
        R: Borrow<FrozenRows>,
        H: ParallelPlanHost<B, R> + ?Sized,
    {
        stage_plan(
            &self.plan().groups,
            self.schedules(),
            initial,
            host,
            budget,
            cancellation,
        )
    }

    /// Stage one group with bounded within-batch DAG parallelism and
    /// deterministic declaration-order settlement and terminal staging.
    pub fn stage_parallel_group<B, R, P>(
        &self,
        index: usize,
        inputs: SerialGroupInputs<'_>,
        host: ParallelStage<'_, P>,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError>
    where
        B: LogicalBudgetPort,
        R: Borrow<FrozenRows>,
        P: ParallelNodeRunner<B, R> + ?Sized,
    {
        let group = self
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let schedule = self.schedules().get(index).ok_or(PortError::InvalidData)?;
        stage_group(group, schedule, inputs, host, budget, cancellation)
    }
}

impl BorrowedCandidate<'_> {
    /// Walk canonical group order with bounded within-batch DAG parallelism for
    /// a borrowed `RulePlanV1` compiled via `compile_reserved_borrowed_candidate`.
    pub fn stage_parallel_plan<B, R, H>(
        &self,
        initial: &ExecutionBinding,
        host: &mut H,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError>
    where
        B: LogicalBudgetPort,
        R: Borrow<FrozenRows>,
        H: ParallelPlanHost<B, R> + ?Sized,
    {
        stage_plan(
            &self.plan().groups,
            self.schedules(),
            initial,
            host,
            budget,
            cancellation,
        )
    }

    /// Stage one group with bounded within-batch DAG parallelism for a borrowed
    /// `RulePlanV1` candidate.
    pub fn stage_parallel_group<B, R, P>(
        &self,
        index: usize,
        inputs: SerialGroupInputs<'_>,
        host: ParallelStage<'_, P>,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError>
    where
        B: LogicalBudgetPort,
        R: Borrow<FrozenRows>,
        P: ParallelNodeRunner<B, R> + ?Sized,
    {
        let group = self
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let schedule = self.schedules().get(index).ok_or(PortError::InvalidData)?;
        stage_group(group, schedule, inputs, host, budget, cancellation)
    }
}

fn stage_plan<B, R, H>(
    groups: &[RuleGroupV1],
    schedules: &[ConsumerSchedule],
    initial: &ExecutionBinding,
    host: &mut H,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError>
where
    B: LogicalBudgetPort,
    R: Borrow<FrozenRows>,
    H: ParallelPlanHost<B, R> + ?Sized,
{
    cancellation.check()?;
    if groups.len() != schedules.len() {
        return Err(PortError::InvalidData);
    }
    let mut fixed = None;
    for (index, (group, schedule)) in groups.iter().zip(schedules).enumerate() {
        cancellation.check()?;
        let (inputs, stage) = host.enter(index, group, cancellation)?;
        if stage.binding.execution != initial.execution
            || stage.binding.plan != initial.plan
            || (index == 0 && stage.binding.candidate_read_point != initial.candidate_read_point)
        {
            return Err(PortError::InvalidData);
        }
        if let Some(site) = stage.sites.first() {
            let current = (site.world_config_hash, site.time);
            if *fixed.get_or_insert(current) != current {
                return Err(PortError::InvalidData);
            }
        }
        stage_group(group, schedule, inputs, stage, budget, cancellation)?;
    }
    cancellation.check()
}

fn stage_group<B, R, P>(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    inputs: SerialGroupInputs<'_>,
    host: ParallelStage<'_, P>,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError>
where
    B: LogicalBudgetPort,
    R: Borrow<FrozenRows>,
    P: ParallelNodeRunner<B, R> + ?Sized,
{
    cancellation.check()?;
    if host.parallel.max_in_flight == 0 {
        return Err(PortError::InvalidData);
    }
    check_sites_spec(
        group,
        schedule,
        &inputs,
        host.binding,
        host.sites,
        cancellation,
    )?;
    check_terminals_spec(
        group,
        &inputs,
        host.sites,
        host.terminals,
        host.limits,
        cancellation,
    )?;
    let node_read_offsets = compute_node_read_offsets(group)?;
    let (layout, prepared) = prepare_serial(
        group,
        schedule,
        &host.binding,
        host.source,
        &inputs,
        cancellation,
    )?;
    let mut pending = ReservedTerminalGroup::new(
        budget,
        host.binding,
        host.terminals,
        prepared.source().row_count(),
        host.limits,
        cancellation,
    )?;
    let runner = host.runner;
    for batch_idx in 0..prepared.ranges().len() {
        run_parallel_batch(
            group,
            &prepared,
            batch_idx,
            &layout,
            &node_read_offsets,
            &inputs,
            host.sites,
            host.parallel,
            &mut pending,
            runner,
            cancellation,
        )?;
    }
    cancellation.check()?;
    pending.stage_all(host.sink, cancellation)?;
    cancellation.check()
}

fn compute_node_read_offsets(group: &RuleGroupV1) -> Result<Vec<usize>, PortError> {
    let mut offsets = Vec::new();
    offsets
        .try_reserve_exact(group.nodes.len().checked_add(1).ok_or(PortError::Limit)?)
        .map_err(|_| PortError::Limit)?;
    let mut cursor = 0usize;
    offsets.push(cursor);
    for node in &group.nodes {
        cursor = cursor
            .checked_add(node.inputs.len())
            .ok_or(PortError::Limit)?;
        offsets.push(cursor);
    }
    Ok(offsets)
}

fn dependencies_settled(
    node: &RuleNodeV1,
    node_index: usize,
    next_settle: usize,
) -> Result<bool, PortError> {
    for reference in &node.inputs {
        if let RuleInputRefV1::EarlierNode { node: producer, .. } = reference {
            let idx = usize::try_from(*producer).map_err(|_| PortError::Limit)?;
            if idx >= node_index {
                return Err(PortError::InvalidData);
            }
            if idx >= next_settle {
                return Ok(false);
            }
        }
    }
    Ok(true)
}

enum NodeSlot<T, C> {
    Pending,
    InFlight(T),
    Completed(C),
    AdmitFailed(PortError),
    Settled,
}

fn cleanup_slots<B, R, P>(
    slots: &mut [NodeSlot<P::Ticket, P::Completion>],
    budget: &mut B,
    runner: &mut P,
) where
    B: LogicalBudgetPort,
    R: Borrow<FrozenRows>,
    P: ParallelNodeRunner<B, R> + ?Sized,
{
    for (index, slot) in slots.iter_mut().enumerate().rev() {
        match std::mem::replace(slot, NodeSlot::Pending) {
            NodeSlot::InFlight(ticket) => runner.abort_in_flight(budget, index, ticket),
            NodeSlot::Completed(completion) => runner.discard_completed(budget, index, completion),
            NodeSlot::Pending | NodeSlot::AdmitFailed(_) | NodeSlot::Settled => {}
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "Batch execution threads immutable group metadata, batch index, layout, offsets, sites, parallel cap, reserved terminal group, runner, and cancellation without hidden state."
)]
fn run_parallel_batch<B, R, P>(
    group: &RuleGroupV1,
    prepared: &PreparedGroup,
    batch_index: usize,
    layout: &SerialColumnLayout,
    offsets: &[usize],
    inputs: &SerialGroupInputs<'_>,
    sites: &[SerialCallSite<'_>],
    parallel: ParallelLimits,
    pending: &mut ReservedTerminalGroup<'_, B>,
    runner: &mut P,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError>
where
    B: LogicalBudgetPort,
    R: Borrow<FrozenRows>,
    P: ParallelNodeRunner<B, R> + ?Sized,
{
    let batch = prepared.ranges()[batch_index];
    let mut arena = prepared.prepare_batch_arena(
        batch_index,
        inputs.specs,
        inputs.max_columns,
        u64::try_from(inputs.max_positions).map_err(|_| PortError::Limit)?,
        inputs.arena_bytes,
        cancellation,
    )?;
    let node_count = group.nodes.len();
    let mut slots = Vec::new();
    slots
        .try_reserve_exact(node_count)
        .map_err(|_| PortError::Limit)?;
    for _ in 0..node_count {
        slots.push(NodeSlot::Pending);
    }

    let wave_result = pending.with_budget(|budget| {
        let outcome = execute_wave(
            group,
            batch,
            &mut arena,
            layout,
            offsets,
            sites,
            parallel,
            &mut slots,
            budget,
            runner,
            cancellation,
        );
        if outcome.is_err() {
            cleanup_slots(&mut slots, budget, runner);
        }
        outcome
    });
    wave_result?;

    let mut sink_pos = *offsets.get(node_count).ok_or(PortError::InvalidData)?;
    for (index, sink) in group.sinks.iter().enumerate() {
        cancellation.check()?;
        let read_slots = layout
            .reads(sink_pos, sink.inputs.len())
            .ok_or(PortError::InvalidData)?;
        arena.with_ordered_inputs(sink_pos, read_slots, |columns| {
            pending.append(index, batch, columns, cancellation)
        })?;
        cancellation.check()?;
        sink_pos += read_slots.len();
    }
    arena.finish()
}

#[expect(
    clippy::too_many_arguments,
    reason = "Wave state machine coordinates declaration-order admission, out-of-order completion staging, and topological settlement over the batch arena and shared ledger."
)]
fn execute_wave<B, R, P>(
    group: &RuleGroupV1,
    batch: BatchRange,
    arena: &mut ColumnArena<'_>,
    layout: &SerialColumnLayout,
    offsets: &[usize],
    sites: &[SerialCallSite<'_>],
    parallel: ParallelLimits,
    slots: &mut [NodeSlot<P::Ticket, P::Completion>],
    budget: &mut B,
    runner: &mut P,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError>
where
    B: LogicalBudgetPort,
    R: Borrow<FrozenRows>,
    P: ParallelNodeRunner<B, R> + ?Sized,
{
    let node_count = group.nodes.len();
    let mut next_admit = 0usize;
    let mut next_settle = 0usize;
    let mut in_flight = 0usize;
    let mut admit_halted = false;

    while next_settle < node_count {
        // 1. Settle every contiguous prefix of completed (or admit-failed) nodes
        // in strict declaration order before admitting new dependents or waiting.
        while next_settle < node_count {
            match &slots[next_settle] {
                NodeSlot::Completed(_) => {}
                NodeSlot::AdmitFailed(_) => {
                    let NodeSlot::AdmitFailed(error) =
                        std::mem::replace(&mut slots[next_settle], NodeSlot::Pending)
                    else {
                        unreachable!();
                    };
                    return Err(error);
                }
                NodeSlot::Pending | NodeSlot::InFlight(_) | NodeSlot::Settled => break,
            }
            let site = sites.get(next_settle).ok_or(PortError::InvalidData)?;
            let NodeSlot::Completed(completion) =
                std::mem::replace(&mut slots[next_settle], NodeSlot::Pending)
            else {
                unreachable!();
            };
            let retained = runner.settle(budget, next_settle, site, completion, cancellation)?;
            cancellation.check()?;
            let first_pos = *offsets.get(next_settle).ok_or(PortError::InvalidData)?;
            let read_slots = layout
                .reads(first_pos, group.nodes[next_settle].inputs.len())
                .ok_or(PortError::InvalidData)?;
            arena.retire_admitted_inputs(first_pos, read_slots)?;
            let outputs = layout
                .node_outputs(next_settle)
                .ok_or(PortError::InvalidData)?;
            let output = retained.borrow();
            if output.row_count() as u64 != batch.rows || output.column_count() != outputs.len() {
                return Err(PortError::InvalidData);
            }
            for (column, slot_id) in outputs.enumerate() {
                cancellation.check()?;
                let values = output.column(column).ok_or(PortError::InvalidData)?;
                arena.publish(batch, slot_id, values)?;
            }
            slots[next_settle] = NodeSlot::Settled;
            next_settle += 1;
        }
        if next_settle == node_count {
            break;
        }

        // 2. Greedily admit declaration-ordered ready nodes up to `max_in_flight`.
        while !admit_halted && next_admit < node_count && in_flight < parallel.max_in_flight {
            let node = &group.nodes[next_admit];
            if !dependencies_settled(node, next_admit, next_settle)? {
                break;
            }
            cancellation.check()?;
            let site = sites.get(next_admit).ok_or(PortError::InvalidData)?;
            if site.node != node {
                return Err(PortError::InvalidData);
            }
            let first_pos = *offsets.get(next_admit).ok_or(PortError::InvalidData)?;
            let read_slots = layout
                .reads(first_pos, node.inputs.len())
                .ok_or(PortError::InvalidData)?;
            let has_unsettled_earlier = next_settle < next_admit;
            let admit_outcome = arena.with_admitted_inputs(first_pos, read_slots, |columns| {
                match runner.admit(
                    budget,
                    next_admit,
                    site,
                    batch,
                    columns,
                    has_unsettled_earlier,
                    cancellation,
                ) {
                    Ok(ParallelAdmit::Dispatched(ticket)) => {
                        Ok((ParallelAdmit::Dispatched(ticket), true))
                    }
                    Ok(ParallelAdmit::WaitForEarlier) => Ok((ParallelAdmit::WaitForEarlier, false)),
                    Err(error) => Err(error),
                }
            });
            match admit_outcome {
                Ok(ParallelAdmit::Dispatched(ticket)) => {
                    slots[next_admit] = NodeSlot::InFlight(ticket);
                    in_flight += 1;
                    next_admit += 1;
                }
                Ok(ParallelAdmit::WaitForEarlier) => {
                    if !has_unsettled_earlier {
                        return Err(PortError::Limit);
                    }
                    break;
                }
                Err(error) => {
                    if !has_unsettled_earlier {
                        return Err(error);
                    }
                    // Defer reporting until all earlier in-flight nodes `< next_admit`
                    // settle so an earlier node failure always wins canonical first-error.
                    slots[next_admit] = NodeSlot::AdmitFailed(error);
                    admit_halted = true;
                    break;
                }
            }
        }

        // 3. If unsettled earlier nodes remain in flight, wait for one completion.
        if next_settle < node_count {
            if in_flight == 0 {
                // Only reachable if `slots[next_settle]` already transitioned to
                // `AdmitFailed` during step 2 when `next_settle == next_admit` (which
                // returns directly above); fail closed if violated.
                return Err(PortError::InvalidData);
            }
            cancellation.check()?;
            let (completed_idx, completion) = runner.wait_one(budget, cancellation)?;
            let Some(slot) = slots.get_mut(completed_idx) else {
                runner.discard_completed(budget, completed_idx, completion);
                return Err(PortError::InvalidData);
            };
            if !matches!(slot, NodeSlot::InFlight(_)) {
                runner.discard_completed(budget, completed_idx, completion);
                return Err(PortError::InvalidData);
            }
            *slot = NodeSlot::Completed(completion);
            in_flight -= 1;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
