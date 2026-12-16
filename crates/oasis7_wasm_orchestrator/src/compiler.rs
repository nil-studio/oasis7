//! One ordered validation pipeline for original and already decoded plans.
//! A compiled candidate is not an activation decision: the host authenticates
//! all resolved inputs and independently derives resource bounds.

use crate::{
    ColumnError, ConsumerSchedule, GraphError, GroupColumns, GroupResourceBound, LogicalUsage,
    OrderedWrite, PortError, RequiredSettlement, SettlementError, SettlementGroup,
    SettlementLimits, TypedStructure,
    columns::validate_columns_decoded,
    graph::compile_decoded,
    resources::bound_decoded,
    rule_plan::{
        RulePlanLimitsV1, RulePlanV1, RuleWireBoundsV1, decode_rule_plan_v1,
        rule_plan_encoding_matches_v1,
    },
    schedule::build_schedule,
    settlements::validate_decoded,
};

pub struct CompileContracts<'a> {
    pub columns: &'a [GroupColumns<'a>],
    pub max_columns: usize,
    pub required: &'a [RequiredSettlement<'a>],
    pub settlements: &'a [SettlementGroup<'a>],
    pub ordered_writes: &'a [OrderedWrite<'a>],
    pub settlement_limits: SettlementLimits,
    pub resources: &'a [GroupResourceBound<'a>],
    pub persistent_live_bytes: u64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum CompileError {
    Wire,
    Graph(GraphError),
    Columns(ColumnError),
    Settlements(SettlementError),
    Resources(PortError),
}

/// Read-only validated candidate. Keep the original decoded plan and
/// reference counts together so callers cannot accidentally join results
/// from different input plans. Not a proof of authenticated governance.
#[derive(Debug)]
pub struct CompiledCandidate {
    plan: RulePlanV1,
    typed: TypedStructure,
    schedules: Vec<ConsumerSchedule>,
    usage: LogicalUsage,
}

impl CompiledCandidate {
    pub fn plan(&self) -> &RulePlanV1 {
        &self.plan
    }
    pub fn typed(&self) -> &TypedStructure {
        &self.typed
    }
    pub fn schedules(&self) -> &[ConsumerSchedule] {
        &self.schedules
    }
    pub fn usage(&self) -> LogicalUsage {
        self.usage
    }
}

/// Fail in declaration-independent stage order. Return nothing on any
/// invalid contract. No invocation, publication or cache promotion here.
pub fn compile_candidate(
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host_limits: &RulePlanLimitsV1,
    host_usage: LogicalUsage,
    contracts: CompileContracts<'_>,
) -> Result<CompiledCandidate, CompileError> {
    let plan = decode_rule_plan_v1(bytes, wire_bounds).map_err(|_| CompileError::Wire)?;
    let BorrowedCandidate {
        typed,
        schedules,
        usage,
        ..
    } = validate_candidate(&plan, host_limits, host_usage, contracts)?;
    Ok(CompiledCandidate {
        plan,
        typed,
        schedules,
        usage,
    })
}

/// A read-only compilation tied to an immutable plan owned by the caller.
/// The graph and schedules are owned here. Borrowing the plan does not
/// admit those allocations or grant authority to execute it.
#[derive(Debug)]
pub struct BorrowedCandidate<'a> {
    plan: &'a RulePlanV1,
    typed: TypedStructure,
    schedules: Vec<ConsumerSchedule>,
    usage: LogicalUsage,
}

impl BorrowedCandidate<'_> {
    pub fn plan(&self) -> &RulePlanV1 {
        self.plan
    }
    pub fn typed(&self) -> &TypedStructure {
        &self.typed
    }
    pub fn schedules(&self) -> &[ConsumerSchedule] {
        &self.schedules
    }
    pub fn usage(&self) -> LogicalUsage {
        self.usage
    }
}

/// Compare the complete V1 body before validating any contracts. A plan
/// held by a budget owner stays borrowed without a second decode.
/// The caller still authenticates the body and independently resolves the
/// host limits, usage and contract tables.
pub fn compile_borrowed_candidate<'a>(
    plan: &'a RulePlanV1,
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host_limits: &RulePlanLimitsV1,
    host_usage: LogicalUsage,
    contracts: CompileContracts<'_>,
) -> Result<BorrowedCandidate<'a>, CompileError> {
    // A large typed input cannot force a scan past the actual body length,
    // even when the caller supplied a much larger wire ceiling.
    let bounds = RuleWireBoundsV1 {
        max_bytes: wire_bounds.max_bytes.min(bytes.len()),
        ..wire_bounds
    };
    if bytes.len() > bounds.max_bytes
        || !rule_plan_encoding_matches_v1(plan, bytes, bounds).map_err(|_| CompileError::Wire)?
    {
        return Err(CompileError::Wire);
    }
    validate_candidate(plan, host_limits, host_usage, contracts)
}

fn validate_candidate<'a>(
    plan: &'a RulePlanV1,
    host_limits: &RulePlanLimitsV1,
    host_usage: LogicalUsage,
    contracts: CompileContracts<'_>,
) -> Result<BorrowedCandidate<'a>, CompileError> {
    let graph = compile_decoded(plan, host_limits).map_err(CompileError::Graph)?;
    let typed = validate_columns_decoded(plan, graph, contracts.columns, contracts.max_columns)
        .map_err(CompileError::Columns)?;
    validate_decoded(
        plan,
        contracts.required,
        contracts.settlements,
        contracts.ordered_writes,
        contracts.settlement_limits,
    )
    .map_err(CompileError::Settlements)?;
    let usage = bound_decoded(
        plan,
        host_usage,
        contracts.resources,
        contracts.persistent_live_bytes,
    )
    .map_err(CompileError::Resources)?;
    let mut schedules = Vec::new();
    schedules
        .try_reserve_exact(plan.groups.len())
        .map_err(|_| CompileError::Columns(ColumnError::Limit))?;
    for ((group, counts), structure) in plan
        .groups
        .iter()
        .zip(&typed.references)
        .zip(&typed.graph.groups)
    {
        schedules
            .push(build_schedule(group, counts, structure.edges).map_err(CompileError::Columns)?);
    }
    Ok(BorrowedCandidate {
        plan,
        typed,
        schedules,
        usage,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ColumnContract, InputContract, NodeColumns, NodeResourceBound, ResolvedSettlement,
        SinkColumns,
        rule_plan::{
            RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
            RuleSinkV1, encode_rule_plan_v1,
        },
    };

    fn example_plan() -> RulePlanV1 {
        let d = RuleDescriptorRefV1 {
            id: "d".into(),
            version: "1".into(),
            hash: [1; 32],
        };
        let from_source = RuleInputRefV1::Source(0);
        let from_node = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let limits = RulePlanLimitsV1 {
            groups: 1,
            nodes: 1,
            edges: 2,
            chain: 1,
            fanout: 1,
            rows: 1,
            calls: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            fuel: 4,
            work: 5,
            live_bytes: 100,
            original_events: 1,
        };
        RulePlanV1 {
            limits,
            groups: vec![RuleGroupV1 {
                group_id: "g".into(),
                source: d.clone(),
                max_rows: 1,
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
                    schema: d.clone(),
                    inputs: vec![from_source],
                    batch_limits: RuleBatchLimitsV1 {
                        rows: 1,
                        input_bytes: 10,
                        request_bytes: 20,
                        output_bytes: 10,
                        batches: 1,
                    },
                }],
                sinks: vec![RuleSinkV1 {
                    adapter: d,
                    inputs: vec![from_node],
                }],
            }],
        }
    }

    #[test]
    fn one_candidate_requires_all_validation_stages() {
        let plan = example_plan();
        let limits = plan.limits.clone();
        let d = plan.groups[0].source.clone();
        let from_source = RuleInputRefV1::Source(0);
        let from_node = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let bounds = RuleWireBoundsV1 {
            max_bytes: 4096,
            max_items: 4096,
        };
        let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
        let column = ColumnContract {
            semantic: "power",
            unit: "W",
            min: 0,
            max: 10,
        };
        let node_inputs = [InputContract {
            column,
            permitted: &from_source,
        }];
        let sink_inputs = [InputContract {
            column,
            permitted: &from_node,
        }];
        let source_columns = [column];
        let node_columns = [NodeColumns {
            node_id: "n",
            descriptor: &d,
            inputs: &node_inputs,
            outputs: &source_columns,
        }];
        let sink_columns = [SinkColumns {
            descriptor: &d,
            inputs: &sink_inputs,
        }];
        let columns = [GroupColumns {
            group_id: "g",
            source: &d,
            source_columns: &source_columns,
            nodes: &node_columns,
            sinks: &sink_columns,
        }];
        let required = [RequiredSettlement {
            id: "settle",
            group_id: "g",
            read_point: "entry",
        }];
        let terminals = [ResolvedSettlement {
            adapter: &d,
            id: "settle",
            read_point: "entry",
            writes: &["power"],
            must_be_unmodified: &[],
        }];
        let settlements = [SettlementGroup {
            group_id: "g",
            terminals: &terminals,
        }];
        let node_resources = [NodeResourceBound {
            node_id: "n",
            instance_id: "i",
            batches: 1,
            input_per_call: 10,
            request_per_call: 20,
            output_per_call: 10,
            fuel_per_call: 4,
            work_per_call: 3,
            instance_call_limit: 1,
        }];
        let resources = [GroupResourceBound {
            group_id: "g",
            nodes: &node_resources,
            other_work: 2,
            original_events: 1,
            live_bytes: 80,
        }];
        let host = LogicalUsage {
            calls: 1,
            input_bytes: 10,
            request_bytes: 20,
            output_bytes: 10,
            fuel: 4,
            work: 5,
            live_bytes: 100,
            original_events: 1,
        };
        let contracts = || CompileContracts {
            columns: &columns,
            max_columns: 4,
            required: &required,
            settlements: &settlements,
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 1,
                scope_atoms: 1,
                ordered_permissions: 0,
                comparisons: 0,
            },
            resources: &resources,
            persistent_live_bytes: 20,
        };
        let compiled = compile_candidate(&wire, bounds, &limits, host, contracts()).unwrap();
        assert_eq!(compiled.plan(), &plan);
        assert_eq!(compiled.usage(), host);
        assert_eq!(compiled.typed().references[0].outputs, vec![vec![1]]);
        assert_eq!(compiled.schedules()[0].source(0), Some(&[0][..]));
        assert_eq!(compiled.schedules()[0].output(0, 0), Some(&[1][..]));
        let borrowed =
            compile_borrowed_candidate(&plan, &wire, bounds, &limits, host, contracts()).unwrap();
        assert!(std::ptr::eq(borrowed.plan(), &plan));
        assert_eq!(borrowed.typed(), compiled.typed());
        assert_eq!(borrowed.schedules(), compiled.schedules());
        assert_eq!(borrowed.usage(), compiled.usage());
        for borrow in [false, true] {
            let reject = |invalid| {
                if borrow {
                    compile_borrowed_candidate(&plan, &wire, bounds, &limits, host, invalid)
                        .unwrap_err()
                } else {
                    compile_candidate(&wire, bounds, &limits, host, invalid).unwrap_err()
                }
            };
            let mut invalid = contracts();
            invalid.max_columns = 3;
            assert_eq!(reject(invalid), CompileError::Columns(ColumnError::Limit));
            let mut invalid = contracts();
            invalid.required = &[];
            assert_eq!(
                reject(invalid),
                CompileError::Settlements(SettlementError::Coverage)
            );
            let mut invalid = contracts();
            invalid.persistent_live_bytes = 21;
            assert_eq!(reject(invalid), CompileError::Resources(PortError::Limit));
        }
    }

    #[test]
    fn borrowed_candidate_checks_original_before_graph_or_contracts() {
        let mut plan = example_plan();
        let wire = encode_rule_plan_v1(
            &plan,
            RuleWireBoundsV1 {
                max_bytes: 4096,
                max_items: 4096,
            },
        )
        .unwrap();
        let exact = RuleWireBoundsV1 {
            max_bytes: wire.len(),
            max_items: 62,
        };
        let mut limits = plan.limits.clone();
        limits.nodes = 0;
        let contracts = || CompileContracts {
            columns: &[],
            max_columns: 0,
            required: &[],
            settlements: &[],
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 0,
                scope_atoms: 0,
                ordered_permissions: 0,
                comparisons: 0,
            },
            resources: &[],
            persistent_live_bytes: 0,
        };
        let error = |value: &RulePlanV1, body: &[u8], bounds| {
            compile_borrowed_candidate(
                value,
                body,
                bounds,
                &limits,
                LogicalUsage::default(),
                contracts(),
            )
            .unwrap_err()
        };
        assert_eq!(
            error(&plan, &wire, exact),
            CompileError::Graph(GraphError::Limit)
        );
        let mut longer = wire.clone();
        longer.push(0);
        let mut short_bytes = exact;
        short_bytes.max_bytes -= 1;
        let mut short_items = exact;
        short_items.max_items -= 1;
        let mut room_for_suffix = exact;
        room_for_suffix.max_bytes += 1;
        for (body, cap) in [
            (&wire[..], short_bytes),
            (&wire[..], short_items),
            (&wire[..wire.len() - 1], exact),
            (&longer[..], room_for_suffix),
        ] {
            assert_eq!(error(&plan, body, cap), CompileError::Wire);
        }
        plan.groups[0].nodes[0].wasm_hash[31] ^= 1;
        assert_eq!(error(&plan, &wire, exact), CompileError::Wire);
        plan.groups[0].nodes[0].wasm_hash[31] ^= 1;
        plan.groups[0].sinks.clear();
        assert_eq!(error(&plan, &wire, exact), CompileError::Wire);
    }
}
