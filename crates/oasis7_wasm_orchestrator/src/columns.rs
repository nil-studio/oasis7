//! Validate resolved column contracts against the canonical plan.
//! Runtime must authenticate these descriptors and permissions beforehand.
//! TypedStructure still conveys no activation or world-write authority.

use crate::{
    GraphError, StructuralPlan,
    graph::compile_decoded,
    rule_plan::{
        RuleDescriptorRefV1, RuleInputRefV1, RulePlanLimitsV1, RuleWireBoundsV1,
        decode_rule_plan_v1,
    },
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ColumnContract<'a> {
    pub semantic: &'a str,
    pub unit: &'a str,
    pub min: u64,
    pub max: u64,
}

impl ColumnContract<'_> {
    fn valid(self) -> bool {
        !self.semantic.is_empty()
            && self.semantic.len() <= 256
            && !self.unit.is_empty()
            && self.unit.len() <= 256
            && self.min <= self.max
    }

    fn accepts(self, source: Self) -> bool {
        self.semantic == source.semantic
            && self.unit == source.unit
            && self.min <= source.min
            && source.max <= self.max
    }
}

/// Per-position permission resolved by the host, not inferred from a plan
/// reference. It binds the exact group-local producer and column.
pub struct InputContract<'a> {
    pub column: ColumnContract<'a>,
    pub permitted: &'a RuleInputRefV1,
}

pub struct NodeColumns<'a> {
    pub node_id: &'a str,
    pub descriptor: &'a RuleDescriptorRefV1,
    pub inputs: &'a [InputContract<'a>],
    pub outputs: &'a [ColumnContract<'a>],
}

pub struct SinkColumns<'a> {
    pub descriptor: &'a RuleDescriptorRefV1,
    pub inputs: &'a [InputContract<'a>],
}

pub struct GroupColumns<'a> {
    pub group_id: &'a str,
    pub source: &'a RuleDescriptorRefV1,
    pub source_columns: &'a [ColumnContract<'a>],
    pub nodes: &'a [NodeColumns<'a>],
    pub sinks: &'a [SinkColumns<'a>],
}

#[derive(Debug, PartialEq, Eq)]
pub enum ColumnError {
    Graph(GraphError),
    DescriptorMismatch,
    InvalidContract,
    InvalidReference,
    Permission,
    Incompatible,
    Limit,
}

#[derive(Debug, PartialEq, Eq)]
pub struct GroupReferenceCounts {
    pub source: Vec<u64>,
    pub outputs: Vec<Vec<u64>>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TypedStructure {
    pub graph: StructuralPlan,
    pub references: Vec<GroupReferenceCounts>,
}

fn reserve_counts(len: usize) -> Result<Vec<u64>, ColumnError> {
    let mut values = Vec::new();
    values
        .try_reserve_exact(len)
        .map_err(|_| ColumnError::Limit)?;
    values.resize(len, 0);
    Ok(values)
}

fn charge_columns(used: &mut usize, n: usize, max: usize) -> Result<(), ColumnError> {
    *used = used.checked_add(n).ok_or(ColumnError::Limit)?;
    if *used > max {
        return Err(ColumnError::Limit);
    }
    Ok(())
}

fn count_ref(
    input: &RuleInputRefV1,
    target: &InputContract<'_>,
    group: &GroupColumns<'_>,
    before: usize,
    counts: &mut GroupReferenceCounts,
) -> Result<(), ColumnError> {
    if input != target.permitted {
        return Err(ColumnError::Permission);
    }
    let (source, counter) = match *input {
        RuleInputRefV1::Source(column) => {
            let index = usize::try_from(column).map_err(|_| ColumnError::InvalidReference)?;
            (
                group.source_columns.get(index),
                counts.source.get_mut(index),
            )
        }
        RuleInputRefV1::EarlierNode { node, column } => {
            let node = usize::try_from(node).map_err(|_| ColumnError::InvalidReference)?;
            let column = usize::try_from(column).map_err(|_| ColumnError::InvalidReference)?;
            if node >= before {
                return Err(ColumnError::InvalidReference);
            }
            (
                group.nodes.get(node).and_then(|n| n.outputs.get(column)),
                counts.outputs.get_mut(node).and_then(|n| n.get_mut(column)),
            )
        }
    };
    let source = source.ok_or(ColumnError::InvalidReference)?;
    let counter = counter.ok_or(ColumnError::InvalidReference)?;
    if !target.column.accepts(*source) {
        return Err(ColumnError::Incompatible);
    }
    *counter = counter.checked_add(1).ok_or(ColumnError::Limit)?;
    Ok(())
}

fn check_inputs(
    references: &[RuleInputRefV1],
    inputs: &[InputContract<'_>],
    group: &GroupColumns<'_>,
    before: usize,
    counts: &mut GroupReferenceCounts,
) -> Result<(), ColumnError> {
    if references.len() != inputs.len() {
        return Err(ColumnError::DescriptorMismatch);
    }
    for (reference, input) in references.iter().zip(inputs) {
        if !input.column.valid() {
            return Err(ColumnError::InvalidContract);
        }
        count_ref(reference, input, group, before, counts)?;
    }
    Ok(())
}

/// Parse once, check structural limits, then resolve every declared position
/// against caller-authenticated immutable contracts. max_columns bounds all
/// supplied column positions before allocating reference counters. Runtime
/// must separately meter descriptor resolution and cumulative live memory.
pub fn compile_typed_structure(
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host: &RulePlanLimitsV1,
    resolved: &[GroupColumns<'_>],
    max_columns: usize,
) -> Result<TypedStructure, ColumnError> {
    let plan = decode_rule_plan_v1(bytes, wire_bounds)
        .map_err(|_| ColumnError::Graph(GraphError::Wire))?;
    let graph = compile_decoded(&plan, host).map_err(ColumnError::Graph)?;
    validate_columns_decoded(&plan, graph, resolved, max_columns)
}

pub(crate) fn validate_columns_decoded(
    plan: &crate::rule_plan::RulePlanV1,
    graph: StructuralPlan,
    resolved: &[GroupColumns<'_>],
    max_columns: usize,
) -> Result<TypedStructure, ColumnError> {
    if resolved.len() != plan.groups.len() {
        return Err(ColumnError::DescriptorMismatch);
    }
    let mut used_columns = 0;
    let mut references = Vec::new();
    references
        .try_reserve_exact(resolved.len())
        .map_err(|_| ColumnError::Limit)?;
    for (group, descriptors) in plan.groups.iter().zip(resolved) {
        if group.group_id != descriptors.group_id
            || &group.source != descriptors.source
            || group.nodes.len() != descriptors.nodes.len()
            || group.sinks.len() != descriptors.sinks.len()
        {
            return Err(ColumnError::DescriptorMismatch);
        }
        charge_columns(
            &mut used_columns,
            descriptors.source_columns.len(),
            max_columns,
        )?;
        if descriptors
            .source_columns
            .iter()
            .any(|column| !column.valid())
        {
            return Err(ColumnError::InvalidContract);
        }
        for (node, schema) in group.nodes.iter().zip(descriptors.nodes) {
            if node.node_id != schema.node_id
                || &node.schema != schema.descriptor
                || node.inputs.len() != schema.inputs.len()
            {
                return Err(ColumnError::DescriptorMismatch);
            }
            charge_columns(&mut used_columns, schema.inputs.len(), max_columns)?;
            charge_columns(&mut used_columns, schema.outputs.len(), max_columns)?;
            if schema.outputs.iter().any(|column| !column.valid()) {
                return Err(ColumnError::InvalidContract);
            }
        }
        for (sink, schema) in group.sinks.iter().zip(descriptors.sinks) {
            if &sink.adapter != schema.descriptor || sink.inputs.len() != schema.inputs.len() {
                return Err(ColumnError::DescriptorMismatch);
            }
            charge_columns(&mut used_columns, schema.inputs.len(), max_columns)?;
        }

        let mut counts = GroupReferenceCounts {
            source: reserve_counts(descriptors.source_columns.len())?,
            outputs: Vec::new(),
        };
        counts
            .outputs
            .try_reserve_exact(descriptors.nodes.len())
            .map_err(|_| ColumnError::Limit)?;
        for schema in descriptors.nodes {
            counts.outputs.push(reserve_counts(schema.outputs.len())?);
        }
        for (index, (node, schema)) in group.nodes.iter().zip(descriptors.nodes).enumerate() {
            check_inputs(&node.inputs, schema.inputs, descriptors, index, &mut counts)?;
        }
        for (sink, schema) in group.sinks.iter().zip(descriptors.sinks) {
            check_inputs(
                &sink.inputs,
                schema.inputs,
                descriptors,
                group.nodes.len(),
                &mut counts,
            )?;
        }
        references.push(counts);
    }
    Ok(TypedStructure { graph, references })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contracts_require_semantics_units_and_contained_range() {
        let narrow = ColumnContract {
            semantic: "power",
            unit: "W",
            min: 1,
            max: 20,
        };
        let broad = ColumnContract {
            min: 0,
            max: 100,
            ..narrow
        };
        assert!(broad.accepts(narrow));
        assert!(!narrow.accepts(broad));
        assert!(!broad.accepts(ColumnContract {
            unit: "kW",
            ..narrow
        }));
        assert!(!broad.accepts(ColumnContract {
            semantic: "energy",
            ..narrow
        }));
        assert!(!ColumnContract { min: 21, ..narrow }.valid());
    }

    #[test]
    fn exact_permissions_and_per_column_counts() {
        let descriptor = RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [0; 32],
        };
        let source = RuleInputRefV1::Source(0);
        let parent = RuleInputRefV1::EarlierNode { node: 0, column: 1 };
        let column = ColumnContract {
            semantic: "power",
            unit: "W",
            min: 0,
            max: 100,
        };
        let nodes = [NodeColumns {
            node_id: "a",
            descriptor: &descriptor,
            inputs: &[],
            outputs: &[column, column],
        }];
        let source_columns = [column];
        let group = GroupColumns {
            group_id: "g",
            source: &descriptor,
            source_columns: &source_columns,
            nodes: &nodes,
            sinks: &[],
        };
        let mut counts = GroupReferenceCounts {
            source: vec![0],
            outputs: vec![vec![0, 0]],
        };
        let source_target = InputContract {
            column,
            permitted: &source,
        };
        count_ref(&source, &source_target, &group, 0, &mut counts).unwrap();
        let parent_target = InputContract {
            column,
            permitted: &parent,
        };
        for _ in 0..2 {
            count_ref(&parent, &parent_target, &group, 1, &mut counts).unwrap();
        }
        assert_eq!(counts.source, vec![1]);
        assert_eq!(counts.outputs, vec![vec![0, 2]]);
        assert_eq!(
            count_ref(&source, &parent_target, &group, 1, &mut counts),
            Err(ColumnError::Permission)
        );
        assert_eq!(
            count_ref(&parent, &parent_target, &group, 0, &mut counts),
            Err(ColumnError::InvalidReference)
        );
        let missing = RuleInputRefV1::Source(1);
        assert_eq!(
            count_ref(
                &missing,
                &InputContract {
                    column,
                    permitted: &missing
                },
                &group,
                1,
                &mut counts
            ),
            Err(ColumnError::InvalidReference)
        );
        assert_eq!(
            count_ref(
                &source,
                &InputContract {
                    column: ColumnContract { max: 99, ..column },
                    permitted: &source,
                },
                &group,
                1,
                &mut counts
            ),
            Err(ColumnError::Incompatible)
        );
        assert_eq!(counts.source, vec![1]);
        assert_eq!(counts.outputs, vec![vec![0, 2]]);
    }
}
