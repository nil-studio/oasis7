use super::*;

#[derive(Default)]
struct CandidateSource {
    power_staged: Option<Vec<Vec<u64>>>,
}

#[derive(Default)]
struct CandidateSink {
    power_staged: Option<Vec<Vec<u64>>>,
    audit_staged: Option<Vec<Vec<u64>>>,
}

impl SourcePort for CandidateSource {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        descriptor: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(binding, &BINDING);
        match descriptor.id.as_str() {
            "power.source" => FrozenRows::try_new(
                2,
                vec![vec![10, 8], vec![3, 5], vec![6, 2], vec![5, 4]],
                max_rows,
                max_columns,
            ),
            "audit.source" => {
                // Group 1 reads directly from Group 0's privately staged candidate rows!
                let cols = self.power_staged.clone().ok_or(PortError::Refused)?;
                FrozenRows::try_new(2, cols, max_rows, max_columns)
            }
            other => panic!("unexpected source {other}"),
        }
    }
}

impl SinkPort for CandidateSink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding, &BINDING);
        let cols: Vec<Vec<u64>> = (0..rows.column_count())
            .map(|c| rows.column(c).unwrap().to_vec())
            .collect();
        match sink.id.as_str() {
            "power.sink" => self.power_staged = Some(cols),
            "audit.sink" => self.audit_staged = Some(cols),
            other => panic!("unexpected sink {other}"),
        }
        Ok(())
    }
}

struct TwoGroupHost<'a> {
    specs: [Vec<ColumnSpec<'a>>; 2],
    sites: [Vec<SerialCallSite<'a>>; 2],
    wnodes: [Vec<WireNode<'a>>; 2],
    terminals_0: Vec<TerminalSpec<'a>>,
    terminals_1: Vec<TerminalSpec<'a>>,
    source: CandidateSource,
    sink: CandidateSink,
    runner: SimRunner,
    group1_binding: ExecutionBinding,
}

impl<'a> ParallelPlanHost<DualLedger> for TwoGroupHost<'a> {
    type Runner = SimRunner;

    fn enter<'b>(
        &'b mut self,
        index: usize,
        group: &'b RuleGroupV1,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'b>, ParallelStage<'b, Self::Runner>), PortError> {
        if index == 1 {
            self.source.power_staged = self.sink.power_staged.clone();
        }
        let mut inputs = group_inputs(
            &self.wnodes[index],
            &self.specs[index],
            group.max_rows as usize,
            2048,
        );
        inputs.preparation.columns = if index == 0 { 4 } else { 3 };
        let (binding, terminals, max_columns) = if index == 0 {
            (BINDING, &self.terminals_0[..], 3)
        } else {
            (self.group1_binding, &self.terminals_1[..], 2)
        };
        let stage = ParallelStage {
            binding,
            sites: &self.sites[index],
            source: &mut self.source,
            parallel: ParallelLimits { max_in_flight: 4 },
            runner: &mut self.runner,
            terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 1,
                max_columns,
                live_bytes: 512,
            },
            sink: &mut self.sink,
        };
        Ok((inputs, stage))
    }
}

const AUDIT_WIDTHS: [[ColumnWidth; 2]; 2] = [
    [ColumnWidth::Source(0), ColumnWidth::Source(1)],
    [ColumnWidth::Source(1), ColumnWidth::Source(2)],
];

#[test]
fn stage_parallel_plan_chains_groups_through_candidate_and_rejects_binding_or_group2_failure() {
    let desc = |id: &str| RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [4; 32],
    };
    let p_src = desc("power.source");
    let p_node = desc("power.node");
    let p_sink = desc("power.sink");
    let a_src = desc("audit.source");
    let a_node = desc("audit.node");
    let a_sink = desc("audit.sink");
    let batch_limits = RuleBatchLimitsV1 {
        rows: 1,
        input_bytes: 2048,
        request_bytes: 4096,
        output_bytes: 2048,
        batches: 2,
    };
    let s = RuleInputRefV1::Source;
    let n = |node| RuleInputRefV1::EarlierNode { node, column: 0 };
    let mk_node =
        |sys: &str, schema: &RuleDescriptorRefV1, id: &str, inputs: Vec<RuleInputRefV1>| {
            RuleNodeV1 {
                node_id: id.into(),
                system_id: sys.into(),
                instance_id: format!("inst.{sys}.{id}"),
                module_id: format!("mod.{sys}.{id}"),
                module_version: "1.0.0".into(),
                module_manifest_hash: [5; 32],
                wasm_hash: [6; 32],
                interface_version: "wasm-1".into(),
                metering_schedule_hash: [7; 32],
                schema: schema.clone(),
                inputs,
                batch_limits: batch_limits.clone(),
            }
        };
    let limits = RulePlanLimitsV1 {
        groups: 2,
        nodes: 8,
        edges: 24,
        chain: 8,
        fanout: 8,
        rows: 8,
        calls: 32,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        fuel: 10_000,
        work: 10_000,
        live_bytes: 65_536,
        original_events: 16,
    };
    let plan = RulePlanV1 {
        limits: limits.clone(),
        groups: vec![
            RuleGroupV1 {
                group_id: "power".into(),
                source: p_src.clone(),
                max_rows: 2,
                nodes: vec![
                    mk_node("power", &p_node, "a", vec![s(0), s(1)]),
                    mk_node("power", &p_node, "b", vec![s(2), s(3)]),
                    mk_node("power", &p_node, "c", vec![n(0), n(1)]),
                    mk_node("power", &p_node, "d", vec![n(0), n(2)]),
                ],
                sinks: vec![RuleSinkV1 {
                    adapter: p_sink.clone(),
                    inputs: vec![n(0), n(2), n(3)],
                }],
            },
            RuleGroupV1 {
                group_id: "audit".into(),
                source: a_src.clone(),
                max_rows: 2,
                nodes: vec![
                    mk_node("audit", &a_node, "a", vec![s(0), s(1)]),
                    mk_node("audit", &a_node, "b", vec![s(1), s(2)]),
                ],
                sinks: vec![RuleSinkV1 {
                    adapter: a_sink.clone(),
                    inputs: vec![n(0), n(1)],
                }],
            },
        ],
    };
    let bounds = RuleWireBoundsV1 {
        max_bytes: 16_384,
        max_items: 16_384,
    };
    let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
    let col = crate::ColumnContract {
        semantic: "mw",
        unit: "MW",
        min: 0,
        max: 10,
    };
    let (s0, s1, s2, s3) = (s(0), s(1), s(2), s(3));
    let (n0, n1, n2, n3) = (n(0), n(1), n(2), n(3));
    let ic = |permitted| InputContract {
        column: col,
        permitted,
    };
    let in_s01 = [ic(&s0), ic(&s1)];
    let in_s23 = [ic(&s2), ic(&s3)];
    let in_s12 = [ic(&s1), ic(&s2)];
    let in_n01 = [ic(&n0), ic(&n1)];
    let in_n02 = [ic(&n0), ic(&n2)];
    let p_sink_in = [ic(&n0), ic(&n2), ic(&n3)];
    let a_sink_in = [ic(&n0), ic(&n1)];
    let out_cols = [col];
    let nc = |node_id, descriptor, inputs| NodeColumns {
        node_id,
        descriptor,
        inputs,
        outputs: &out_cols,
    };
    let g0_nodes = [
        nc("a", &p_node, &in_s01),
        nc("b", &p_node, &in_s23),
        nc("c", &p_node, &in_n01),
        nc("d", &p_node, &in_n02),
    ];
    let g1_nodes = [nc("a", &a_node, &in_s01), nc("b", &a_node, &in_s12)];
    let p_sink_cols = [SinkColumns {
        descriptor: &p_sink,
        inputs: &p_sink_in,
    }];
    let a_sink_cols = [SinkColumns {
        descriptor: &a_sink,
        inputs: &a_sink_in,
    }];
    let src4 = [col, col, col, col];
    let src3 = [col, col, col];
    let group_cols = [
        GroupColumns {
            group_id: "power",
            source: &p_src,
            source_columns: &src4,
            nodes: &g0_nodes,
            sinks: &p_sink_cols,
        },
        GroupColumns {
            group_id: "audit",
            source: &a_src,
            source_columns: &src3,
            nodes: &g1_nodes,
            sinks: &a_sink_cols,
        },
    ];
    let req = [
        RequiredSettlement {
            id: "power.settle",
            group_id: "power",
            read_point: "pre_fifo",
        },
        RequiredSettlement {
            id: "audit.settle",
            group_id: "audit",
            read_point: "post_power",
        },
    ];
    let term0 = [ResolvedSettlement {
        adapter: &p_sink,
        id: "power.settle",
        read_point: "pre_fifo",
        writes: &["power_grid"],
        must_be_unmodified: &[],
    }];
    let term1 = [ResolvedSettlement {
        adapter: &a_sink,
        id: "audit.settle",
        read_point: "post_power",
        writes: &["power_audit"],
        must_be_unmodified: &[],
    }];
    let settlements = [
        SettlementGroup {
            group_id: "power",
            terminals: &term0,
        },
        SettlementGroup {
            group_id: "audit",
            terminals: &term1,
        },
    ];
    let mk_res = |nid, iid| NodeResourceBound {
        node_id: nid,
        instance_id: iid,
        batches: 2,
        input_per_call: 2048,
        request_per_call: 4096,
        output_per_call: 2048,
        fuel_per_call: 100,
        work_per_call: 10,
        instance_call_limit: 2,
    };
    let res0 = [
        mk_res("a", "inst.power.a"),
        mk_res("b", "inst.power.b"),
        mk_res("c", "inst.power.c"),
        mk_res("d", "inst.power.d"),
    ];
    let res1 = [mk_res("a", "inst.audit.a"), mk_res("b", "inst.audit.b")];
    let res_groups = [
        GroupResourceBound {
            group_id: "power",
            nodes: &res0,
            other_work: 10,
            original_events: 4,
            live_bytes: 4096,
        },
        GroupResourceBound {
            group_id: "audit",
            nodes: &res1,
            other_work: 10,
            original_events: 4,
            live_bytes: 4096,
        },
    ];
    let host_usage = LogicalUsage {
        calls: 32,
        fuel: 10_000,
        work: 10_000,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 65_536,
        original_events: 16,
    };
    let compiled = compile_candidate(
        &wire,
        bounds,
        &limits,
        host_usage,
        CompileContracts {
            columns: &group_cols,
            max_columns: 32,
            required: &req,
            settlements: &settlements,
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 4,
                scope_atoms: 4,
                ordered_permissions: 2,
                comparisons: 4,
            },
            resources: &res_groups,
            persistent_live_bytes: 128,
        },
    )
    .unwrap();
    let module_limits = ModuleLimits {
        max_mem_bytes: 16 << 20,
        max_gas: 10_000,
        max_output_bytes: 2048,
        max_effects: 0,
        max_emits: 1,
        max_call_rate: 16,
    };
    let wasm: Arc<[u8]> = Arc::from(&b"\0asm\x01\0\0\0"[..]);

    let build_host = |runner: SimRunner, group1_binding: ExecutionBinding| {
        let g0 = &compiled.plan().groups[0];
        let g1 = &compiled.plan().groups[1];
        let s0_sched = &compiled.schedules()[0];
        let s1_sched = &compiled.schedules()[1];
        let specs0: Vec<ColumnSpec<'_>> = (0..8)
            .map(|c| ColumnSpec {
                consumers: if c < 4 {
                    s0_sched.source(c).unwrap()
                } else {
                    s0_sched.output(c - 4, 0).unwrap()
                },
                min: 0,
                max: 10,
            })
            .collect();
        let specs1: Vec<ColumnSpec<'_>> = (0..5)
            .map(|c| ColumnSpec {
                consumers: if c < 3 {
                    s1_sched.source(c).unwrap()
                } else {
                    s1_sched.output(c - 3, 0).unwrap()
                },
                min: 0,
                max: 10,
            })
            .collect();
        let sites0: Vec<SerialCallSite<'_>> = g0
            .nodes
            .iter()
            .map(|node| SerialCallSite {
                binding: BINDING,
                group_id: &g0.group_id,
                node,
                time: 42,
                journal_height: 7,
                world_config_hash: [9; 32],
                wasm: wasm.clone(),
                module_limits: &module_limits,
                effective: &node.batch_limits,
                outputs: SINGLE_COL_0_10,
                bounds: RuleWireBoundsV1 {
                    max_bytes: 4096,
                    max_items: 4096,
                },
            })
            .collect();
        let sites1: Vec<SerialCallSite<'_>> = g1
            .nodes
            .iter()
            .map(|node| SerialCallSite {
                binding: BINDING,
                group_id: &g1.group_id,
                node,
                time: 42,
                journal_height: 7,
                world_config_hash: [9; 32],
                wasm: wasm.clone(),
                module_limits: &module_limits,
                effective: &node.batch_limits,
                outputs: SINGLE_COL_0_10,
                bounds: RuleWireBoundsV1 {
                    max_bytes: 4096,
                    max_items: 4096,
                },
            })
            .collect();
        let fixed = crate::WireEnvelopeFixed {
            input: 128,
            request: 256,
            output: 160,
        };
        let val_bytes = canonical_head_len(1) + canonical_head_len(10);
        let wnodes0: Vec<WireNode<'_>> = g0
            .nodes
            .iter()
            .enumerate()
            .map(|(i, nd)| WireNode {
                node_id: &nd.node_id,
                limits: &nd.batch_limits,
                fixed,
                input_columns: &POWER_WIDTHS[i],
                output_values_bytes: val_bytes,
            })
            .collect();
        let wnodes1: Vec<WireNode<'_>> = g1
            .nodes
            .iter()
            .enumerate()
            .map(|(i, nd)| WireNode {
                node_id: &nd.node_id,
                limits: &nd.batch_limits,
                fixed,
                input_columns: &AUDIT_WIDTHS[i],
                output_values_bytes: val_bytes,
            })
            .collect();
        TwoGroupHost {
            specs: [specs0, specs1],
            sites: [sites0, sites1],
            wnodes: [wnodes0, wnodes1],
            terminals_0: Vec::new(),
            terminals_1: Vec::new(),
            source: CandidateSource::default(),
            sink: CandidateSink::default(),
            runner,
            group1_binding,
        }
    };

    let cap = LogicalUsage {
        calls: 32,
        fuel: 500,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    let term_cols_0 = [TerminalColumn { min: 0, max: 10 }; 3];
    let term_cols_1 = [TerminalColumn { min: 0, max: 10 }; 2];
    let g0 = &compiled.plan().groups[0];
    let g1 = &compiled.plan().groups[1];
    let mut host = build_host(SimRunner::new(CompletionOrder::Reverse), BINDING);
    host.terminals_0 = vec![TerminalSpec {
        descriptor: &g0.sinks[0].adapter,
        columns: &term_cols_0,
    }];
    host.terminals_1 = vec![TerminalSpec {
        descriptor: &g1.sinks[0].adapter,
        columns: &term_cols_1,
    }];
    let mut ledger = DualLedger::new(cap);
    compiled
        .stage_parallel_plan(&BINDING, &mut host, &mut ledger, &mut Running)
        .unwrap();
    assert_eq!(
        host.sink.power_staged,
        Some(vec![vec![7, 3], vec![5, 2], vec![2, 1]])
    );
    assert_eq!(host.sink.audit_staged, Some(vec![vec![2, 1], vec![2, 1]]));
    assert_eq!(ledger.calls.used().calls, 12);
    assert_eq!(ledger.terminal_releases, 2);
    assert_eq!(ledger.outstanding_tickets, 0);

    let bad_binding = ExecutionBinding {
        execution: [99; 32],
        ..BINDING
    };
    let mut mismatch_host = build_host(SimRunner::new(CompletionOrder::Reverse), bad_binding);
    mismatch_host.terminals_0 = vec![TerminalSpec {
        descriptor: &g0.sinks[0].adapter,
        columns: &term_cols_0,
    }];
    mismatch_host.terminals_1 = vec![TerminalSpec {
        descriptor: &g1.sinks[0].adapter,
        columns: &term_cols_1,
    }];
    let mut mismatch_ledger = DualLedger::new(cap);
    assert_eq!(
        compiled.stage_parallel_plan(
            &BINDING,
            &mut mismatch_host,
            &mut mismatch_ledger,
            &mut Running
        ),
        Err(PortError::InvalidData)
    );
    assert!(mismatch_host.sink.audit_staged.is_none());
    assert_eq!(mismatch_ledger.outstanding_tickets, 0);

    let group2_fail_cap = LogicalUsage {
        calls: 32,
        fuel: 30,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };
    let mut fail_host = build_host(SimRunner::new(CompletionOrder::Reverse), BINDING);
    fail_host.terminals_0 = vec![TerminalSpec {
        descriptor: &g0.sinks[0].adapter,
        columns: &term_cols_0,
    }];
    fail_host.terminals_1 = vec![TerminalSpec {
        descriptor: &g1.sinks[0].adapter,
        columns: &term_cols_1,
    }];
    let mut fail_ledger = DualLedger::new(group2_fail_cap);
    assert_eq!(
        compiled.stage_parallel_plan(&BINDING, &mut fail_host, &mut fail_ledger, &mut Running),
        Err(PortError::Limit)
    );
    assert!(fail_host.sink.audit_staged.is_none());
    assert_eq!(fail_ledger.outstanding_tickets, 0);
    assert_eq!(fail_ledger.calls.outstanding(), LogicalUsage::default());
    assert_eq!(fail_ledger.terminal_releases, 2);
}
