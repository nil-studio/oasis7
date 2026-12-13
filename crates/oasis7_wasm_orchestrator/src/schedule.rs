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
}
