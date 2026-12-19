use super::*;

use std::cell::Cell;
use std::rc::Rc;

struct ArmedCancel(Rc<Cell<bool>>);

impl CancellationPort for ArmedCancel {
    fn check(&mut self) -> Result<(), PortError> {
        if self.0.get() {
            return Err(PortError::Cancelled);
        }
        Ok(())
    }
}

struct CancelOnWaitDeliveryRunner {
    inner: SimRunner,
    arm: Rc<Cell<bool>>,
}

impl ParallelNodeRunner<DualLedger> for CancelOnWaitDeliveryRunner {
    type Ticket = ();
    type Completion = SimCompletion;

    fn admit(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        has_unsettled_earlier: bool,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<()>, PortError> {
        self.inner.admit(
            budget,
            node_index,
            site,
            batch,
            inputs,
            has_unsettled_earlier,
            cancellation,
        )
    }

    fn wait_one(
        &mut self,
        budget: &mut DualLedger,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(usize, SimCompletion), PortError> {
        let delivered = self.inner.wait_one(budget, cancellation)?;
        // Arm cancellation immediately AFTER `wait_one` succeeds so any pre-`settle` or in-`settle`
        // `cancellation.check()` sees `Err(PortError::Cancelled)`.
        self.arm.set(true);
        Ok(delivered)
    }

    fn settle(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        site: &SerialCallSite<'_>,
        completion: SimCompletion,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        self.inner
            .settle(budget, node_index, site, completion, cancellation)
    }

    fn abort_in_flight(&mut self, budget: &mut DualLedger, node_index: usize, ticket: ()) {
        self.inner.abort_in_flight(budget, node_index, ticket);
    }

    fn discard_completed(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        completion: SimCompletion,
    ) {
        self.inner.discard_completed(budget, node_index, completion);
    }
}

#[test]
fn post_wait_one_cancellation_neither_leaks_reservation_nor_masks_captured_vm_trap() {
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
    let cap = LogicalUsage {
        calls: 8,
        fuel: 200,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    // Case 1: Node A already trapped (`PortError::Refused`) before post-delivery cancellation fires.
    // `settle` MUST surface `PortError::Refused` without masking it behind `Cancelled`, and clean up B.
    let trap_flag = Rc::new(Cell::new(false));
    let mut trap_ledger = DualLedger::new(cap);
    let mut trap_source = PowerSource(Some(vec![vec![10], vec![3], vec![6], vec![5]]));
    let mut inner_trap = SimRunner::new(CompletionOrder::Forward);
    inner_trap.behaviors[0].exec_error = Some(PortError::Refused);
    let mut trap_runner = CancelOnWaitDeliveryRunner {
        inner: inner_trap,
        arm: trap_flag.clone(),
    };
    let mut trap_sink = PowerSink::default();
    let mut trap_cancel = ArmedCancel(trap_flag);
    assert_eq!(
        fx.compiled.stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, 1, arena_bytes),
            ParallelStage {
                binding: BINDING,
                sites: &sites,
                source: &mut trap_source,
                parallel: ParallelLimits { max_in_flight: 4 },
                runner: &mut trap_runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut trap_sink,
            },
            &mut trap_ledger,
            &mut trap_cancel,
        ),
        Err(PortError::Refused)
    );
    assert_eq!(trap_runner.inner.aborted, vec![1]);
    assert_eq!(trap_ledger.outstanding_tickets, 0);
    assert_eq!(trap_ledger.calls.outstanding(), LogicalUsage::default());
    assert_eq!(trap_ledger.terminal_releases, 1);
    assert!(trap_sink.staged.is_empty());

    // Case 2: Node A completed cleanly, and cancellation triggers right after `wait_one` returns
    // (inside `SimRunner::settle`). Neither A's completion reservation nor B's in-flight ticket may leak!
    let cancel_flag = Rc::new(Cell::new(false));
    let mut cancel_ledger = DualLedger::new(cap);
    let mut cancel_source = PowerSource(Some(vec![vec![10], vec![3], vec![6], vec![5]]));
    let mut cancel_runner = CancelOnWaitDeliveryRunner {
        inner: SimRunner::new(CompletionOrder::Forward),
        arm: cancel_flag.clone(),
    };
    let mut cancel_sink = PowerSink::default();
    let mut post_wait_cancel = ArmedCancel(cancel_flag);
    assert_eq!(
        fx.compiled.stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, 1, arena_bytes),
            ParallelStage {
                binding: BINDING,
                sites: &sites,
                source: &mut cancel_source,
                parallel: ParallelLimits { max_in_flight: 4 },
                runner: &mut cancel_runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut cancel_sink,
            },
            &mut cancel_ledger,
            &mut post_wait_cancel,
        ),
        Err(PortError::Cancelled)
    );
    assert_eq!(cancel_runner.inner.aborted, vec![1]);
    assert_eq!(cancel_ledger.outstanding_tickets, 0);
    assert_eq!(cancel_ledger.calls.outstanding(), LogicalUsage::default());
    assert_eq!(cancel_ledger.terminal_releases, 1);
    assert!(cancel_sink.staged.is_empty());
}

struct LifoRootRunner {
    in_flight: Vec<(usize, u64)>,
    scripted_completions: VecDeque<(usize, Result<u64, PortError>)>,
    strict_lifo_stack: Vec<usize>,
    release_sequence: Vec<(usize, &'static str)>,
}

impl ParallelNodeRunner<DualLedger> for LifoRootRunner {
    type Ticket = ();
    type Completion = (u64, Result<u64, PortError>);

    fn admit(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        _site: &SerialCallSite<'_>,
        _batch: BatchRange,
        _inputs: &[&[u64]],
        _has_unsettled_earlier: bool,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<ParallelAdmit<()>, PortError> {
        let upper = LogicalUsage {
            calls: 1,
            fuel: 5,
            ..LogicalUsage::default()
        };
        budget.calls.reserve(upper)?;
        budget.outstanding_tickets += 1;
        self.in_flight.push((node_index, upper.fuel));
        self.strict_lifo_stack.push(node_index);
        Ok(ParallelAdmit::Dispatched(()))
    }

    fn wait_one(
        &mut self,
        _budget: &mut DualLedger,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<(usize, Self::Completion), PortError> {
        let (idx, outcome) = self
            .scripted_completions
            .pop_front()
            .expect("scripted completion");
        if let Some(pos) = self.in_flight.iter().position(|(i, _)| *i == idx) {
            let (_, fuel) = self.in_flight.remove(pos);
            Ok((idx, (fuel, outcome)))
        } else {
            // Spurious index path: still carries a dummy reservation to prove discard_completed runs.
            Ok((idx, (0, outcome)))
        }
    }

    fn settle(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        _site: &SerialCallSite<'_>,
        completion: Self::Completion,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        let (fuel, outcome) = completion;
        let upper = LogicalUsage {
            calls: 1,
            fuel,
            ..LogicalUsage::default()
        };
        // Node 0 settles first in declaration order while 1, 2, 3 are still held; pop node 0 from
        // the bottom when it is the earliest active slot, leaving [1, 2, 3] strictly LIFO on top.
        let pos = self
            .strict_lifo_stack
            .iter()
            .position(|&n| n == node_index)
            .unwrap();
        self.strict_lifo_stack.remove(pos);
        match outcome {
            Ok(val) => {
                budget.calls.settle(
                    upper,
                    LogicalUsage {
                        calls: 1,
                        fuel: 2,
                        ..LogicalUsage::default()
                    },
                )?;
                budget.outstanding_tickets -= 1;
                FrozenRows::try_new(1, vec![vec![val]], 1, 1)
            }
            Err(err) => {
                budget.cancel_call(upper)?;
                budget.outstanding_tickets -= 1;
                self.release_sequence.push((node_index, "settled_err"));
                Err(err)
            }
        }
    }

    fn abort_in_flight(&mut self, budget: &mut DualLedger, node_index: usize, (): ()) {
        let pos = self
            .in_flight
            .iter()
            .position(|(i, _)| *i == node_index)
            .expect("in-flight slot");
        let (_, fuel) = self.in_flight.remove(pos);
        assert_eq!(
            self.strict_lifo_stack.pop(),
            Some(node_index),
            "cleanup_slots must release unsettled reservations in strict LIFO order"
        );
        budget
            .cancel_call(LogicalUsage {
                calls: 1,
                fuel,
                ..LogicalUsage::default()
            })
            .unwrap();
        budget.outstanding_tickets -= 1;
        self.release_sequence.push((node_index, "aborted"));
    }

    fn discard_completed(
        &mut self,
        budget: &mut DualLedger,
        node_index: usize,
        completion: Self::Completion,
    ) {
        let (fuel, _) = completion;
        if fuel > 0 {
            assert_eq!(
                self.strict_lifo_stack.pop(),
                Some(node_index),
                "cleanup_slots must discard unsettled completions in strict LIFO order"
            );
            budget
                .cancel_call(LogicalUsage {
                    calls: 1,
                    fuel,
                    ..LogicalUsage::default()
                })
                .unwrap();
            budget.outstanding_tickets -= 1;
        }
        self.release_sequence.push((node_index, "discarded"));
    }
}

fn build_four_root_compiled() -> (CompiledCandidate, RulePlanV1, ModuleLimits, Arc<[u8]>) {
    let desc = |id: &str| RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [4; 32],
    };
    let source_desc = desc("power.source");
    let node_desc = desc("root.node");
    let sink_desc = desc("root.sink");
    let batch_limits = RuleBatchLimitsV1 {
        rows: 1,
        input_bytes: 2048,
        request_bytes: 4096,
        output_bytes: 2048,
        batches: 1,
    };
    let s = RuleInputRefV1::Source;
    let n = |node| RuleInputRefV1::EarlierNode { node, column: 0 };
    let mk_node = |id: &str| RuleNodeV1 {
        node_id: id.into(),
        system_id: "roots".into(),
        instance_id: format!("inst.{id}"),
        module_id: format!("mod.{id}"),
        module_version: "1.0.0".into(),
        module_manifest_hash: [5; 32],
        wasm_hash: [6; 32],
        interface_version: "wasm-1".into(),
        metering_schedule_hash: [7; 32],
        schema: node_desc.clone(),
        inputs: vec![s(0), s(1)],
        batch_limits: batch_limits.clone(),
    };
    let limits = RulePlanLimitsV1 {
        groups: 1,
        nodes: 4,
        edges: 16,
        chain: 4,
        fanout: 8,
        rows: 4,
        calls: 16,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        fuel: 1_000,
        work: 1_000,
        live_bytes: 65_536,
        original_events: 8,
    };
    let plan = RulePlanV1 {
        limits: limits.clone(),
        groups: vec![RuleGroupV1 {
            group_id: "roots".into(),
            source: source_desc.clone(),
            max_rows: 1,
            nodes: vec![mk_node("a"), mk_node("b"), mk_node("c"), mk_node("d")],
            sinks: vec![RuleSinkV1 {
                adapter: sink_desc.clone(),
                inputs: vec![n(0), n(1), n(2), n(3)],
            }],
        }],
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
    let s0 = s(0);
    let s1 = s(1);
    let n0 = n(0);
    let n1 = n(1);
    let n2 = n(2);
    let n3 = n(3);
    let root_in = [
        InputContract {
            column: col,
            permitted: &s0,
        },
        InputContract {
            column: col,
            permitted: &s1,
        },
    ];
    let sink_in = [
        InputContract {
            column: col,
            permitted: &n0,
        },
        InputContract {
            column: col,
            permitted: &n1,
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
    let node_cols = ["a", "b", "c", "d"].map(|id| NodeColumns {
        node_id: id,
        descriptor: &node_desc,
        inputs: &root_in,
        outputs: &out_cols,
    });
    let sink_cols = [SinkColumns {
        descriptor: &sink_desc,
        inputs: &sink_in,
    }];
    let source_cols = [col, col];
    let group_cols = [GroupColumns {
        group_id: "roots",
        source: &source_desc,
        source_columns: &source_cols,
        nodes: &node_cols,
        sinks: &sink_cols,
    }];
    let req = [RequiredSettlement {
        id: "roots.settle",
        group_id: "roots",
        read_point: "pre_fifo",
    }];
    let term = [ResolvedSettlement {
        adapter: &sink_desc,
        id: "roots.settle",
        read_point: "pre_fifo",
        writes: &["roots_grid"],
        must_be_unmodified: &[],
    }];
    let settlements = [SettlementGroup {
        group_id: "roots",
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
        group_id: "roots",
        nodes: &res_nodes,
        other_work: 10,
        original_events: 4,
        live_bytes: 4096,
    }];
    let host_usage = LogicalUsage {
        calls: 16,
        fuel: 1_000,
        work: 1_000,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 65_536,
        original_events: 8,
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
                ordered_permissions: 0,
                comparisons: 0,
            },
            resources: &res_groups,
            persistent_live_bytes: 128,
        },
    )
    .unwrap();
    (
        compiled,
        plan,
        ModuleLimits {
            max_mem_bytes: 16 << 20,
            max_gas: 10_000,
            max_output_bytes: 2048,
            max_effects: 0,
            max_emits: 1,
            max_call_rate: 16,
        },
        Arc::from(&b"\0asm\x01\0\0\0"[..]),
    )
}

#[test]
fn cleanup_slots_releases_multiple_unsettled_slots_in_strict_lifo_order_and_rejects_spurious_wait_one()
 {
    let (compiled, _plan, module_limits, wasm) = build_four_root_compiled();
    let group = &compiled.plan().groups[0];
    let sched = &compiled.schedules()[0];
    let specs: Vec<ColumnSpec<'_>> = (0..6)
        .map(|c| ColumnSpec {
            consumers: if c < 2 {
                sched.source(c).unwrap()
            } else {
                sched.output(c - 2, 0).unwrap()
            },
            min: 0,
            max: 10,
        })
        .collect();
    let sites: Vec<SerialCallSite<'_>> = group
        .nodes
        .iter()
        .map(|node| SerialCallSite {
            binding: BINDING,
            group_id: &group.group_id,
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
    let widths = [[ColumnWidth::Source(0), ColumnWidth::Source(1)]; 4];
    let (wnodes, _) = wire_inputs(group, &specs, 2048, &widths);
    let term_cols = [TerminalColumn { min: 0, max: 10 }; 4];
    let terminals = [TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &term_cols,
    }];
    let term_limits = TerminalGroupLimits {
        max_rows: 1,
        max_terminals: 1,
        max_columns: 4,
        live_bytes: 512,
    };
    let cap = LogicalUsage {
        calls: 8,
        fuel: 100,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    // 1. All 4 root nodes (0, 1, 2, 3) are admitted in order.
    //    Node 3 completes Ok, node 1 completes Ok, then node 0 completes Err(Refused) while node 2
    //    is still InFlight. Unsettled slots {1: Completed, 2: InFlight, 3: Completed} MUST release
    //    in strict reverse declaration order: 3 (discarded) -> 2 (aborted) -> 1 (discarded)!
    let mut ledger = DualLedger::new(cap);
    let mut source = PowerSource(Some(vec![vec![9], vec![4]]));
    let mut runner = LifoRootRunner {
        in_flight: Vec::new(),
        scripted_completions: VecDeque::from([
            (3, Ok(5)),
            (1, Ok(5)),
            (0, Err(PortError::Refused)),
        ]),
        strict_lifo_stack: Vec::new(),
        release_sequence: Vec::new(),
    };
    let mut sink = PowerSink::default();
    let root_inputs = || {
        let mut gi = group_inputs(&wnodes, &specs, 1, 2048);
        gi.preparation.columns = 2;
        gi.max_positions = 12;
        gi
    };
    assert_eq!(
        compiled.stage_parallel_group(
            0,
            root_inputs(),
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
        runner.release_sequence,
        vec![
            (0, "settled_err"),
            (3, "discarded"),
            (2, "aborted"),
            (1, "discarded"),
        ]
    );
    assert_eq!(ledger.outstanding_tickets, 0);
    assert_eq!(ledger.calls.outstanding(), LogicalUsage::default());
    assert_eq!(ledger.terminal_releases, 1);

    // 2. Spurious `wait_one` completion index (`99`, not in `InFlight`) fails closed with
    //    `PortError::InvalidData`, invokes `discard_completed` on the spurious completion, and
    //    cleans up all 4 real `InFlight` slots in strict LIFO order `3 -> 2 -> 1 -> 0`.
    let mut bad_ledger = DualLedger::new(cap);
    let mut bad_source = PowerSource(Some(vec![vec![9], vec![4]]));
    let mut bad_runner = LifoRootRunner {
        in_flight: Vec::new(),
        scripted_completions: VecDeque::from([(99, Ok(5))]),
        strict_lifo_stack: Vec::new(),
        release_sequence: Vec::new(),
    };
    let mut bad_sink = PowerSink::default();
    assert_eq!(
        compiled.stage_parallel_group(
            0,
            root_inputs(),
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
        Err(PortError::InvalidData)
    );
    assert_eq!(
        bad_runner.release_sequence,
        vec![
            (99, "discarded"),
            (3, "aborted"),
            (2, "aborted"),
            (1, "aborted"),
            (0, "aborted"),
        ]
    );
    assert_eq!(bad_ledger.outstanding_tickets, 0);
    assert_eq!(bad_ledger.terminal_releases, 1);
}

#[test]
fn deferred_admit_failed_on_later_node_surfaces_after_earlier_node_settles_cleanly() {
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
    let cap = LogicalUsage {
        calls: 8,
        fuel: 100,
        input_bytes: 65_536,
        request_bytes: 131_072,
        output_bytes: 65_536,
        live_bytes: 4096,
        ..LogicalUsage::default()
    };

    let mut ledger = DualLedger::new(cap);
    let mut source = PowerSource(Some(vec![vec![10], vec![3], vec![6], vec![5]]));
    let mut runner = SimRunner::new(CompletionOrder::Forward);
    runner.behaviors[1].admit_error = Some(PortError::Limit);
    let mut sink = PowerSink::default();

    assert_eq!(
        fx.compiled.stage_parallel_group(
            0,
            group_inputs(&wnodes, &specs, 1, arena_bytes),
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
        Err(PortError::Limit)
    );
    assert_eq!(ledger.settle_order, vec![(0, 3)]);
    assert_eq!(ledger.outstanding_tickets, 0);
    assert_eq!(ledger.calls.outstanding(), LogicalUsage::default());
    assert_eq!(ledger.terminal_releases, 1);
    assert!(sink.staged.is_empty());
}
