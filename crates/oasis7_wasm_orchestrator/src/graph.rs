//! Bounded structural compilation of the canonical RulePlan V1 graph.
//! Resolved descriptor, authority and resource admission are separate checks.
//! A StructuralPlan is not an executable or authorized plan.

use std::collections::BTreeSet;

use crate::rule_plan::{
    RuleInputRefV1, RulePlanLimitsV1, RulePlanV1, RuleWireBoundsV1, decode_rule_plan_v1,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphError {
    Wire,
    Limit,
    DuplicateId,
    MissingOrForwardReference,
    UnreachableNode,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StructuralNode {
    pub depth: u64,
    /// Number of declared references, including duplicate input positions.
    pub consumers: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StructuralGroup {
    pub nodes: Vec<StructuralNode>,
    pub edges: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StructuralPlan {
    pub groups: Vec<StructuralGroup>,
    pub nodes: u64,
    pub edges: u64,
    pub max_rows: u64,
}

fn sum(a: u64, b: u64) -> Result<u64, GraphError> {
    a.checked_add(b).ok_or(GraphError::Limit)
}

fn bounded_add(value: &mut u64, n: u64, limit: u64) -> Result<(), GraphError> {
    let total = sum(*value, n)?;
    if total > limit {
        return Err(GraphError::Limit);
    }
    *value = total;
    Ok(())
}

fn require_limits(plan: &RulePlanLimitsV1, host: &RulePlanLimitsV1) -> Result<(), GraphError> {
    for (declared, upper) in [
        (plan.groups, host.groups),
        (plan.nodes, host.nodes),
        (plan.edges, host.edges),
        (plan.chain, host.chain),
        (plan.fanout, host.fanout),
        (plan.rows, host.rows),
        (plan.calls, host.calls),
        (plan.input_bytes, host.input_bytes),
        (plan.request_bytes, host.request_bytes),
        (plan.output_bytes, host.output_bytes),
        (plan.fuel, host.fuel),
        (plan.work, host.work),
        (plan.live_bytes, host.live_bytes),
        (plan.original_events, host.original_events),
    ] {
        if declared == 0 || declared > upper {
            return Err(GraphError::Limit);
        }
    }
    Ok(())
}

fn earlier(reference: &RuleInputRefV1, before: usize) -> Result<Option<usize>, GraphError> {
    match reference {
        RuleInputRefV1::Source(_) => Ok(None),
        RuleInputRefV1::EarlierNode { node, .. } => {
            let index =
                usize::try_from(*node).map_err(|_| GraphError::MissingOrForwardReference)?;
            if index >= before {
                return Err(GraphError::MissingOrForwardReference);
            }
            Ok(Some(index))
        }
    }
}

fn register_edges(
    inputs: &[RuleInputRefV1],
    before: usize,
    compiled: &mut [StructuralNode],
    edges: &mut u64,
    limits: &RulePlanLimitsV1,
) -> Result<u64, GraphError> {
    let mut parent_depth = 0;
    for input in inputs {
        bounded_add(edges, 1, limits.edges)?;
        if let Some(index) = earlier(input, before)? {
            let parent = &mut compiled[index];
            bounded_add(&mut parent.consumers, 1, limits.fanout)?;
            parent_depth = parent_depth.max(parent.depth);
        }
    }
    Ok(parent_depth)
}

/// Structural checks are performed only after the bounded canonical decoder.
/// Column widths, schema permissions, settlement coverage, authenticated
/// descriptors and worst-case execution resources are checked by later stages.
pub fn compile_structure(
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host: &RulePlanLimitsV1,
) -> Result<StructuralPlan, GraphError> {
    let plan = decode_rule_plan_v1(bytes, wire_bounds).map_err(|_| GraphError::Wire)?;
    compile_decoded(&plan, host)
}

pub(crate) fn compile_decoded(
    plan: &RulePlanV1,
    host: &RulePlanLimitsV1,
) -> Result<StructuralPlan, GraphError> {
    let limits = &plan.limits;
    require_limits(limits, host)?;
    if plan.groups.len() as u64 > limits.groups {
        return Err(GraphError::Limit);
    }
    let mut groups = Vec::new();
    groups
        .try_reserve_exact(plan.groups.len())
        .map_err(|_| GraphError::Limit)?;
    let mut group_ids = BTreeSet::new();
    let mut total_nodes = 0;
    let mut total_edges = 0;
    let mut total_rows = 0;
    for group in &plan.groups {
        if !group_ids.insert(group.group_id.as_str()) {
            return Err(GraphError::DuplicateId);
        }
        bounded_add(&mut total_nodes, group.nodes.len() as u64, limits.nodes)?;
        bounded_add(&mut total_rows, group.max_rows, limits.rows)?;
        let edge_start = total_edges;
        let mut node_ids = BTreeSet::new();
        let mut nodes = Vec::new();
        nodes
            .try_reserve_exact(group.nodes.len())
            .map_err(|_| GraphError::Limit)?;
        for (index, node) in group.nodes.iter().enumerate() {
            if !node_ids.insert(node.node_id.as_str()) {
                return Err(GraphError::DuplicateId);
            }
            let parent_depth =
                register_edges(&node.inputs, index, &mut nodes, &mut total_edges, limits)?;
            let depth = sum(parent_depth, 1)?;
            if depth > limits.chain {
                return Err(GraphError::Limit);
            }
            nodes.push(StructuralNode {
                depth,
                consumers: 0,
            });
        }
        let mut reachable = Vec::new();
        reachable
            .try_reserve_exact(nodes.len())
            .map_err(|_| GraphError::Limit)?;
        reachable.resize(nodes.len(), false);
        for sink in &group.sinks {
            register_edges(
                &sink.inputs,
                nodes.len(),
                &mut nodes,
                &mut total_edges,
                limits,
            )?;
            for input in &sink.inputs {
                if let Some(index) = earlier(input, nodes.len())? {
                    reachable[index] = true;
                }
            }
        }
        // All references point backwards, so a single reverse pass propagates
        // reachability through every terminal dependency, including fan-in.
        for index in (0..nodes.len()).rev() {
            if reachable[index] {
                for input in &group.nodes[index].inputs {
                    if let Some(parent) = earlier(input, index)? {
                        reachable[parent] = true;
                    }
                }
            }
        }
        if reachable.contains(&false) {
            return Err(GraphError::UnreachableNode);
        }
        groups.push(StructuralGroup {
            nodes,
            edges: total_edges - edge_start,
        });
    }
    Ok(StructuralPlan {
        groups,
        nodes: total_nodes,
        edges: total_edges,
        max_rows: total_rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleNodeV1, RuleSinkV1,
        encode_rule_plan_v1,
    };

    fn limits() -> RulePlanLimitsV1 {
        RulePlanLimitsV1 {
            groups: 2,
            nodes: 8,
            edges: 20,
            chain: 4,
            fanout: 8,
            rows: 8,
            calls: 32,
            input_bytes: 4096,
            request_bytes: 4096,
            output_bytes: 4096,
            fuel: 4096,
            work: 4096,
            live_bytes: 4096,
            original_events: 8,
        }
    }

    fn descriptor() -> RuleDescriptorRefV1 {
        RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [0; 32],
        }
    }

    fn node(id: &str, inputs: Vec<RuleInputRefV1>) -> RuleNodeV1 {
        RuleNodeV1 {
            node_id: id.into(),
            system_id: "s".into(),
            instance_id: id.into(),
            module_id: id.into(),
            module_version: "1".into(),
            module_manifest_hash: [1; 32],
            wasm_hash: [2; 32],
            interface_version: "wasm-1".into(),
            metering_schedule_hash: [3; 32],
            schema: descriptor(),
            inputs,
            batch_limits: RuleBatchLimitsV1 {
                rows: 4,
                input_bytes: 128,
                request_bytes: 256,
                output_bytes: 128,
                batches: 4,
            },
        }
    }

    fn ref_node(node: u64) -> RuleInputRefV1 {
        RuleInputRefV1::EarlierNode { node, column: 0 }
    }

    fn fixture() -> RulePlanV1 {
        RulePlanV1 {
            limits: limits(),
            groups: vec![RuleGroupV1 {
                group_id: "g".into(),
                source: descriptor(),
                max_rows: 4,
                nodes: vec![
                    node("a", vec![RuleInputRefV1::Source(0)]),
                    node("b", vec![RuleInputRefV1::Source(1)]),
                    node("c", vec![ref_node(0), ref_node(1)]),
                    node("d", vec![ref_node(0), ref_node(2)]),
                ],
                sinks: vec![RuleSinkV1 {
                    adapter: descriptor(),
                    inputs: vec![ref_node(0), ref_node(2), ref_node(3)],
                }],
            }],
        }
    }

    fn compile(plan: &RulePlanV1) -> Result<StructuralPlan, GraphError> {
        let bounds = RuleWireBoundsV1 {
            max_bytes: 16384,
            max_items: 16384,
        };
        let wire = encode_rule_plan_v1(plan, bounds).unwrap();
        compile_structure(&wire, bounds, &limits())
    }

    #[test]
    fn four_node_dag_counts_terminal_edges_and_reuse() {
        let graph = compile(&fixture()).unwrap();
        assert_eq!(graph.nodes, 4);
        assert_eq!(graph.edges, 9);
        assert_eq!(graph.max_rows, 4);
        assert_eq!(
            graph.groups[0].nodes,
            vec![
                StructuralNode {
                    depth: 1,
                    consumers: 3
                },
                StructuralNode {
                    depth: 1,
                    consumers: 1
                },
                StructuralNode {
                    depth: 2,
                    consumers: 2
                },
                StructuralNode {
                    depth: 3,
                    consumers: 1
                },
            ]
        );
    }

    #[test]
    fn rejects_forward_reference_duplicates_and_dead_nodes() {
        let mut plan = fixture();
        plan.groups[0].nodes[0].inputs = vec![ref_node(1)];
        assert_eq!(compile(&plan), Err(GraphError::MissingOrForwardReference));
        let mut plan = fixture();
        plan.groups[0].nodes[1].node_id = "a".into();
        assert_eq!(compile(&plan), Err(GraphError::DuplicateId));
        let mut plan = fixture();
        plan.groups[0].sinks[0].inputs = vec![ref_node(2)];
        assert_eq!(compile(&plan), Err(GraphError::UnreachableNode));
    }

    #[test]
    fn rejects_limits_including_terminal_fanout_and_total_rows() {
        for (field, value) in [("edges", 8), ("chain", 2), ("fanout", 2), ("rows", 3)] {
            let mut plan = fixture();
            match field {
                "edges" => plan.limits.edges = value,
                "chain" => plan.limits.chain = value,
                "fanout" => plan.limits.fanout = value,
                _ => plan.limits.rows = value,
            }
            assert_eq!(compile(&plan), Err(GraphError::Limit));
        }
        let mut plan = fixture();
        plan.limits.fuel = limits().fuel + 1;
        assert_eq!(compile(&plan), Err(GraphError::Limit));
    }
}
