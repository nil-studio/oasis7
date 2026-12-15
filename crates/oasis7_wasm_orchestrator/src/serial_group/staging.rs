//! Compose serial traversal with the existing all-terminal reservation.
//! Only the owner can apply a complete group to its disposable candidate.

use super::{prepare_serial, run_batches};
use crate::{
    BatchRange, CancellationPort, CompiledCandidate, ConsumerSchedule, ExecutionBinding, FrozenRows,
    LogicalBudgetPort, PortError, ReservedTerminalGroup, SerialDataflow, SerialGroupInputs, SinkPort,
    SourcePort, TerminalGroupLimits, TerminalSpec,
    rule_plan::{RuleGroupV1, RuleNodeV1, RuleSinkV1},
};

/// The host supplies verified node results and uses this same ledger while
/// staging is live. Returning columns alone cannot authorize settlement.
pub trait SerialNodeRunner<B: LogicalBudgetPort> {
    fn run_node(
        &mut self,
        budget: &mut B,
        binding: &ExecutionBinding,
        node: &RuleNodeV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError>;
}

pub struct SerialStage<'a, B: LogicalBudgetPort> {
    pub binding: ExecutionBinding,
    pub source: &'a mut dyn SourcePort,
    pub runner: &'a mut dyn SerialNodeRunner<B>,
    pub terminals: &'a [TerminalSpec<'a>],
    pub limits: TerminalGroupLimits,
    pub sink: &'a mut dyn SinkPort,
}

struct StagingFlow<'runner, 'pending, B: LogicalBudgetPort> {
    binding: ExecutionBinding,
    runner: &'runner mut dyn SerialNodeRunner<B>,
    pending: ReservedTerminalGroup<'pending, B>,
}

impl<B: LogicalBudgetPort> SerialDataflow for StagingFlow<'_, '_, B> {
    fn node(
        &mut self,
        node: &RuleNodeV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        self.pending.with_budget(|budget| {
            self.runner
                .run_node(budget, &self.binding, node, batch, inputs, cancellation)
        })
    }

    fn terminal(
        &mut self,
        index: usize,
        _: &RuleSinkV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        self.pending.append(index, batch, inputs, cancellation)
    }
}

/// Lend one group's ports only after the preceding group's private staging
/// succeeds. The host authenticates the current read point, descriptors and
/// installations before returning, including for a group with no rows.
pub trait SerialPlanHost<B: LogicalBudgetPort> {
    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'a>, SerialStage<'a, B>), PortError>;
}

impl CompiledCandidate {
    /// Walk the canonical group order on a single host-owned ledger.
    /// Errors invalidate the entire private candidate, including previously
    /// staged groups. No commit or event routing occurs in this traversal.
    pub fn stage_serial_plan<B: LogicalBudgetPort>(
        &self,
        initial: &ExecutionBinding,
        host: &mut dyn SerialPlanHost<B>,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        stage_plan(
            &self.plan().groups,
            self.schedules(),
            initial,
            host,
            budget,
            cancellation,
        )
    }

    /// Stage only after every batch has succeeded. The caller authenticates
    /// all bindings before entering (including for empty sources), reserves
    /// the other live buffers and discards the entire candidate on error.
    pub fn stage_serial_group<B: LogicalBudgetPort>(
        &self,
        index: usize,
        inputs: SerialGroupInputs<'_>,
        host: SerialStage<'_, B>,
        budget: &mut B,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        let group = self
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let schedule = self.schedules().get(index).ok_or(PortError::InvalidData)?;
        stage_group(group, schedule, inputs, host, budget, cancellation)
    }
}

fn stage_plan<B: LogicalBudgetPort>(
    groups: &[RuleGroupV1],
    schedules: &[ConsumerSchedule],
    initial: &ExecutionBinding,
    host: &mut dyn SerialPlanHost<B>,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    cancellation.check()?;
    if groups.len() != schedules.len() {
        return Err(PortError::InvalidData);
    }
    for (index, (group, schedule)) in groups.iter().zip(schedules).enumerate() {
        cancellation.check()?;
        let (inputs, stage) = host.enter(index, group, cancellation)?;
        if stage.binding.execution != initial.execution
            || stage.binding.plan != initial.plan
            || (index == 0 && stage.binding.candidate_read_point != initial.candidate_read_point)
        {
            return Err(PortError::InvalidData);
        }
        stage_group(group, schedule, inputs, stage, budget, cancellation)?;
    }
    cancellation.check()
}

fn stage_group<B: LogicalBudgetPort>(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    inputs: SerialGroupInputs<'_>,
    host: SerialStage<'_, B>,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    cancellation.check()?;
    if host.terminals.len() != group.sinks.len() {
        return Err(PortError::InvalidData);
    }
    if host.terminals.len() > host.limits.max_terminals {
        return Err(PortError::Limit);
    }
    for (spec, sink) in host.terminals.iter().zip(&group.sinks) {
        cancellation.check()?;
        if spec.descriptor != &sink.adapter || spec.columns.len() != sink.inputs.len() {
            return Err(PortError::InvalidData);
        }
    }
    let (layout, prepared) = prepare_serial(
        group,
        schedule,
        &host.binding,
        host.source,
        &inputs,
        cancellation,
    )?;
    let pending = ReservedTerminalGroup::new(
        budget,
        host.binding,
        host.terminals,
        prepared.source().row_count(),
        host.limits,
        cancellation,
    )?;
    let mut flow = StagingFlow {
        binding: host.binding,
        runner: host.runner,
        pending,
    };
    run_batches(group, &prepared, &layout, &inputs, &mut flow, cancellation)?;
    flow.pending.stage_all(host.sink, cancellation)?;
    cancellation.check()
}

#[cfg(test)]
mod tests;
