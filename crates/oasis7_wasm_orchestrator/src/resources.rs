//! Conservative resource arithmetic for a resolved RulePlan.
//! The host must authenticate and independently derive each bound.
//! This helper does not prove a batch envelope or grant execution authority.

use std::collections::BTreeMap;

use crate::{
    LogicalUsage, PortError,
    rule_plan::{RulePlanLimitsV1, RulePlanV1, RuleWireBoundsV1, decode_rule_plan_v1},
};

pub struct NodeResourceBound<'a> {
    pub node_id: &'a str,
    pub instance_id: &'a str,
    /// Maximum batches established from the widest permitted row/ordinal
    /// and complete request/output envelopes, not measured guest results.
    pub batches: u64,
    pub input_per_call: u64,
    pub request_per_call: u64,
    pub output_per_call: u64,
    pub fuel_per_call: u64,
    pub work_per_call: u64,
    pub instance_call_limit: u64,
}

pub struct GroupResourceBound<'a> {
    pub group_id: &'a str,
    pub nodes: &'a [NodeResourceBound<'a>],
    /// All non-call work, including source preparation and terminal/route work.
    pub other_work: u64,
    /// Bound for original events before subscriptions.
    pub original_events: u64,
    /// Simultaneous source, columns, terminal, scratch and invocation charges
    /// under the fixed serial reference order.
    pub live_bytes: u64,
}

fn add(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_add(b).ok_or(PortError::Limit)
}

fn mul(a: u64, b: u64) -> Result<u64, PortError> {
    a.checked_mul(b).ok_or(PortError::Limit)
}

fn accumulate(total: &mut u64, count: u64, per: u64) -> Result<(), PortError> {
    *total = add(*total, mul(count, per)?)?;
    Ok(())
}

fn usage_limit(limits: &RulePlanLimitsV1) -> LogicalUsage {
    LogicalUsage {
        calls: limits.calls,
        fuel: limits.fuel,
        work: limits.work,
        input_bytes: limits.input_bytes,
        request_bytes: limits.request_bytes,
        output_bytes: limits.output_bytes,
        live_bytes: limits.live_bytes,
        original_events: limits.original_events,
    }
}

/// Check cumulative call/fuel/byte/work/event bounds, per-instance call rate
/// across groups, and simultaneous live memory. The caller must include the
/// live transaction that survives group boundaries in persistent_live_bytes.
/// The result is arithmetic only; no authority is inferred from this summary.
pub fn bound_plan_resources(
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host: LogicalUsage,
    resolved: &[GroupResourceBound<'_>],
    persistent_live_bytes: u64,
) -> Result<LogicalUsage, PortError> {
    let plan = decode_rule_plan_v1(bytes, wire_bounds).map_err(|_| PortError::InvalidData)?;
    bound_decoded(&plan, host, resolved, persistent_live_bytes)
}

pub(crate) fn bound_decoded(
    plan: &RulePlanV1,
    host: LogicalUsage,
    resolved: &[GroupResourceBound<'_>],
    persistent_live_bytes: u64,
) -> Result<LogicalUsage, PortError> {
    if plan.groups.len() != resolved.len() {
        return Err(PortError::InvalidData);
    }
    let declared = usage_limit(&plan.limits);
    if !declared.fits(host) {
        return Err(PortError::Limit);
    }
    let mut usage = LogicalUsage {
        live_bytes: persistent_live_bytes,
        ..Default::default()
    };
    let mut instance_calls: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for (group, bound) in plan.groups.iter().zip(resolved) {
        if group.group_id != bound.group_id || group.nodes.len() != bound.nodes.len() {
            return Err(PortError::InvalidData);
        }
        usage.work = add(usage.work, bound.other_work)?;
        usage.original_events = add(usage.original_events, bound.original_events)?;
        usage.live_bytes = usage
            .live_bytes
            .max(add(persistent_live_bytes, bound.live_bytes)?);
        let common_batches = bound.nodes.first().ok_or(PortError::InvalidData)?.batches;
        for (node, resource) in group.nodes.iter().zip(bound.nodes) {
            if node.node_id != resource.node_id || node.instance_id != resource.instance_id {
                return Err(PortError::InvalidData);
            }
            let limits = &node.batch_limits;
            if common_batches == 0
                || resource.batches != common_batches
                || resource.batches > limits.batches
                || resource.batches > group.max_rows
                || mul(resource.batches, limits.rows)? < group.max_rows
                || resource.input_per_call == 0
                || resource.input_per_call > limits.input_bytes
                || resource.request_per_call == 0
                || resource.request_per_call > limits.request_bytes
                || resource.output_per_call == 0
                || resource.output_per_call > limits.output_bytes
                || resource.fuel_per_call == 0
                || resource.work_per_call == 0
                || resource.instance_call_limit == 0
            {
                return Err(PortError::Limit);
            }
            let entry = instance_calls
                .entry(resource.instance_id)
                .or_insert((0, resource.instance_call_limit));
            if entry.1 != resource.instance_call_limit {
                return Err(PortError::InvalidData);
            }
            entry.0 = add(entry.0, resource.batches)?;
            if entry.0 > entry.1 {
                return Err(PortError::Limit);
            }
            usage.calls = add(usage.calls, resource.batches)?;
            accumulate(&mut usage.fuel, resource.batches, resource.fuel_per_call)?;
            accumulate(&mut usage.work, resource.batches, resource.work_per_call)?;
            accumulate(
                &mut usage.input_bytes,
                resource.batches,
                resource.input_per_call,
            )?;
            accumulate(
                &mut usage.request_bytes,
                resource.batches,
                resource.request_per_call,
            )?;
            accumulate(
                &mut usage.output_bytes,
                resource.batches,
                resource.output_per_call,
            )?;
            if !usage.fits(declared) {
                return Err(PortError::Limit);
            }
        }
    }
    if !usage.fits(declared) {
        return Err(PortError::Limit);
    }
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleNodeV1, RuleSinkV1,
    };

    fn plan() -> RulePlanV1 {
        let desc = RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [0; 32],
        };
        let group = |id: &str| RuleGroupV1 {
            group_id: id.into(),
            source: desc.clone(),
            max_rows: 4,
            nodes: vec![RuleNodeV1 {
                node_id: "n".into(),
                system_id: "s".into(),
                instance_id: "i".into(),
                module_id: "m".into(),
                module_version: "1".into(),
                module_manifest_hash: [1; 32],
                wasm_hash: [2; 32],
                interface_version: "wasm-1".into(),
                metering_schedule_hash: [3; 32],
                schema: desc.clone(),
                inputs: vec![],
                batch_limits: RuleBatchLimitsV1 {
                    rows: 2,
                    input_bytes: 10,
                    request_bytes: 20,
                    output_bytes: 10,
                    batches: 2,
                },
            }],
            sinks: vec![RuleSinkV1 {
                adapter: desc.clone(),
                inputs: vec![],
            }],
        };
        RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 2,
                nodes: 2,
                edges: 2,
                chain: 1,
                fanout: 1,
                rows: 8,
                calls: 4,
                input_bytes: 40,
                request_bytes: 80,
                output_bytes: 40,
                fuel: 16,
                work: 20,
                live_bytes: 100,
                original_events: 4,
            },
            groups: vec![group("a"), group("b")],
        }
    }

    fn node(limit: u64) -> NodeResourceBound<'static> {
        NodeResourceBound {
            node_id: "n",
            instance_id: "i",
            batches: 2,
            input_per_call: 10,
            request_per_call: 20,
            output_per_call: 10,
            fuel_per_call: 4,
            work_per_call: 3,
            instance_call_limit: limit,
        }
    }

    #[test]
    fn sums_calls_and_work_across_groups_but_takes_simultaneous_peak() {
        let plan = plan();
        let nodes = [node(4)];
        let groups = [
            GroupResourceBound {
                group_id: "a",
                nodes: &nodes,
                other_work: 4,
                original_events: 2,
                live_bytes: 60,
            },
            GroupResourceBound {
                group_id: "b",
                nodes: &nodes,
                other_work: 4,
                original_events: 2,
                live_bytes: 80,
            },
        ];
        let host = usage_limit(&plan.limits);
        let result = bound_decoded(&plan, host, &groups, 20).unwrap();
        assert_eq!(result, host);
        assert_eq!(
            bound_decoded(&plan, host, &groups, 21),
            Err(PortError::Limit)
        );
        let mut short = plan.clone();
        short.limits.fuel -= 1;
        assert_eq!(
            bound_decoded(&short, host, &groups, 20),
            Err(PortError::Limit)
        );
    }

    #[test]
    fn instance_limit_is_not_refilled_for_each_group() {
        let plan = plan();
        let nodes = [node(3)];
        let groups = [
            GroupResourceBound {
                group_id: "a",
                nodes: &nodes,
                other_work: 4,
                original_events: 2,
                live_bytes: 60,
            },
            GroupResourceBound {
                group_id: "b",
                nodes: &nodes,
                other_work: 4,
                original_events: 2,
                live_bytes: 80,
            },
        ];
        assert_eq!(
            bound_decoded(&plan, usage_limit(&plan.limits), &groups, 20),
            Err(PortError::Limit)
        );
    }
}
