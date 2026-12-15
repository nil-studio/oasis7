//! Derive the fixed serial input-position schedule from a validated plan.
//! Position IDs are group-local, reset for each batch, and are not authority.

use crate::{
    ColumnError, GroupReferenceCounts,
    rule_plan::{RuleGroupV1, RuleInputRefV1},
};

#[derive(Debug, PartialEq, Eq)]
pub struct ConsumerSchedule {
    source: Vec<Vec<u64>>,
    outputs: Vec<Vec<Vec<u64>>>,
}

impl ConsumerSchedule {
    pub fn source(&self, column: usize) -> Option<&[u64]> {
        self.source.get(column).map(Vec::as_slice)
    }
    pub fn output(&self, node: usize, column: usize) -> Option<&[u64]> {
        self.outputs.get(node)?.get(column).map(Vec::as_slice)
    }
}

/// Flat arena slots and fixed read positions derived from one compiler schedule.
/// Source slots precede node outputs in declaration order. The caller must
/// account for this layout's allocation and work in the plan budget.
#[derive(Debug, PartialEq, Eq)]
pub struct SerialColumnLayout {
    source_count: usize,
    node_offsets: Vec<usize>,
    read_columns: Vec<usize>,
}

impl SerialColumnLayout {
    pub fn source_count(&self) -> usize {
        self.source_count
    }

    pub fn column_count(&self) -> usize {
        // Construction always includes the final end offset.
        self.node_offsets[self.node_offsets.len() - 1]
    }

    pub fn node_outputs(&self, node: usize) -> Option<std::ops::Range<usize>> {
        let end = node.checked_add(1)?;
        Some(*self.node_offsets.get(node)?..*self.node_offsets.get(end)?)
    }

    pub(crate) fn reads(&self, start: usize, count: usize) -> Option<&[usize]> {
        self.read_columns.get(start..start.checked_add(count)?)
    }

    pub fn read_column(&self, position: u64) -> Option<usize> {
        let index = usize::try_from(position).ok()?;
        self.read_columns.get(index).copied()
    }
}

impl ConsumerSchedule {
    /// Build a dense position-to-slot map without relying on caller-provided
    /// column offsets. Reject oversized layouts before allocating.
    pub fn serial_layout(
        &self,
        max_nodes: usize,
        max_columns: usize,
        max_positions: usize,
    ) -> Result<SerialColumnLayout, ColumnError> {
        if self.outputs.len() > max_nodes {
            return Err(ColumnError::Limit);
        }
        let columns = self
            .outputs
            .iter()
            .try_fold(self.source.len(), |total, node| {
                total.checked_add(node.len())
            })
            .ok_or(ColumnError::Limit)?;
        if columns > max_columns {
            return Err(ColumnError::Limit);
        }
        let positions = self
            .source
            .iter()
            .chain(self.outputs.iter().flatten())
            .try_fold(0_usize, |total, column| total.checked_add(column.len()))
            .ok_or(ColumnError::Limit)?;
        if positions > max_positions {
            return Err(ColumnError::Limit);
        }
        let mut node_offsets = Vec::new();
        node_offsets
            .try_reserve_exact(
                self.outputs
                    .len()
                    .checked_add(1)
                    .ok_or(ColumnError::Limit)?,
            )
            .map_err(|_| ColumnError::Limit)?;
        let mut offset = self.source.len();
        node_offsets.push(offset);
        for node in &self.outputs {
            offset = offset.checked_add(node.len()).ok_or(ColumnError::Limit)?;
            node_offsets.push(offset);
        }
        let mut read_columns = Vec::new();
        read_columns
            .try_reserve_exact(positions)
            .map_err(|_| ColumnError::Limit)?;
        read_columns.resize(positions, usize::MAX);
        for (slot, consumers) in self
            .source
            .iter()
            .chain(self.outputs.iter().flatten())
            .enumerate()
        {
            for &position in consumers {
                let index = usize::try_from(position).map_err(|_| ColumnError::InvalidContract)?;
                let column = read_columns
                    .get_mut(index)
                    .ok_or(ColumnError::InvalidContract)?;
                if *column != usize::MAX {
                    return Err(ColumnError::InvalidContract);
                }
                *column = slot;
            }
        }
        if read_columns.contains(&usize::MAX) {
            return Err(ColumnError::InvalidContract);
        }
        Ok(SerialColumnLayout {
            source_count: self.source.len(),
            node_offsets,
            read_columns,
        })
    }
}

fn allocate_columns(counts: &[u64]) -> Result<Vec<Vec<u64>>, ColumnError> {
    let mut columns = Vec::new();
    columns
        .try_reserve_exact(counts.len())
        .map_err(|_| ColumnError::Limit)?;
    for &count in counts {
        let count = usize::try_from(count).map_err(|_| ColumnError::Limit)?;
        let mut positions = Vec::new();
        positions
            .try_reserve_exact(count)
            .map_err(|_| ColumnError::Limit)?;
        columns.push(positions);
    }
    Ok(columns)
}

fn register(
    schedule: &mut ConsumerSchedule,
    counts: &GroupReferenceCounts,
    reference: &RuleInputRefV1,
    before: usize,
    position: u64,
) -> Result<(), ColumnError> {
    let (positions, expected) = match *reference {
        RuleInputRefV1::Source(column) => {
            let column = usize::try_from(column).map_err(|_| ColumnError::InvalidReference)?;
            (schedule.source.get_mut(column), counts.source.get(column))
        }
        RuleInputRefV1::EarlierNode { node, column } => {
            let node = usize::try_from(node).map_err(|_| ColumnError::InvalidReference)?;
            let column = usize::try_from(column).map_err(|_| ColumnError::InvalidReference)?;
            if node >= before {
                return Err(ColumnError::InvalidReference);
            }
            (
                schedule
                    .outputs
                    .get_mut(node)
                    .and_then(|cols| cols.get_mut(column)),
                counts.outputs.get(node).and_then(|cols| cols.get(column)),
            )
        }
    };
    let positions = positions.ok_or(ColumnError::InvalidReference)?;
    let expected = expected.ok_or(ColumnError::InvalidReference)?;
    if positions.len() as u64 >= *expected {
        return Err(ColumnError::InvalidContract);
    }
    positions.push(position);
    Ok(())
}

/// Assign positions in node declaration/input order followed by terminal
/// declaration/input order. A repeated reference gets a distinct position.
/// Only called with counts produced by the same typed compiler stage.
pub(crate) fn build_schedule(
    group: &RuleGroupV1,
    counts: &GroupReferenceCounts,
    max_positions: u64,
) -> Result<ConsumerSchedule, ColumnError> {
    if counts.outputs.len() != group.nodes.len() {
        return Err(ColumnError::InvalidContract);
    }
    let total = counts
        .source
        .iter()
        .chain(counts.outputs.iter().flatten())
        .try_fold(0_u64, |sum, count| sum.checked_add(*count))
        .ok_or(ColumnError::Limit)?;
    if total > max_positions {
        return Err(ColumnError::Limit);
    }
    let mut schedule = ConsumerSchedule {
        source: allocate_columns(&counts.source)?,
        outputs: Vec::new(),
    };
    schedule
        .outputs
        .try_reserve_exact(counts.outputs.len())
        .map_err(|_| ColumnError::Limit)?;
    for columns in &counts.outputs {
        schedule.outputs.push(allocate_columns(columns)?);
    }
    let mut next = 0_u64;
    for (before, node) in group.nodes.iter().enumerate() {
        for reference in &node.inputs {
            register(&mut schedule, counts, reference, before, next)?;
            next = next.checked_add(1).ok_or(ColumnError::Limit)?;
        }
    }
    for sink in &group.sinks {
        for reference in &sink.inputs {
            register(&mut schedule, counts, reference, group.nodes.len(), next)?;
            next = next.checked_add(1).ok_or(ColumnError::Limit)?;
        }
    }
    if next != total
        || schedule
            .source
            .iter()
            .zip(&counts.source)
            .any(|(p, n)| p.len() as u64 != *n)
        || schedule
            .outputs
            .iter()
            .zip(&counts.outputs)
            .any(|(cols, expected)| cols.iter().zip(expected).any(|(p, n)| p.len() as u64 != *n))
    {
        return Err(ColumnError::InvalidContract);
    }
    Ok(schedule)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{RuleBatchLimitsV1, RuleDescriptorRefV1, RuleNodeV1, RuleSinkV1};

    #[test]
    fn repeated_references_have_distinct_positions_in_declaration_order() {
        let descriptor = RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [1; 32],
        };
        let source = RuleInputRefV1::Source(0);
        let output = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let node = |id: &str, inputs| RuleNodeV1 {
            node_id: id.into(),
            system_id: "s".into(),
            instance_id: id.into(),
            module_id: "m".into(),
            module_version: "1".into(),
            module_manifest_hash: [1; 32],
            wasm_hash: [2; 32],
            interface_version: "wasm-1".into(),
            metering_schedule_hash: [3; 32],
            schema: descriptor.clone(),
            inputs,
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 100,
                request_bytes: 100,
                output_bytes: 100,
                batches: 1,
            },
        };
        let group = RuleGroupV1 {
            group_id: "g".into(),
            source: descriptor.clone(),
            max_rows: 1,
            nodes: vec![
                node("a", vec![source.clone(), source.clone()]),
                node("b", vec![output.clone(), source.clone(), output.clone()]),
            ],
            sinks: vec![RuleSinkV1 {
                adapter: descriptor.clone(),
                inputs: vec![output, source],
            }],
        };
        let counts = GroupReferenceCounts {
            source: vec![4],
            outputs: vec![vec![3], vec![0]],
        };
        let schedule = build_schedule(&group, &counts, 7).unwrap();
        assert_eq!(schedule.source(0), Some(&[0, 1, 3, 6][..]));
        assert_eq!(schedule.output(0, 0), Some(&[2, 4, 5][..]));
        assert_eq!(schedule.output(1, 0), Some(&[][..]));
        assert_eq!(build_schedule(&group, &counts, 6), Err(ColumnError::Limit));
        let wrong = GroupReferenceCounts {
            source: vec![3],
            outputs: vec![vec![4], vec![0]],
        };
        assert_eq!(
            build_schedule(&group, &wrong, 7),
            Err(ColumnError::InvalidContract)
        );
    }

    #[test]
    fn four_node_supply_example_composes_schedule_and_column_arena() {
        use crate::{BatchRange, ColumnArena, ColumnSpec, PortError};

        let descriptor = RuleDescriptorRefV1 {
            id: "power".into(),
            version: "1".into(),
            hash: [1; 32],
        };
        let source = RuleInputRefV1::Source;
        let output = |node| RuleInputRefV1::EarlierNode { node, column: 0 };
        let node = |id: &str, inputs| RuleNodeV1 {
            node_id: id.into(),
            system_id: "s".into(),
            instance_id: id.into(),
            module_id: "m".into(),
            module_version: "1".into(),
            module_manifest_hash: [1; 32],
            wasm_hash: [2; 32],
            interface_version: "wasm-1".into(),
            metering_schedule_hash: [3; 32],
            schema: descriptor.clone(),
            inputs,
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 100,
                request_bytes: 100,
                output_bytes: 100,
                batches: 2,
            },
        };
        let group = RuleGroupV1 {
            group_id: "power".into(),
            source: descriptor.clone(),
            max_rows: 2,
            nodes: vec![
                node("a", vec![source(0), source(1)]),
                node("b", vec![source(2), source(3)]),
                node("c", vec![output(0), output(1)]),
                node("d", vec![output(0), output(2)]),
            ],
            sinks: vec![RuleSinkV1 {
                adapter: descriptor.clone(),
                inputs: vec![output(0), output(2), output(3)],
            }],
        };
        let counts = GroupReferenceCounts {
            source: vec![1; 4],
            outputs: vec![vec![3], vec![1], vec![2], vec![1]],
        };
        let schedule = build_schedule(&group, &counts, 11).unwrap();
        assert_eq!(schedule.output(0, 0), Some(&[4, 6, 8][..]));
        assert_eq!(schedule.output(2, 0), Some(&[7, 9][..]));
        assert_eq!(build_schedule(&group, &counts, 10), Err(ColumnError::Limit));
        let layout = schedule.serial_layout(4, 8, 11).unwrap();
        assert_eq!(layout.source_count(), 4);
        assert_eq!(layout.column_count(), 8);
        assert_eq!(layout.node_outputs(0), Some(4..5));
        assert_eq!(layout.node_outputs(3), Some(7..8));
        assert_eq!(layout.node_outputs(4), None);
        assert_eq!(
            (0..11)
                .map(|p| layout.read_column(p).unwrap())
                .collect::<Vec<_>>(),
            [0, 1, 2, 3, 4, 5, 4, 6, 4, 6, 7]
        );
        assert_eq!(layout.read_column(11), None);
        assert_eq!(schedule.serial_layout(4, 7, 11), Err(ColumnError::Limit));
        assert_eq!(schedule.serial_layout(4, 8, 10), Err(ColumnError::Limit));
        assert_eq!(schedule.serial_layout(3, 8, 11), Err(ColumnError::Limit));

        let specs: Vec<_> = (0..8)
            .map(|column| ColumnSpec {
                consumers: if column < 4 {
                    schedule.source(column).unwrap()
                } else {
                    schedule.output(column - 4, 0).unwrap()
                },
                min: 0,
                max: 10,
            })
            .collect();
        check_serial_supply(&group, &schedule, &specs);
        // 8 slots, 11 consumers and at most 4 live one-row columns.
        let metadata = 8 * 32 + 11 * 8;
        let limit = metadata + 4 * 8;
        let cases = [(0, [10, 3, 6, 5], [5, 2]), (1, [2, 4, 7, 9], [0, 0])];
        for (first, input, expected) in cases {
            let batch = BatchRange { first, rows: 1 };
            let mut arena = ColumnArena::new(batch, &specs, 8, 11, limit).unwrap();
            for (column, value) in input.into_iter().enumerate() {
                arena.publish(batch, column, &[value]).unwrap();
            }
            let read = |arena: &mut ColumnArena<'_>, column, position| {
                assert_eq!(layout.read_column(position), Some(column));
                arena.consume(batch, column, position, |values| Ok(values[0]))
            };

            // Native test formulas are only an independent component oracle;
            // these are not guest calls or a production serial executor.
            let supply = read(&mut arena, 0, 0).unwrap();
            let reserve = read(&mut arena, 1, 1).unwrap();
            arena
                .publish(batch, 4, &[supply.saturating_sub(reserve)])
                .unwrap();
            let demand = read(&mut arena, 2, 2).unwrap();
            let line = read(&mut arena, 3, 3).unwrap();
            arena.publish(batch, 5, &[demand.min(line)]).unwrap();
            let a = read(&mut arena, 4, 4).unwrap();
            let b = read(&mut arena, 5, 5).unwrap();
            arena.publish(batch, 6, &[a.min(b)]).unwrap();
            let a = read(&mut arena, 4, 6).unwrap();
            let c = read(&mut arena, 6, 7).unwrap();
            arena.publish(batch, 7, &[a - c]).unwrap();

            // All three terminal inputs must still be live, including A
            // after its two earlier reads. A wrong read cannot skip ahead.
            assert_eq!(arena.live_logical_bytes(), metadata + 3 * 8);
            assert_eq!(read(&mut arena, 4, 6), Err(PortError::Refused));
            let a = read(&mut arena, 4, 8).unwrap();
            let c = read(&mut arena, 6, 9).unwrap();
            let d = read(&mut arena, 7, 10).unwrap();
            assert_eq!(c + d, a);
            assert_eq!([c, d], expected);
            assert_eq!(arena.live_logical_bytes(), metadata);
            assert_eq!(arena.peak_logical_bytes(), limit);
            arena.finish().unwrap();
        }
    }

    fn check_serial_supply(
        group: &RuleGroupV1,
        schedule: &ConsumerSchedule,
        specs: &[crate::ColumnSpec<'_>],
    ) {
        use crate::{
            BatchRange, CancellationPort, ColumnWidth, ExecutionBinding, FrozenRows,
            GroupPreparationLimits, PortError, SerialDataflow, SerialGroupInputs, SourcePort,
            WireEnvelopeFixed, WireNode, serial_group::run_group,
        };

        struct Source(Option<FrozenRows>);
        impl SourcePort for Source {
            fn freeze(
                &mut self,
                _: &ExecutionBinding,
                descriptor: &RuleDescriptorRefV1,
                _: usize,
                _: usize,
            ) -> Result<FrozenRows, PortError> {
                assert_eq!(descriptor.id, "power");
                self.0.take().ok_or(PortError::Refused)
            }
        }

        struct Running;
        impl CancellationPort for Running {
            fn check(&mut self) -> Result<(), PortError> {
                Ok(())
            }
        }

        #[derive(Default)]
        struct Projection {
            calls: Vec<(u64, String)>,
            staged: Vec<[u64; 2]>,
            fail_at: Option<usize>,
        }

        // Host formulas test only the order and lifetime of columns.
        impl SerialDataflow for Projection {
            fn node(
                &mut self,
                node: &RuleNodeV1,
                batch: BatchRange,
                inputs: &[&[u64]],
                _: &mut dyn CancellationPort,
            ) -> Result<FrozenRows, PortError> {
                self.calls.push((batch.first, node.node_id.clone()));
                if self.fail_at == Some(self.calls.len()) {
                    return Err(PortError::Unavailable);
                }
                assert_eq!(batch.rows, 1);
                assert_eq!(inputs.len(), 2);
                let (x, y) = (inputs[0][0], inputs[1][0]);
                let value = match node.node_id.as_str() {
                    "a" => x.saturating_sub(y),
                    "b" | "c" => x.min(y),
                    "d" => x - y,
                    _ => return Err(PortError::InvalidData),
                };
                FrozenRows::try_new(1, vec![vec![value]], 1, 1)
            }

            fn terminal(
                &mut self,
                index: usize,
                _: &RuleSinkV1,
                batch: BatchRange,
                inputs: &[&[u64]],
                _: &mut dyn CancellationPort,
            ) -> Result<(), PortError> {
                assert_eq!(index, 0);
                assert_eq!(batch.first as usize, self.staged.len());
                assert_eq!(inputs.len(), 3);
                assert_eq!(inputs[0][0], inputs[1][0] + inputs[2][0]);
                self.staged.push([inputs[1][0], inputs[2][0]]);
                Ok(())
            }
        }

        let widths = [
            [ColumnWidth::Source(0), ColumnWidth::Source(1)],
            [ColumnWidth::Source(2), ColumnWidth::Source(3)],
            [ColumnWidth::UpstreamMax(10); 2],
            [ColumnWidth::UpstreamMax(10); 2],
        ];
        // One output row occupies five bytes: outer header, record header,
        // ordinal, values header and one small integer. The module tightens
        // the plan's 100-byte cap to the exact size.
        let effective = RuleBatchLimitsV1 {
            output_bytes: 5,
            ..group.nodes[0].batch_limits.clone()
        };
        let nodes: Vec<_> = group
            .nodes
            .iter()
            .zip(&widths)
            .map(|(node, columns)| WireNode {
                node_id: &node.node_id,
                input_columns: columns,
                output_values_bytes: 2,
                fixed: WireEnvelopeFixed {
                    input: 0,
                    request: 0,
                    output: 0,
                },
                limits: &effective,
            })
            .collect();
        let binding = ExecutionBinding {
            execution: [1; 32],
            plan: [2; 32],
            candidate_read_point: [3; 32],
        };
        let inputs = || SerialGroupInputs {
            nodes: &nodes,
            specs,
            preparation: GroupPreparationLimits {
                max_rows: 2,
                columns: 4,
                live_bytes: 240,
                planning_work: 36,
                max_batches: 2,
            },
            max_nodes: 4,
            max_columns: 8,
            max_positions: 11,
            arena_bytes: 376,
        };
        let source = || {
            let columns = vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]];
            Source(Some(FrozenRows::try_new(2, columns, 2, 4).unwrap()))
        };
        let run = |source: &mut Source, flow: &mut Projection| {
            run_group(
                group,
                schedule,
                &binding,
                source,
                inputs(),
                flow,
                &mut Running,
            )
        };
        let mut flow = Projection::default();
        run(&mut source(), &mut flow).unwrap();
        assert_eq!(flow.staged, [[5, 2], [0, 0]]);
        assert_eq!(flow.calls.len(), 8);
        for (index, (first, name)) in flow.calls.iter().enumerate() {
            assert_eq!(*first as usize, index / 4);
            assert_eq!(name, &group.nodes[index % 4].node_id);
        }
        let mut failed = Projection {
            fail_at: Some(6),
            ..Default::default()
        };
        assert_eq!(run(&mut source(), &mut failed), Err(PortError::Unavailable));
        assert_eq!(failed.calls.len(), 6);
        // First-batch staging stays private and must be discarded by the caller.
        assert_eq!(failed.staged, [[5, 2]]);
        let mut empty = Source(Some(FrozenRows::try_new(0, vec![vec![]; 4], 2, 4).unwrap()));
        let mut flow = Projection::default();
        run(&mut empty, &mut flow).unwrap();
        assert!(empty.0.is_none() && flow.calls.is_empty() && flow.staged.is_empty());

        // The final output has no downstream wire projection. A stale
        // one-byte value estimate must still be rejected before freezing.
        let mut wide = specs.to_vec();
        wide[7].max = 256;
        let mut untouched = source();
        assert_eq!(
            run_group(
                group,
                schedule,
                &binding,
                &mut untouched,
                SerialGroupInputs {
                    specs: &wide,
                    ..inputs()
                },
                &mut flow,
                &mut Running,
            ),
            Err(PortError::InvalidData)
        );
        assert!(untouched.0.is_some() && flow.calls.is_empty());

        for (cap, error) in [(4, PortError::Limit), (101, PortError::InvalidData)] {
            let changed = RuleBatchLimitsV1 {
                output_bytes: cap,
                ..effective.clone()
            };
            let changed_nodes: Vec<_> = nodes
                .iter()
                .map(|wire| WireNode {
                    node_id: wire.node_id,
                    input_columns: wire.input_columns,
                    output_values_bytes: wire.output_values_bytes,
                    fixed: wire.fixed,
                    limits: &changed,
                })
                .collect();
            let mut candidate = source();
            assert_eq!(
                run_group(
                    group,
                    schedule,
                    &binding,
                    &mut candidate,
                    SerialGroupInputs {
                        nodes: &changed_nodes,
                        ..inputs()
                    },
                    &mut flow,
                    &mut Running,
                ),
                Err(error)
            );
            assert_eq!(candidate.0.is_some(), cap == 101);
            assert!(flow.calls.is_empty());
        }
        let mut bad_specs = specs.to_vec();
        bad_specs.swap(0, 1);
        let mut untouched = source();
        assert_eq!(
            run_group(
                group,
                schedule,
                &binding,
                &mut untouched,
                SerialGroupInputs {
                    specs: &bad_specs,
                    ..inputs()
                },
                &mut flow,
                &mut Running,
            ),
            Err(PortError::InvalidData)
        );
        assert!(untouched.0.is_some() && flow.calls.is_empty());
    }
}
