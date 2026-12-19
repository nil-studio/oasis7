//! Ordered dataflow over a single compiled group. The host must authenticate
//! the binding and contracts, reserve all concurrent buffers and work, and
//! discard its private candidate on any error. No worker or commit is wired.

use crate::{
    BatchRange, CancellationPort, ColumnError, ColumnSpec, ColumnWidth, CompiledCandidate,
    ConsumerSchedule, ExecutionBinding, FrozenRows, GroupPreparationLimits, PortError,
    PreparedGroup, SerialColumnLayout, SourcePort, WireNode, canonical_head_len, prepare_group,
    rule_plan::{RuleGroupV1, RuleInputRefV1, RuleNodeV1, RuleSinkV1},
};
use std::borrow::Borrow;

mod staging;
pub use staging::*;

/// Caller-admitted limits for the layout, borrowed input list, and arena.
/// The host separately accounts for the layout (nodes + 1 offsets and one
/// slot per position), up to max_positions temporary slice references, live
/// source rows, terminal staging, verified outputs and invocation scratch.
pub struct SerialGroupInputs<'a> {
    pub nodes: &'a [WireNode<'a>],
    pub specs: &'a [ColumnSpec<'a>],
    pub preparation: GroupPreparationLimits,
    pub max_nodes: usize,
    pub max_columns: usize,
    pub max_positions: usize,
    pub arena_bytes: u64,
}

/// Internal data operations only. A node supplies already verified columns.
/// Terminal callbacks may only append to disposable, private group staging.
/// No callback result is an invocation receipt or a settlement decision.
pub trait SerialDataflow<R: Borrow<FrozenRows> = FrozenRows> {
    fn node(
        &mut self,
        node: &RuleNodeV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<R, PortError>;

    fn terminal(
        &mut self,
        index: usize,
        sink: &RuleSinkV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError>;
}

impl CompiledCandidate {
    /// Use the group and schedule from the same compiler result. Validate
    /// every projection before the source is frozen, including for zero rows.
    pub fn run_serial_group(
        &self,
        index: usize,
        binding: &ExecutionBinding,
        source: &mut dyn SourcePort,
        inputs: SerialGroupInputs<'_>,
        flow: &mut dyn SerialDataflow,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        let group = self
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let schedule = self.schedules().get(index).ok_or(PortError::InvalidData)?;
        run_group(group, schedule, binding, source, inputs, flow, cancellation)
    }
}

fn validate_projection(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    layout: &SerialColumnLayout,
    inputs: &SerialGroupInputs<'_>,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    let specs = inputs.specs;
    if group.nodes.len() != inputs.nodes.len()
        || inputs.preparation.columns != layout.source_count()
        || inputs.preparation.max_rows as u64 > group.max_rows
        || specs.len() != layout.column_count()
    {
        return Err(PortError::InvalidData);
    }
    for (index, spec) in specs.iter().enumerate() {
        cancellation.check()?;
        if spec.min > spec.max
            || (index < layout.source_count() && schedule.source(index) != Some(spec.consumers))
        {
            return Err(PortError::InvalidData);
        }
    }
    for (index, (node, wire)) in group.nodes.iter().zip(inputs.nodes).enumerate() {
        cancellation.check()?;
        // The host supplies the authenticated intersection of module and
        // plan limits. A module may tighten any cap, never relax the plan.
        let cap = &node.batch_limits;
        let effective = wire.limits;
        if wire.node_id != node.node_id
            || !(1..=cap.rows).contains(&effective.rows)
            || !(1..=cap.input_bytes).contains(&effective.input_bytes)
            || !(1..=cap.request_bytes).contains(&effective.request_bytes)
            || !(1..=cap.output_bytes).contains(&effective.output_bytes)
            || !(1..=cap.batches).contains(&effective.batches)
            || wire.input_columns.len() != node.inputs.len()
        {
            return Err(PortError::InvalidData);
        }
        let slots = layout.node_outputs(index).ok_or(PortError::InvalidData)?;
        let mut output_bytes = canonical_head_len(slots.len() as u64);
        for (column, slot) in slots.enumerate() {
            output_bytes = output_bytes
                .checked_add(canonical_head_len(specs[slot].max))
                .ok_or(PortError::Limit)?;
            if schedule.output(index, column) != Some(specs[slot].consumers) {
                return Err(PortError::InvalidData);
            }
        }
        if wire.output_values_bytes != output_bytes {
            return Err(PortError::InvalidData);
        }
        for (reference, width) in node.inputs.iter().zip(wire.input_columns) {
            let expected = match *reference {
                RuleInputRefV1::Source(column) => {
                    ColumnWidth::Source(usize::try_from(column).map_err(|_| PortError::Limit)?)
                }
                RuleInputRefV1::EarlierNode { node, column } => {
                    let producer = usize::try_from(node).map_err(|_| PortError::Limit)?;
                    let column = usize::try_from(column).map_err(|_| PortError::Limit)?;
                    let slot = layout
                        .node_outputs(producer)
                        .and_then(|mut slots| slots.nth(column))
                        .ok_or(PortError::InvalidData)?;
                    ColumnWidth::UpstreamMax(specs[slot].max)
                }
            };
            if *width != expected {
                return Err(PortError::InvalidData);
            }
        }
    }
    Ok(())
}

pub(crate) fn run_group(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    binding: &ExecutionBinding,
    source: &mut dyn SourcePort,
    inputs: SerialGroupInputs<'_>,
    flow: &mut dyn SerialDataflow,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    let (layout, prepared) =
        prepare_serial(group, schedule, binding, source, &inputs, cancellation)?;
    run_batches(group, &prepared, &layout, &inputs, flow, cancellation)
}

pub(crate) fn prepare_serial(
    group: &RuleGroupV1,
    schedule: &ConsumerSchedule,
    binding: &ExecutionBinding,
    source: &mut dyn SourcePort,
    inputs: &SerialGroupInputs<'_>,
    cancellation: &mut dyn CancellationPort,
) -> Result<(SerialColumnLayout, PreparedGroup), PortError> {
    cancellation.check()?;
    let layout = schedule
        .serial_layout(inputs.max_nodes, inputs.max_columns, inputs.max_positions)
        .map_err(|error| match error {
            ColumnError::Limit => PortError::Limit,
            _ => PortError::InvalidData,
        })?;
    validate_projection(group, schedule, &layout, inputs, cancellation)?;
    let prepared = prepare_group(
        source,
        binding,
        &group.source,
        &group.group_id,
        inputs.nodes,
        inputs.preparation,
        cancellation,
    )?;
    Ok((layout, prepared))
}

fn run_batches<R: Borrow<FrozenRows>>(
    group: &RuleGroupV1,
    prepared: &PreparedGroup,
    layout: &SerialColumnLayout,
    inputs: &SerialGroupInputs<'_>,
    flow: &mut dyn SerialDataflow<R>,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    for index in 0..prepared.ranges().len() {
        run_batch(group, prepared, index, layout, inputs, flow, cancellation)?;
    }
    cancellation.check()
}

fn run_batch<R: Borrow<FrozenRows>>(
    group: &RuleGroupV1,
    prepared: &PreparedGroup,
    index: usize,
    layout: &SerialColumnLayout,
    inputs: &SerialGroupInputs<'_>,
    flow: &mut dyn SerialDataflow<R>,
    cancellation: &mut dyn CancellationPort,
) -> Result<(), PortError> {
    let batch = prepared.ranges()[index];
    let mut arena = prepared.prepare_batch_arena(
        index,
        inputs.specs,
        inputs.max_columns,
        u64::try_from(inputs.max_positions).map_err(|_| PortError::Limit)?,
        inputs.arena_bytes,
        cancellation,
    )?;
    let mut position = 0;
    for (index, node) in group.nodes.iter().enumerate() {
        cancellation.check()?;
        let slots = layout
            .reads(position, node.inputs.len())
            .ok_or(PortError::InvalidData)?;
        let retained = arena.with_ordered_inputs(position, slots, |columns| {
            flow.node(node, batch, columns, cancellation)
        })?;
        cancellation.check()?;
        position += slots.len();
        let outputs = layout.node_outputs(index).ok_or(PortError::InvalidData)?;
        // Keep the node owner through every checked publication and drop it
        // before the next invocation, including when cancellation wins.
        let output = retained.borrow();
        if output.row_count() as u64 != batch.rows || output.column_count() != outputs.len() {
            return Err(PortError::InvalidData);
        }
        for (column, slot) in outputs.enumerate() {
            cancellation.check()?;
            let values = output.column(column).ok_or(PortError::InvalidData)?;
            arena.publish(batch, slot, values)?;
        }
    }
    for (index, sink) in group.sinks.iter().enumerate() {
        cancellation.check()?;
        let slots = layout
            .reads(position, sink.inputs.len())
            .ok_or(PortError::InvalidData)?;
        arena.with_ordered_inputs(position, slots, |columns| {
            flow.terminal(index, sink, batch, columns, cancellation)
        })?;
        cancellation.check()?;
        position += slots.len();
    }
    arena.finish()
}
