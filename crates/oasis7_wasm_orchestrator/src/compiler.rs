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
    check_original(plan, bytes, wire_bounds)?;
    validate_candidate(plan, host_limits, host_usage, contracts)
}

fn check_original(
    plan: &RulePlanV1,
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
) -> Result<(), CompileError> {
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
    Ok(())
}

/// Holds the host's storage lease until after the candidate is dropped.
/// Only the host decides whether to grant a lease.
pub struct ReservedBorrowedCandidate<'a, R> {
    // Fields drop in declaration order.
    candidate: BorrowedCandidate<'a>,
    _lease: R,
}

impl<'a, R> ReservedBorrowedCandidate<'a, R> {
    pub fn candidate(&self) -> &BorrowedCandidate<'a> {
        &self.candidate
    }
}

/// Check the canonical body and table lengths before requesting the vector
/// payload bytes retained by a successful borrowed compilation. The host
/// must supply an actual reservation released by dropping the returned lease.
/// Full validation follows reservation and may still reject the candidate.
///
/// Account separately for the plan, contracts, temporary validation storage,
/// allocator overhead, stack, and work. This does not authorize execution.
pub fn compile_reserved_borrowed_candidate<'a, R>(
    plan: &'a RulePlanV1,
    bytes: &[u8],
    wire_bounds: RuleWireBoundsV1,
    host_limits: &RulePlanLimitsV1,
    host_usage: LogicalUsage,
    contracts: CompileContracts<'_>,
    reserve: impl FnOnce(usize) -> Result<R, PortError>,
) -> Result<ReservedBorrowedCandidate<'a, R>, CompileError> {
    check_original(plan, bytes, wire_bounds)?;
    let requested = retained_storage(plan, host_limits, &contracts)?;
    let lease = reserve(requested).map_err(CompileError::Resources)?;
    let candidate = validate_candidate(plan, host_limits, host_usage, contracts)?;
    Ok(ReservedBorrowedCandidate {
        candidate,
        _lease: lease,
    })
}

#[derive(Default)]
struct StorageShape {
    groups: usize,
    nodes: usize,
    columns: usize,
    positions: usize,
}

impl StorageShape {
    // Mirror compile_decoded, validate_columns_decoded and build_schedule.
    // Each source/output owns a count and a position list, even if unused.
    fn bytes(&self) -> Option<usize> {
        use crate::{GroupReferenceCounts, StructuralGroup, StructuralNode};
        const GROUP: usize = size_of::<StructuralGroup>()
            + size_of::<GroupReferenceCounts>()
            + size_of::<ConsumerSchedule>();
        const NODE: usize =
            size_of::<StructuralNode>() + size_of::<Vec<u64>>() + size_of::<Vec<Vec<u64>>>();
        const COLUMN: usize = size_of::<u64>() + size_of::<Vec<u64>>();
        self.groups
            .checked_mul(GROUP)?
            .checked_add(self.nodes.checked_mul(NODE)?)?
            .checked_add(self.columns.checked_mul(COLUMN)?)?
            .checked_add(self.positions.checked_mul(size_of::<u64>())?)
    }

    fn inputs(&mut self, actual: usize, resolved: usize) -> Result<(), CompileError> {
        if actual != resolved {
            return Err(CompileError::Columns(ColumnError::DescriptorMismatch));
        }
        self.positions = self
            .positions
            .checked_add(actual)
            .ok_or(CompileError::Columns(ColumnError::Limit))?;
        Ok(())
    }
}

fn retained_storage(
    plan: &RulePlanV1,
    host: &RulePlanLimitsV1,
    contracts: &CompileContracts<'_>,
) -> Result<usize, CompileError> {
    const MISMATCH: CompileError = CompileError::Columns(ColumnError::DescriptorMismatch);
    const LIMIT: CompileError = CompileError::Columns(ColumnError::Limit);
    let mut shape = StorageShape {
        groups: plan.groups.len(),
        ..Default::default()
    };
    if shape.groups != contracts.columns.len() {
        return Err(MISMATCH);
    }
    if shape.groups as u64 > plan.limits.groups.min(host.groups) {
        return Err(CompileError::Graph(GraphError::Limit));
    }
    for (group, resolved) in plan.groups.iter().zip(contracts.columns) {
        if group.nodes.len() != resolved.nodes.len() || group.sinks.len() != resolved.sinks.len() {
            return Err(MISMATCH);
        }
        shape.nodes = shape.nodes.checked_add(group.nodes.len()).ok_or(LIMIT)?;
        if shape.nodes as u64 > plan.limits.nodes.min(host.nodes) {
            return Err(CompileError::Graph(GraphError::Limit));
        }
        shape.columns = shape
            .columns
            .checked_add(resolved.source_columns.len())
            .ok_or(LIMIT)?;
        for (node, schema) in group.nodes.iter().zip(resolved.nodes) {
            shape.inputs(node.inputs.len(), schema.inputs.len())?;
            shape.columns = shape
                .columns
                .checked_add(schema.outputs.len())
                .ok_or(LIMIT)?;
        }
        for (sink, schema) in group.sinks.iter().zip(resolved.sinks) {
            shape.inputs(sink.inputs.len(), schema.inputs.len())?;
        }
        if shape.positions as u64 > plan.limits.edges.min(host.edges) {
            return Err(CompileError::Graph(GraphError::Limit));
        }
        if shape.columns.checked_add(shape.positions).ok_or(LIMIT)? > contracts.max_columns {
            return Err(LIMIT);
        }
    }
    shape.bytes().ok_or(LIMIT)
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
        check_storage_lease(&plan, &wire, bounds, host, contracts, &compiled);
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

    fn check_storage_lease<'a>(
        plan: &RulePlanV1,
        wire: &[u8],
        bounds: RuleWireBoundsV1,
        host: LogicalUsage,
        contracts: impl Fn() -> CompileContracts<'a>,
        compiled: &CompiledCandidate,
    ) {
        use std::rc::Rc;
        // Measure the owned result independently of the preflight formula.
        // This fixture has one source column, one node with one output, and one sink.
        let groups = &compiled.typed().graph.groups;
        let refs = &compiled.typed().references;
        let schedules = compiled.schedules();
        let expected = size_of_val(groups.as_slice())
            + size_of_val(groups[0].nodes.as_slice())
            + size_of_val(refs.as_slice())
            + size_of_val(refs[0].source.as_slice())
            + size_of_val(refs[0].outputs.as_slice())
            + size_of_val(refs[0].outputs[0].as_slice())
            + size_of_val(schedules)
            + size_of::<Vec<Vec<u64>>>()
            + 2 * size_of::<Vec<u64>>()
            + size_of_val(schedules[0].source(0).unwrap())
            + size_of_val(schedules[0].output(0, 0).unwrap());
        let token = Rc::new(());
        let compile = |bytes: &[u8], input, available| {
            compile_reserved_borrowed_candidate(
                plan,
                bytes,
                bounds,
                &plan.limits,
                host,
                input,
                |n| {
                    assert_eq!(n, expected);
                    if n > available {
                        return Err(PortError::Refused);
                    }
                    Ok(Rc::clone(&token))
                },
            )
        };
        let held = compile(wire, contracts(), expected).unwrap();
        assert_eq!(Rc::strong_count(&token), 2);
        assert_eq!(held.candidate().typed(), compiled.typed());
        assert_eq!(held.candidate().schedules(), compiled.schedules());
        assert_eq!(held.candidate().usage(), host);
        drop(held);
        assert_eq!(Rc::strong_count(&token), 1);
        assert!(matches!(
            compile(wire, contracts(), expected - 1),
            Err(CompileError::Resources(PortError::Refused))
        ));
        let mut invalid = contracts();
        invalid.persistent_live_bytes += 1;
        assert!(matches!(
            compile(wire, invalid, expected),
            Err(CompileError::Resources(PortError::Limit))
        ));
        assert_eq!(Rc::strong_count(&token), 1);
        let reject = |bytes: &[u8], input| {
            compile_reserved_borrowed_candidate(
                plan,
                bytes,
                bounds,
                &plan.limits,
                host,
                input,
                |_| -> Result<(), PortError> { panic!("reserved before preflight") },
            )
            .err()
            .unwrap()
        };
        assert_eq!(reject(&wire[1..], contracts()), CompileError::Wire);
        let mut invalid = contracts();
        invalid.columns = &[];
        assert_eq!(
            reject(wire, invalid),
            CompileError::Columns(ColumnError::DescriptorMismatch)
        );
        let mut invalid = contracts();
        invalid.max_columns -= 1;
        assert_eq!(
            reject(wire, invalid),
            CompileError::Columns(ColumnError::Limit)
        );
    }

    #[test]
    fn reserved_candidate_counts_unused_columns_and_repeated_positions() {
        let mut shape = StorageShape {
            columns: 1,
            ..Default::default()
        };
        let first = shape.bytes().unwrap();
        shape.columns += 1;
        assert_eq!(
            shape.bytes().unwrap() - first,
            size_of::<u64>() + size_of::<Vec<u64>>()
        );
        let before = shape.bytes().unwrap();
        shape.inputs(3, 3).unwrap();
        assert_eq!(shape.bytes().unwrap() - before, 3 * size_of::<u64>());
        assert_eq!(
            shape.inputs(2, 1),
            Err(CompileError::Columns(ColumnError::DescriptorMismatch))
        );
        shape.positions = usize::MAX / size_of::<u64>();
        assert_eq!(shape.bytes(), None);
        shape.positions += 1;
        assert_eq!(shape.bytes(), None);
        assert_eq!(
            shape.inputs(usize::MAX, usize::MAX),
            Err(CompileError::Columns(ColumnError::Limit))
        );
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
