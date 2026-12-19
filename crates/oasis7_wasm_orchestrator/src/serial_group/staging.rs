//! Compose serial traversal with the existing all-terminal reservation.
//! Only the owner can apply a complete group to its disposable candidate.

use super::{prepare_serial, run_batches};
use crate::{
    BatchRange, BorrowedCandidate, CancellationPort, CompiledCandidate, ConsumerSchedule,
    ExecutionBinding, FrozenRows, LogicalBudgetPort, PortError, ReservedTerminalGroup,
    SerialCallSite, SerialDataflow, SerialGroupInputs, SinkPort, SourcePort, TerminalGroupLimits,
    TerminalSpec,
    rule_plan::{RuleGroupV1, RuleInputRefV1, RuleNodeV1, RuleSinkV1},
};
use std::borrow::Borrow;

/// The host supplies verified node results and uses this same ledger while
/// staging is live. Returning columns alone cannot authorize settlement.
/// A host with a live memory reservation can return its owner as `R`. The
/// traversal borrows the rows once, then drops that owner before the next
/// node or terminal. The host is responsible for keeping the charge live.
pub trait SerialNodeRunner<B: LogicalBudgetPort, R: Borrow<FrozenRows> = FrozenRows> {
    fn run_node(
        &mut self,
        budget: &mut B,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<R, PortError>;
}

pub struct SerialStage<'a, B: LogicalBudgetPort, R: Borrow<FrozenRows> = FrozenRows> {
    pub binding: ExecutionBinding,
    /// One independently authenticated call site per declared node.
    pub sites: &'a [SerialCallSite<'a>],
    pub source: &'a mut dyn SourcePort,
    pub runner: &'a mut dyn SerialNodeRunner<B, R>,
    pub terminals: &'a [TerminalSpec<'a>],
    pub limits: TerminalGroupLimits,
    pub sink: &'a mut dyn SinkPort,
}

struct StagingFlow<'runner, 'pending, B: LogicalBudgetPort, R: Borrow<FrozenRows>> {
    sites: &'runner [SerialCallSite<'runner>],
    next: usize,
    runner: &'runner mut dyn SerialNodeRunner<B, R>,
    pending: ReservedTerminalGroup<'pending, B>,
}

impl<B: LogicalBudgetPort, R: Borrow<FrozenRows>> SerialDataflow<R> for StagingFlow<'_, '_, B, R> {
    fn node(
        &mut self,
        node: &RuleNodeV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<R, PortError> {
        let site = self.sites.get(self.next).ok_or(PortError::InvalidData)?;
        if site.node != node {
            return Err(PortError::InvalidData);
        }
        self.next += 1;
        if self.next == self.sites.len() {
            self.next = 0;
        }
        self.pending.with_budget(|budget| {
            self.runner
                .run_node(budget, site, batch, inputs, cancellation)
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
        if self.next != 0 {
            return Err(PortError::InvalidData);
        }
        self.pending.append(index, batch, inputs, cancellation)
    }
}

/// Lend one group's ports only after the preceding group's private staging
/// succeeds. The host authenticates the current read point, descriptors and
/// installations before returning, including for a group with no rows.
pub trait SerialPlanHost<B: LogicalBudgetPort, R: Borrow<FrozenRows> = FrozenRows> {
    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'a>, SerialStage<'a, B, R>), PortError>;
}

impl CompiledCandidate {
    /// Walk the canonical group order on a single host-owned ledger.
    /// Errors invalidate the entire private candidate, including previously
    /// staged groups. No commit or event routing occurs in this traversal.
    pub fn stage_serial_plan<B: LogicalBudgetPort>(
        &self,
        initial: &ExecutionBinding,
        host: &mut dyn SerialPlanHost<B, impl Borrow<FrozenRows>>,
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
        host: SerialStage<'_, B, impl Borrow<FrozenRows>>,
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

impl BorrowedCandidate<'_> {
    /// Walk the canonical group order on a single host-owned ledger for an
    /// already-owned `RulePlanV1` compiled via `compile_reserved_borrowed_candidate`.
    pub fn stage_serial_plan<B: LogicalBudgetPort>(
        &self,
        initial: &ExecutionBinding,
        host: &mut dyn SerialPlanHost<B, impl Borrow<FrozenRows>>,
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

    /// Stage one group on a single host-owned ledger after validating all call
    /// sites and terminal column projections prior to freezing the source.
    pub fn stage_serial_group<B: LogicalBudgetPort>(
        &self,
        index: usize,
        inputs: SerialGroupInputs<'_>,
        host: SerialStage<'_, B, impl Borrow<FrozenRows>>,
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

fn stage_plan<B: LogicalBudgetPort, R: Borrow<FrozenRows>>(
    groups: &[RuleGroupV1],
    schedules: &[ConsumerSchedule],
    initial: &ExecutionBinding,
    host: &mut dyn SerialPlanHost<B, R>,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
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

/// Authenticate in the host, then cross-check the exact projection before
/// touching the source. A zero-row group never gets a later node callback.
pub(crate) fn check_sites_spec(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    inputs: &SerialGroupInputs<'_>,
    binding: ExecutionBinding,
    sites: &[SerialCallSite<'_>],
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    if sites.len() != group.nodes.len() || sites.len() != inputs.nodes.len() {
        return Err(PortError::InvalidData);
    }
    if sites.len() > inputs.max_nodes || inputs.specs.len() > inputs.max_columns {
        return Err(PortError::Limit);
    }
    let mut slot = inputs.preparation.columns;
    for (index, site) in sites.iter().enumerate() {
        cancellation.check()?;
        site.check_installation()?;
        if site.binding != binding
            || site.group_id != group.group_id
            || site.node != &group.nodes[index]
            || site.effective != inputs.nodes[index].limits
            || site.world_config_hash != sites[0].world_config_hash
            || site.time != sites[0].time
            || site.journal_height != sites[0].journal_height
            || schedule.output(index, site.outputs.len()).is_some()
        {
            return Err(PortError::InvalidData);
        }
        for (column, &(min, max)) in site.outputs.iter().enumerate() {
            cancellation.check()?;
            let spec = inputs.specs.get(slot).ok_or(PortError::InvalidData)?;
            if schedule.output(index, column).is_none() || (spec.min, spec.max) != (min, max) {
                return Err(PortError::InvalidData);
            }
            slot += 1;
        }
    }
    if slot != inputs.specs.len() {
        return Err(PortError::InvalidData);
    }
    Ok(())
}

pub(crate) fn check_terminals_spec(
    group: &RuleGroupV1,
    inputs: &SerialGroupInputs<'_>,
    sites: &[SerialCallSite<'_>],
    terminals: &[TerminalSpec<'_>],
    limits: TerminalGroupLimits,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    if terminals.len() != group.sinks.len() {
        return Err(PortError::InvalidData);
    }
    if terminals.len() > limits.max_terminals {
        return Err(PortError::Limit);
    }
    let mut total_columns = 0usize;
    for (spec, sink) in terminals.iter().zip(&group.sinks) {
        cancellation.check()?;
        if spec.descriptor != &sink.adapter || spec.columns.len() != sink.inputs.len() {
            return Err(PortError::InvalidData);
        }
        total_columns = total_columns
            .checked_add(spec.columns.len())
            .filter(|count| *count <= limits.max_columns)
            .ok_or(PortError::Limit)?;
        for (col, reference) in spec.columns.iter().zip(&sink.inputs) {
            cancellation.check()?;
            if col.min > col.max {
                return Err(PortError::InvalidData);
            }
            let slot = match *reference {
                RuleInputRefV1::Source(column) => {
                    let idx = usize::try_from(column).map_err(|_| PortError::Limit)?;
                    if idx >= inputs.preparation.columns {
                        return Err(PortError::InvalidData);
                    }
                    idx
                }
                RuleInputRefV1::EarlierNode { node, column } => {
                    let node_idx = usize::try_from(node).map_err(|_| PortError::Limit)?;
                    let col_idx = usize::try_from(column).map_err(|_| PortError::Limit)?;
                    let prefix = sites.get(..node_idx).ok_or(PortError::InvalidData)?;
                    let target = sites.get(node_idx).ok_or(PortError::InvalidData)?;
                    if col_idx >= target.outputs.len() {
                        return Err(PortError::InvalidData);
                    }
                    let mut offset = inputs.preparation.columns;
                    for earlier in prefix {
                        offset = offset
                            .checked_add(earlier.outputs.len())
                            .ok_or(PortError::Limit)?;
                    }
                    offset.checked_add(col_idx).ok_or(PortError::Limit)?
                }
            };
            let producer = inputs.specs.get(slot).ok_or(PortError::InvalidData)?;
            if producer.min > producer.max || col.min > producer.min || producer.max > col.max {
                return Err(PortError::InvalidData);
            }
        }
    }
    Ok(())
}

fn stage_group<B: LogicalBudgetPort, R: Borrow<FrozenRows>>(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    inputs: SerialGroupInputs<'_>,
    host: SerialStage<'_, B, R>,
    budget: &mut B,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    cancellation.check()?;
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
        sites: host.sites,
        next: 0,
        runner: host.runner,
        pending,
    };
    run_batches(group, &prepared, &layout, &inputs, &mut flow, cancellation)?;
    flow.pending.stage_all(host.sink, cancellation)?;
    cancellation.check()
}

#[cfg(test)]
mod tests;
