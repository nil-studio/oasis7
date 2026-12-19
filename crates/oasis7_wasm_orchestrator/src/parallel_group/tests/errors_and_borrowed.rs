use super::*;

#[test]
fn wait_for_earlier_reservation_release_and_local_scarcity_fallback_preserve_batches() {
    // Exact #9174 acceptance scenario:
    // Total fuel budget = 10. A reserves 8, settles 2. B needs 6 (settles 3).
    // C needs 3 (settles 2), D needs 2 (settles 2). Total settled = 2 + 3 + 2 + 2 = 9 <= 10.
    // At parallel wave start, A holds 8 so B's reserve(6) sees 8 + 6 = 14 > 10 and must wait
    // for A to settle rather than failing prematurely!
    let fx = PowerFixture::build(1, 1);
    let group = &fx.compiled.plan().groups[0];
    let specs = fx.specs();
    let sites = fx.sites();
    let arena_bytes = 2048;
    let (wnodes, _) = wire_inputs(group, &specs, arena_bytes, &POWER_WIDTHS);
    let term_cols = [TerminalColumn { min: 0, max: 10 }; 3];
    let terminals = [TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &term_cols,
    }];
    let term_limits = TerminalGroupLimits {
        max_rows: 1,
        max_terminals: 1,
        max_columns: 3,
        live_bytes: 512,
    };
    let tight_fuel_cap = LogicalUsage {
        calls: 4,
        fuel: 10,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    let mut ledger = DualLedger::new(tight_fuel_cap);
    let mut source = PowerSource(Some(vec![vec![10], vec![3], vec![6], vec![5]]));
    let mut runner = SimRunner::new(CompletionOrder::Reverse);
    runner.behaviors[0] = NodeBehavior {
        upper_fuel: 8,
        actual_fuel: 2,
        ..Default::default()
    };
    runner.behaviors[1] = NodeBehavior {
        upper_fuel: 6,
        actual_fuel: 3,
        ..Default::default()
    };
    runner.behaviors[2] = NodeBehavior {
        upper_fuel: 3,
        actual_fuel: 2,
        ..Default::default()
    };
    runner.behaviors[3] = NodeBehavior {
        upper_fuel: 2,
        actual_fuel: 2,
        ..Default::default()
    };
    let mut sink = PowerSink::default();

    fx.compiled
        .stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
            ParallelStage {
                binding: BINDING,
                sites: &sites,
                source: &mut source,
                parallel: ParallelLimits { max_in_flight: 4 },
                runner: &mut runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut sink,
            },
            &mut ledger,
            &mut Running,
        )
        .unwrap();
    assert_eq!(runner.wait_for_earlier_count, 1);
    assert_eq!(
        runner.peak_in_flight, 1,
        "B waited for A's reservation release"
    );
    assert_eq!(ledger.calls.used().fuel, 9);
    assert_eq!(sink.staged[0].1, vec![vec![7], vec![5], vec![2]]);

    // Local host concurrency scarcity (`local_slot_cap = 1` with `max_in_flight = 4`)
    // also falls back to serial via `WaitForEarlier` without changing multi-row batch boundaries.
    let fx2 = PowerFixture::build(2, 1);
    let group2 = &fx2.compiled.plan().groups[0];
    let specs2 = fx2.specs();
    let sites2 = fx2.sites();
    let (wnodes2, _) = wire_inputs(group2, &specs2, arena_bytes, &POWER_WIDTHS);
    let term_limits2 = TerminalGroupLimits {
        max_rows: 2,
        max_terminals: 1,
        max_columns: 3,
        live_bytes: 512,
    };
    let mut local_ledger = DualLedger::new(LogicalUsage {
        calls: 8,
        fuel: 200,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    });
    let mut local_source = PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
    let mut local_runner = SimRunner::new(CompletionOrder::Reverse);
    local_runner.local_slot_cap = 1;
    let mut local_sink = PowerSink::default();
    fx2.compiled
        .stage_parallel_group(
            0,
            group_inputs(&wnodes2, &specs2, 2, arena_bytes),
            ParallelStage {
                binding: BINDING,
                sites: &sites2,
                source: &mut local_source,
                parallel: ParallelLimits { max_in_flight: 4 },
                runner: &mut local_runner,
                terminals: &terminals,
                limits: term_limits2,
                sink: &mut local_sink,
            },
            &mut local_ledger,
            &mut Running,
        )
        .unwrap();
    assert_eq!(local_runner.wait_for_earlier_count, 1);
    assert_eq!(local_runner.peak_in_flight, 1);
    assert_eq!(
        local_ledger.calls.used().calls,
        4,
        "batch boundary remained 1 batch of 2 rows"
    );
    assert_eq!(
        local_sink.staged[0].1,
        vec![vec![7, 0], vec![5, 0], vec![2, 0]]
    );

    // Conversely, if NO earlier node is unsettled (`A` at index 0 returns `WaitForEarlier`),
    // the scheduler must reject immediately with `PortError::Limit` instead of livelocking.
    let mut bad_ledger = DualLedger::new(tight_fuel_cap);
    let mut bad_source = PowerSource(Some(vec![vec![10], vec![3], vec![6], vec![5]]));
    let mut bad_runner = SimRunner::new(CompletionOrder::Forward);
    bad_runner.behaviors[0].force_wait_once = true;
    let mut bad_sink = PowerSink::default();
    assert_eq!(
        fx.compiled.stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
            ParallelStage {
                binding: BINDING,
                sites: &sites,
                source: &mut bad_source,
                parallel: ParallelLimits { max_in_flight: 4 },
                runner: &mut bad_runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut bad_sink,
            },
            &mut bad_ledger,
            &mut Running,
        ),
        Err(PortError::Limit)
    );
    assert!(bad_sink.staged.is_empty());
    assert_eq!(bad_ledger.terminal_releases, 1);
}

#[test]
fn canonical_first_error_wins_over_earlier_finishing_later_node_and_blocks_dependents() {
    let fx = PowerFixture::build(2, 1);
    let group = &fx.compiled.plan().groups[0];
    let specs = fx.specs();
    let sites = fx.sites();
    let arena_bytes = 2048;
    let (wnodes, _) = wire_inputs(group, &specs, arena_bytes, &POWER_WIDTHS);
    let term_cols = [TerminalColumn { min: 0, max: 10 }; 3];
    let terminals = [TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &term_cols,
    }];
    let term_limits = TerminalGroupLimits {
        max_rows: 2,
        max_terminals: 1,
        max_columns: 3,
        live_bytes: 512,
    };
    let cap = LogicalUsage {
        calls: 8,
        fuel: 200,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    // Case 1: A and B run in parallel; B finishes FIRST with InvalidData, while A finishes SECOND
    // with local timeout (`Unavailable`) or guest trap (`Refused`). First-error MUST be A's error,
    // B's completed reservation must be discarded/released, and C & D must never be admitted!
    for a_err in [PortError::Refused, PortError::Unavailable] {
        let mut ledger = DualLedger::new(cap);
        let mut source = PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
        let mut runner = SimRunner::new(CompletionOrder::Reverse);
        runner.behaviors[0].exec_error = Some(a_err);
        runner.behaviors[1].exec_error = Some(PortError::InvalidData);
        let mut sink = PowerSink::default();
        assert_eq!(
            fx.compiled.stage_parallel_group(
                0,
                group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
                ParallelStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut sink,
                },
                &mut ledger,
                &mut Running,
            ),
            Err(a_err)
        );
        assert_eq!(
            runner.admitted_trace_ids.len(),
            2,
            "only A and B admitted; C and D blocked"
        );
        assert_eq!(
            runner.discarded,
            vec![1],
            "B completed early and was discarded after A failed"
        );
        assert!(sink.staged.is_empty());
        assert_eq!(ledger.outstanding_tickets, 0);
        assert_eq!(ledger.terminal_releases, 1);
    }

    // Case 2: A finishes FIRST with `Refused` while B is still in-flight (`Forward` completion order).
    // B's in-flight ticket must be aborted immediately without waiting for B or admitting C/D!
    {
        let mut ledger = DualLedger::new(cap);
        let mut source = PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
        let mut runner = SimRunner::new(CompletionOrder::Forward);
        runner.behaviors[0].exec_error = Some(PortError::Refused);
        let mut sink = PowerSink::default();
        assert_eq!(
            fx.compiled.stage_parallel_group(
                0,
                group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
                ParallelStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut sink,
                },
                &mut ledger,
                &mut Running,
            ),
            Err(PortError::Refused)
        );
        assert_eq!(
            runner.aborted,
            vec![1],
            "in-flight B must be aborted when A fails first"
        );
        assert!(sink.staged.is_empty());
        assert_eq!(ledger.outstanding_tickets, 0);
        assert_eq!(ledger.terminal_releases, 1);
    }

    // Case 3: B fails during `admit` (`InvalidData`) while A is in-flight and A subsequently fails
    // with `Unavailable` -> A's `Unavailable` still wins canonical first-error!
    {
        let mut ledger = DualLedger::new(cap);
        let mut source = PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
        let mut runner = SimRunner::new(CompletionOrder::Forward);
        runner.behaviors[0].exec_error = Some(PortError::Unavailable);
        runner.behaviors[1].admit_error = Some(PortError::InvalidData);
        let mut sink = PowerSink::default();
        assert_eq!(
            fx.compiled.stage_parallel_group(
                0,
                group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
                ParallelStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut sink,
                },
                &mut ledger,
                &mut Running,
            ),
            Err(PortError::Unavailable)
        );
        assert_eq!(ledger.outstanding_tickets, 0);
        assert_eq!(ledger.terminal_releases, 1);
    }

    // Case 4: C returns 1 fewer row (`short_output = true`) -> ABI Bounds rejects (`PortError::Limit`)
    // identically to serial execution, D is never admitted, and terminal staging remains empty!
    {
        let mut serial_ledger = DualLedger::new(cap);
        let mut serial_source =
            PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
        let mut serial_runner = SerialOracleRunner {
            behaviors: [NodeBehavior::default(); 4],
            trace_ids: Vec::new(),
        };
        serial_runner.behaviors[2].short_output = true;
        let mut serial_sink = PowerSink::default();
        let serial_verdict = fx.compiled.stage_serial_group(
            0,
            group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
            SerialStage {
                binding: BINDING,
                sites: &sites,
                source: &mut serial_source,
                runner: &mut serial_runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut serial_sink,
            },
            &mut serial_ledger,
            &mut Running,
        );
        assert_eq!(serial_verdict, Err(PortError::Limit));

        let mut ledger = DualLedger::new(cap);
        let mut source = PowerSource(Some(vec![vec![10, 2], vec![3, 4], vec![6, 7], vec![5, 9]]));
        let mut runner = SimRunner::new(CompletionOrder::Reverse);
        runner.behaviors[2].short_output = true;
        let mut sink = PowerSink::default();
        assert_eq!(
            fx.compiled.stage_parallel_group(
                0,
                group_inputs(&wnodes, &specs, group.max_rows as usize, arena_bytes),
                ParallelStage {
                    binding: BINDING,
                    sites: &sites,
                    source: &mut source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut runner,
                    terminals: &terminals,
                    limits: term_limits,
                    sink: &mut sink,
                },
                &mut ledger,
                &mut Running,
            ),
            serial_verdict
        );
        assert_eq!(
            runner.admitted_trace_ids.len(),
            3,
            "D must never be admitted after C fails"
        );
        assert!(sink.staged.is_empty());
        assert_eq!(ledger.outstanding_tickets, 0);
        assert_eq!(ledger.terminal_releases, 1);
    }
}

#[test]
fn borrowed_candidate_parallel_plan_validates_zero_max_in_flight_and_empty_rows() {
    let fx = PowerFixture::build(2, 1);
    let group = &fx.plan.groups[0];
    let col = crate::ColumnContract {
        semantic: "mw",
        unit: "MW",
        min: 0,
        max: 10,
    };
    let s0 = RuleInputRefV1::Source(0);
    let s1 = RuleInputRefV1::Source(1);
    let s2 = RuleInputRefV1::Source(2);
    let s3 = RuleInputRefV1::Source(3);
    let n0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
    let n1 = RuleInputRefV1::EarlierNode { node: 1, column: 0 };
    let n2 = RuleInputRefV1::EarlierNode { node: 2, column: 0 };
    let n3 = RuleInputRefV1::EarlierNode { node: 3, column: 0 };
    let a_in = [
        InputContract {
            column: col,
            permitted: &s0,
        },
        InputContract {
            column: col,
            permitted: &s1,
        },
    ];
    let b_in = [
        InputContract {
            column: col,
            permitted: &s2,
        },
        InputContract {
            column: col,
            permitted: &s3,
        },
    ];
    let c_in = [
        InputContract {
            column: col,
            permitted: &n0,
        },
        InputContract {
            column: col,
            permitted: &n1,
        },
    ];
    let d_in = [
        InputContract {
            column: col,
            permitted: &n0,
        },
        InputContract {
            column: col,
            permitted: &n2,
        },
    ];
    let sink_in = [
        InputContract {
            column: col,
            permitted: &n0,
        },
        InputContract {
            column: col,
            permitted: &n2,
        },
        InputContract {
            column: col,
            permitted: &n3,
        },
    ];
    let out_cols = [col];
    let node_desc = &group.nodes[0].schema;
    let sink_desc = &group.sinks[0].adapter;
    let node_cols = [
        NodeColumns {
            node_id: "a",
            descriptor: node_desc,
            inputs: &a_in,
            outputs: &out_cols,
        },
        NodeColumns {
            node_id: "b",
            descriptor: node_desc,
            inputs: &b_in,
            outputs: &out_cols,
        },
        NodeColumns {
            node_id: "c",
            descriptor: node_desc,
            inputs: &c_in,
            outputs: &out_cols,
        },
        NodeColumns {
            node_id: "d",
            descriptor: node_desc,
            inputs: &d_in,
            outputs: &out_cols,
        },
    ];
    let sink_cols = [SinkColumns {
        descriptor: sink_desc,
        inputs: &sink_in,
    }];
    let source_cols = [col, col, col, col];
    let group_cols = [GroupColumns {
        group_id: "power",
        source: &group.source,
        source_columns: &source_cols,
        nodes: &node_cols,
        sinks: &sink_cols,
    }];
    let req = [RequiredSettlement {
        id: "power.settle",
        group_id: "power",
        read_point: "pre_fifo",
    }];
    let term = [ResolvedSettlement {
        adapter: sink_desc,
        id: "power.settle",
        read_point: "pre_fifo",
        writes: &["power_grid"],
        must_be_unmodified: &[],
    }];
    let settlements = [SettlementGroup {
        group_id: "power",
        terminals: &term,
    }];
    let res_nodes: Vec<NodeResourceBound<'_>> = ["a", "b", "c", "d"]
        .into_iter()
        .zip(["inst.a", "inst.b", "inst.c", "inst.d"])
        .map(|(nid, iid)| NodeResourceBound {
            node_id: nid,
            instance_id: iid,
            batches: 1,
            input_per_call: 2048,
            request_per_call: 4096,
            output_per_call: 2048,
            fuel_per_call: 100,
            work_per_call: 10,
            instance_call_limit: 1,
        })
        .collect();
    let res_groups = [GroupResourceBound {
        group_id: "power",
        nodes: &res_nodes,
        other_work: 10,
        original_events: 4,
        live_bytes: 4096,
    }];
    let wire_bounds = RuleWireBoundsV1 {
        max_bytes: 16_384,
        max_items: 16_384,
    };
    let wire_bytes = encode_rule_plan_v1(&fx.plan, wire_bounds).unwrap();
    let borrowed = compile_reserved_borrowed_candidate(
        &fx.plan,
        &wire_bytes,
        wire_bounds,
        &fx.plan.limits,
        LogicalUsage {
            calls: 32,
            fuel: 10_000,
            work: 10_000,
            input_bytes: 65_536,
            request_bytes: 131_072,
            output_bytes: 65_536,
            live_bytes: 65_536,
            original_events: 16,
        },
        CompileContracts {
            columns: &group_cols,
            max_columns: 32,
            required: &req,
            settlements: &settlements,
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 4,
                scope_atoms: 4,
                ordered_permissions: 0,
                comparisons: 0,
            },
            resources: &res_groups,
            persistent_live_bytes: 128,
        },
        Ok,
    )
    .unwrap();

    let specs = fx.specs();
    let sites = fx.sites();
    let (wnodes, _) = wire_inputs(group, &specs, 2048, &POWER_WIDTHS);
    let term_cols = [TerminalColumn { min: 0, max: 10 }; 3];
    let terminals = [TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &term_cols,
    }];
    let term_limits = TerminalGroupLimits {
        max_rows: 2,
        max_terminals: 1,
        max_columns: 3,
        live_bytes: 512,
    };
    let cap = LogicalUsage {
        calls: 8,
        fuel: 200,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    // max_in_flight == 0 must reject BEFORE freezing source!
    let mut untouched_source = PowerSource(Some(vec![vec![]; 4]));
    let mut ledger = DualLedger::new(cap);
    let mut runner = SimRunner::new(CompletionOrder::Forward);
    let mut sink = PowerSink::default();
    assert_eq!(
        borrowed.candidate().stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, 2, 2048),
            ParallelStage {
                binding: BINDING,
                sites: &sites,
                source: &mut untouched_source,
                parallel: ParallelLimits { max_in_flight: 0 },
                runner: &mut runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut sink,
            },
            &mut ledger,
            &mut Running,
        ),
        Err(PortError::InvalidData)
    );
    assert!(
        untouched_source.0.is_some(),
        "source must not be frozen when max_in_flight == 0"
    );

    // Empty-row group validates installations & terminals, freezes once, invokes 0 nodes, and stages 0-row terminal.
    struct OneGroupHost<'a> {
        wnodes: &'a [WireNode<'a>],
        specs: &'a [ColumnSpec<'a>],
        sites: &'a [SerialCallSite<'a>],
        terminals: &'a [TerminalSpec<'a>],
        limits: TerminalGroupLimits,
        source: PowerSource,
        runner: SimRunner,
        sink: PowerSink,
    }
    impl ParallelPlanHost<DualLedger> for OneGroupHost<'_> {
        type Runner = SimRunner;

        fn enter<'a>(
            &'a mut self,
            index: usize,
            _group: &'a RuleGroupV1,
            _cancellation: &mut dyn CancellationPort,
        ) -> Result<(SerialGroupInputs<'a>, ParallelStage<'a, SimRunner>), PortError> {
            assert_eq!(index, 0);
            Ok((
                group_inputs(self.wnodes, self.specs, 2, 2048),
                ParallelStage {
                    binding: BINDING,
                    sites: self.sites,
                    source: &mut self.source,
                    parallel: ParallelLimits { max_in_flight: 4 },
                    runner: &mut self.runner,
                    terminals: self.terminals,
                    limits: self.limits,
                    sink: &mut self.sink,
                },
            ))
        }
    }
    let mut host = OneGroupHost {
        wnodes: &wnodes,
        specs: &specs,
        sites: &sites,
        terminals: &terminals,
        limits: term_limits,
        source: untouched_source,
        runner,
        sink,
    };
    borrowed
        .candidate()
        .stage_parallel_plan(&BINDING, &mut host, &mut ledger, &mut Running)
        .unwrap();
    assert!(host.runner.admitted_trace_ids.is_empty());
    assert!(
        host.sink.staged.is_empty(),
        "empty source group must not invoke sink"
    );
    assert_eq!(ledger.terminal_releases, 1);
}
