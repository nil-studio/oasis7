//! #11603: the orchestrator can compile a dependent, ordered pair of groups.
//! Compilability must never be confused with authorization by a live phase.
use super::{RuleStagePolicy, resolve_rule_stage_plan, sample_batch_limits, sample_limits};
use oasis7_wasm_abi::rule_plan::{
    RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1, RulePlanV1, RuleSinkV1,
    RuleWireBoundsV1, encode_rule_plan_v1,
};
use oasis7_wasm_orchestrator::{
    ColumnContract, ColumnError, CompileContracts, CompileError, CompiledCandidate, GraphError,
    GroupColumns, GroupResourceBound, InputContract, LogicalUsage, NodeColumns, NodeResourceBound,
    OrderedWrite, PortError, RequiredSettlement, ResolvedSettlement, SettlementError,
    SettlementGroup, SettlementLimits, SinkColumns, compile_candidate,
};

#[derive(Clone, Copy)]
enum Case {
    Ordered,
    SwapGroups,
    NoPermission,
    ReversePermission,
    StaleRead,
    Cycle,
    Misdirected,
    UnitMismatch,
    OneCallShort,
}

fn compile(case: Case) -> Result<CompiledCandidate, CompileError> {
    let cap = if matches!(case, Case::OneCallShort) {
        2
    } else {
        3
    };
    compile_with_limits(case, 1, cap, None)
}

fn compile_with_limits(
    case: Case,
    batches: u64,
    instance_call_limit: u64,
    budgets: Option<(LogicalUsage, LogicalUsage)>,
) -> Result<CompiledCandidate, CompileError> {
    use RuleInputRefV1::{EarlierNode, Source};
    let desc = |id: &str| RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [1; 32],
    };
    let source = desc("input");
    let schema = desc("compute");
    let sink = desc("publish");
    let node = |id: &str, input: RuleInputRefV1| RuleNodeV1 {
        node_id: id.into(),
        system_id: "fixture".into(),
        instance_id: "shared".into(),
        module_id: "test.compute".into(),
        module_version: "1".into(),
        module_manifest_hash: [2; 32],
        wasm_hash: [3; 32],
        interface_version: "wasm-1".into(),
        metering_schedule_hash: [4; 32],
        schema: schema.clone(),
        inputs: vec![input],
        batch_limits: sample_batch_limits(),
    };
    let output = |node| EarlierNode { node, column: 0 };
    let group = |id: &str, nodes: Vec<RuleNodeV1>, last| RuleGroupV1 {
        group_id: id.into(),
        source: source.clone(),
        max_rows: 32,
        nodes,
        sinks: vec![RuleSinkV1 {
            adapter: sink.clone(),
            inputs: vec![output(last)],
        }],
    };
    let mut groups = vec![
        group("first", vec![node("a", Source(0)), node("b", output(0))], 1),
        group("second", vec![node("c", Source(0))], 0),
    ];
    match case {
        Case::Cycle => groups[0].nodes[0].inputs[0] = output(1),
        Case::Misdirected => groups[0].sinks[0].inputs.push(output(0)),
        Case::SwapGroups => groups.swap(0, 1),
        _ => {}
    }
    let mut limits = sample_limits();
    limits.nodes = 3;
    limits.chain = 2;
    limits.fanout = 2;
    if let Some((declared, _)) = budgets {
        limits.calls = declared.calls;
        limits.input_bytes = declared.input_bytes;
        limits.request_bytes = declared.request_bytes;
        limits.output_bytes = declared.output_bytes;
        limits.fuel = declared.fuel;
        limits.work = declared.work;
        limits.original_events = declared.original_events;
        limits.live_bytes = declared.live_bytes;
    }
    let plan = RulePlanV1 {
        limits: limits.clone(),
        groups,
    };
    let bounds = RuleWireBoundsV1 {
        max_bytes: 8192,
        max_items: 4096,
    };
    let wire = encode_rule_plan_v1(&plan, bounds).unwrap();

    // Resolve independently from the submitted graph, including the producer
    // of each column and the read point following the first settlement.
    let col = ColumnContract {
        semantic: "balance",
        unit: "units",
        min: 0,
        max: 100,
    };
    let src = Source(0);
    let a = output(0);
    let b = output(1);
    let columns = [col];
    let initial = [InputContract {
        column: col,
        permitted: &src,
    }];
    let following = [InputContract {
        column: if matches!(case, Case::UnitMismatch) {
            ColumnContract {
                unit: "other",
                ..col
            }
        } else {
            col
        },
        permitted: &a,
    }];
    let last = [InputContract {
        column: col,
        permitted: &b,
    }];
    let first_nodes = [
        NodeColumns {
            node_id: "a",
            descriptor: &schema,
            inputs: &initial,
            outputs: &columns,
        },
        NodeColumns {
            node_id: "b",
            descriptor: &schema,
            inputs: &following,
            outputs: &columns,
        },
    ];
    let second_nodes = [NodeColumns {
        node_id: "c",
        descriptor: &schema,
        inputs: &initial,
        outputs: &columns,
    }];
    let first_sinks = [SinkColumns {
        descriptor: &sink,
        inputs: &last,
    }];
    let second_sinks = [SinkColumns {
        descriptor: &sink,
        inputs: &following,
    }];
    let layouts = [
        GroupColumns {
            group_id: "first",
            source: &source,
            source_columns: &columns,
            nodes: &first_nodes,
            sinks: &first_sinks,
        },
        GroupColumns {
            group_id: "second",
            source: &source,
            source_columns: &columns,
            nodes: &second_nodes,
            sinks: &second_sinks,
        },
    ];
    let required = [
        RequiredSettlement {
            id: "apply",
            group_id: "first",
            read_point: "entry",
        },
        RequiredSettlement {
            id: "settle",
            group_id: "second",
            read_point: "after_apply",
        },
    ];
    let first = [ResolvedSettlement {
        adapter: &sink,
        id: "apply",
        read_point: "entry",
        writes: &["balance"],
        must_be_unmodified: &[],
    }];
    let second = [ResolvedSettlement {
        adapter: &sink,
        id: "settle",
        read_point: "after_apply",
        writes: &["balance"],
        must_be_unmodified: if matches!(case, Case::StaleRead) {
            &["balance"]
        } else {
            &[]
        },
    }];
    let settlements = [
        SettlementGroup {
            group_id: "first",
            terminals: &first,
        },
        SettlementGroup {
            group_id: "second",
            terminals: &second,
        },
    ];
    let (earlier, later) = if matches!(case, Case::ReversePermission) {
        ("settle", "apply")
    } else {
        ("apply", "settle")
    };
    let writes = [OrderedWrite {
        earlier,
        later,
        atom: "balance",
    }];
    let resource = |node_id: &'static str| NodeResourceBound {
        node_id,
        instance_id: "shared",
        batches,
        input_per_call: 10,
        request_per_call: 128,
        output_per_call: 10,
        fuel_per_call: 50,
        work_per_call: 20,
        instance_call_limit,
    };
    let first_cost = [resource("a"), resource("b")];
    let second_cost = [resource("c")];
    let resources = [
        GroupResourceBound {
            group_id: "first",
            nodes: &first_cost,
            other_work: 2,
            original_events: 1,
            live_bytes: 60,
        },
        GroupResourceBound {
            group_id: "second",
            nodes: &second_cost,
            other_work: 3,
            original_events: 1,
            live_bytes: 40,
        },
    ];
    let host = LogicalUsage {
        calls: limits.calls,
        input_bytes: limits.input_bytes,
        request_bytes: limits.request_bytes,
        output_bytes: limits.output_bytes,
        fuel: limits.fuel,
        work: limits.work,
        original_events: limits.original_events,
        live_bytes: limits.live_bytes,
    };
    compile_candidate(
        &wire,
        bounds,
        &limits,
        budgets.map_or(host, |(_, ceiling)| ceiling),
        CompileContracts {
            columns: &layouts,
            max_columns: 16,
            required: &required,
            settlements: &settlements,
            ordered_writes: if matches!(case, Case::NoPermission) {
                &[]
            } else {
                &writes
            },
            settlement_limits: SettlementLimits {
                terminals: 2,
                scope_atoms: 3,
                ordered_permissions: 1,
                comparisons: 1,
            },
            resources: &resources,
            persistent_live_bytes: 12,
        },
    )
}

#[test]
fn ordered_candidate_accounts_for_shared_calls_and_peak_without_live_authority() {
    let result = compile(Case::Ordered).unwrap();
    let usage = result.usage();
    assert_eq!(
        (
            usage.calls,
            usage.fuel,
            usage.work,
            usage.original_events,
            usage.live_bytes
        ),
        (3, 150, 65, 2, 72)
    );
    assert_eq!(result.typed().graph.groups[0].nodes[1].depth, 2);
    assert_eq!(result.schedules().len(), 2);
    for policy in [
        RuleStagePolicy::PreFifoFactoryWearOnly,
        RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit,
    ] {
        assert!(resolve_rule_stage_plan(result.plan(), policy).is_err());
    }
    assert_eq!(
        compile(Case::OneCallShort).unwrap_err(),
        CompileError::Resources(PortError::Limit)
    );
}

#[test]
fn ordered_candidate_rejects_changed_graph_and_read_or_write_contracts() {
    use CompileError::{Columns, Graph, Settlements};
    for (case, expected) in [
        (Case::Cycle, Graph(GraphError::MissingOrForwardReference)),
        (Case::SwapGroups, Columns(ColumnError::DescriptorMismatch)),
        (Case::Misdirected, Columns(ColumnError::DescriptorMismatch)),
        (Case::UnitMismatch, Columns(ColumnError::Incompatible)),
        (
            Case::NoPermission,
            Settlements(SettlementError::WriteConflict),
        ),
        (
            Case::ReversePermission,
            Settlements(SettlementError::WriteConflict),
        ),
        (Case::StaleRead, Settlements(SettlementError::ReadPoint)),
    ] {
        assert_eq!(compile(case).unwrap_err(), expected);
    }
}

#[test]
fn ordered_candidate_enforces_declared_and_host_budgets_across_batches() {
    // Each batch charges all three nodes. Group work, events and the
    // persistent allocation plus the larger group peak are not per-call.
    for (batches, calls, work) in [(1, 3, 65), (2, 6, 125)] {
        let exact = LogicalUsage {
            calls,
            input_bytes: 10 * calls,
            request_bytes: 128 * calls,
            output_bytes: 10 * calls,
            fuel: 50 * calls,
            work,
            original_events: 2,
            live_bytes: 72,
        };
        let check = |declared, host, cap| {
            compile_with_limits(Case::Ordered, batches, cap, Some((declared, host)))
        };
        let accepted = check(exact, exact, calls).unwrap();
        assert_eq!(accepted.usage(), exact);
        for policy in [
            RuleStagePolicy::PreFifoFactoryWearOnly,
            RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit,
        ] {
            assert!(resolve_rule_stage_plan(accepted.plan(), policy).is_err());
        }
        let limit = CompileError::Resources(PortError::Limit);
        assert_eq!(check(exact, exact, calls - 1).unwrap_err(), limit);
        let mut short = [exact; 8];
        short[0].calls -= 1;
        short[1].input_bytes -= 1;
        short[2].request_bytes -= 1;
        short[3].output_bytes -= 1;
        short[4].fuel -= 1;
        short[5].work -= 1;
        short[6].original_events -= 1;
        short[7].live_bytes -= 1;
        for reduced in short {
            assert_eq!(check(exact, reduced, calls).unwrap_err(), limit);
            assert_eq!(check(reduced, exact, calls).unwrap_err(), limit);
        }
    }
}
