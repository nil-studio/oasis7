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
    pub budget: &'a mut B,
    pub terminals: &'a [TerminalSpec<'a>],
    pub limits: TerminalGroupLimits,
    pub sink: &'a mut dyn SinkPort,
}

struct StagingFlow<'a, B: LogicalBudgetPort> {
    binding: ExecutionBinding,
    runner: &'a mut dyn SerialNodeRunner<B>,
    pending: ReservedTerminalGroup<'a, B>,
}

impl<B: LogicalBudgetPort> SerialDataflow for StagingFlow<'_, B> {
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

impl CompiledCandidate {
    /// Stage only after every batch has succeeded. The caller authenticates
    /// all bindings before entering (including for empty sources), reserves
    /// the other live buffers and discards the entire candidate on error.
    pub fn stage_serial_group<B: LogicalBudgetPort>(
        &self,
        index: usize,
        inputs: SerialGroupInputs<'_>,
        host: SerialStage<'_, B>,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        let group = self
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let schedule = self.schedules().get(index).ok_or(PortError::InvalidData)?;
        stage_group(group, schedule, inputs, host, cancellation)
    }
}

fn stage_group<B: LogicalBudgetPort>(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    inputs: SerialGroupInputs<'_>,
    host: SerialStage<'_, B>,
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
        host.budget,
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
