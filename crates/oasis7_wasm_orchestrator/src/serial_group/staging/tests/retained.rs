//! A non-cloneable host owner must stay alive while columns are read.
use super::*;
use std::{borrow::Borrow, cell::Cell};

#[derive(Default)]
struct Events {
    active: Cell<bool>,
    borrowed: Cell<bool>,
    releases: Cell<usize>,
}

struct Owner<'a>(FrozenRows, &'a Events);

impl Borrow<FrozenRows> for Owner<'_> {
    fn borrow(&self) -> &FrozenRows {
        assert!(self.1.active.get());
        assert!(!self.1.borrowed.replace(true));
        &self.0
    }
}

impl Drop for Owner<'_> {
    fn drop(&mut self) {
        assert!(self.1.active.replace(false));
        self.1.releases.set(self.1.releases.get() + 1);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SecondBatch {
    Valid,
    BeforeBorrow,
    AfterBorrow,
    OutOfRange,
}

struct Runner<'a>(&'a Events, SecondBatch);

impl<'a> SerialNodeRunner<Ledger, Owner<'a>> for Runner<'a> {
    fn run_node(
        &mut self,
        budget: &mut Ledger,
        _: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        _: &mut dyn CancellationPort,
    ) -> Result<Owner<'a>, PortError> {
        assert!(budget.held);
        assert_eq!(batch.rows, 1);
        assert_eq!(self.0.releases.get(), batch.first as usize);
        let output = if batch.first == 1 && self.1 == SecondBatch::OutOfRange {
            11 // Outside the column's accepted range of 0..=10.
        } else {
            inputs[0][0]
        };
        let value = FrozenRows::try_new(1, vec![vec![output]], 1, 1)?;
        assert!(!self.0.active.replace(true));
        self.0.borrowed.set(false);
        Ok(Owner(value, self.0))
    }
}

struct Cancel<'a>(&'a Events, SecondBatch);

impl CancellationPort for Cancel<'_> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.0.active.get()
            && self.0.releases.get() == 1
            && matches!(
                (self.1, self.0.borrowed.get()),
                (SecondBatch::BeforeBorrow, false) | (SecondBatch::AfterBorrow, true)
            )
        {
            return Err(PortError::Cancelled);
        }
        Ok(())
    }
}

#[test]
fn retained_node_owner_drops_on_success_cancellation_and_range_error() {
    use SecondBatch::*;
    let (group, schedule) = fixture();
    let nodes = nodes(&group);
    let specs = specs();
    for second in [Valid, BeforeBorrow, AfterBorrow, OutOfRange] {
        let events = Events::default();
        let mut budget = Ledger::default();
        let mut source = Source(false, vec![5, 7]);
        let mut runner = Runner(&events, second);
        let mut sink = PrivateSink::default();
        let terminals = [0, 1].map(|index| TerminalSpec {
            descriptor: &group.sinks[index].adapter,
            columns: &[TerminalColumn { min: 0, max: 10 }],
        });
        let stage = SerialStage {
            binding: BINDING,
            sites: &[site(&group)],
            source: &mut source,
            runner: &mut runner,
            terminals: &terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 2,
                max_columns: 2,
                live_bytes: 128,
            },
            sink: &mut sink,
        };
        let result = stage_group(
            &group,
            &schedule,
            inputs(&nodes, &specs),
            stage,
            &mut budget,
            &mut Cancel(&events, second),
        );
        assert!(!events.active.get());
        assert_eq!(events.releases.get(), 2);
        assert_eq!(events.borrowed.get(), second != BeforeBorrow);
        assert_eq!(budget.releases, 1);
        assert!(!budget.held);
        match second {
            Valid => result.unwrap(),
            BeforeBorrow | AfterBorrow => assert_eq!(result, Err(PortError::Cancelled)),
            OutOfRange => assert_eq!(result, Err(PortError::InvalidData)),
        }
        if second == Valid {
            assert_eq!(sink.0, ["left", "right"]);
        } else {
            assert!(sink.0.is_empty());
        }
    }
}

struct FailingSecondSink(usize);

impl SinkPort for FailingSecondSink {
    fn stage(
        &mut self,
        _: &ExecutionBinding,
        _: &RuleDescriptorRefV1,
        _: &FrozenRows,
    ) -> Result<(), PortError> {
        self.0 += 1;
        if self.0 == 2 {
            return Err(PortError::Unavailable);
        }
        Ok(())
    }
}

#[test]
fn public_compiled_and_borrowed_wrappers_match_and_release_budget_on_sink_failure() {
    use crate::{
        ColumnContract, CompileContracts, GroupColumns, GroupResourceBound, InputContract,
        NodeColumns, NodeResourceBound, RequiredSettlement, ResolvedSettlement, SettlementGroup,
        SettlementLimits, SinkColumns, compile_borrowed_candidate, compile_candidate,
        rule_plan::{RulePlanLimitsV1, RulePlanV1, RuleWireBoundsV1, encode_rule_plan_v1},
    };

    let (group, _) = fixture();
    let limits = RulePlanLimitsV1 {
        groups: 2,
        nodes: 2,
        edges: 6,
        chain: 1,
        fanout: 2,
        rows: 4,
        calls: 4,
        input_bytes: 8192,
        request_bytes: 32768,
        output_bytes: 1024,
        fuel: 40,
        work: 40,
        live_bytes: 512,
        original_events: 4,
    };
    let plan = RulePlanV1 {
        limits: limits.clone(),
        groups: vec![group.clone()],
    };
    let wire_bounds = RuleWireBoundsV1 {
        max_items: 1024,
        max_bytes: 8192,
    };
    let wire = encode_rule_plan_v1(&plan, wire_bounds).unwrap();
    let col = ColumnContract {
        semantic: "v",
        unit: "u",
        min: 0,
        max: 10,
    };
    let src_cols = [col];
    let from_src = RuleInputRefV1::Source(0);
    let from_node = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
    let node_in = [InputContract {
        column: col,
        permitted: &from_src,
    }];
    let sink_in = [InputContract {
        column: col,
        permitted: &from_node,
    }];
    let node_cols = [NodeColumns {
        node_id: "n",
        descriptor: &group.nodes[0].schema,
        inputs: &node_in,
        outputs: &src_cols,
    }];
    let sink_cols = [
        SinkColumns {
            descriptor: &group.sinks[0].adapter,
            inputs: &sink_in,
        },
        SinkColumns {
            descriptor: &group.sinks[1].adapter,
            inputs: &sink_in,
        },
    ];
    let group_cols = [GroupColumns {
        group_id: "g",
        source: &group.source,
        source_columns: &src_cols,
        nodes: &node_cols,
        sinks: &sink_cols,
    }];
    let req = [
        RequiredSettlement {
            id: "left",
            group_id: "g",
            read_point: "rp",
        },
        RequiredSettlement {
            id: "right",
            group_id: "g",
            read_point: "rp",
        },
    ];
    let terms = [
        ResolvedSettlement {
            adapter: &group.sinks[0].adapter,
            id: "left",
            read_point: "rp",
            writes: &["a"],
            must_be_unmodified: &[],
        },
        ResolvedSettlement {
            adapter: &group.sinks[1].adapter,
            id: "right",
            read_point: "rp",
            writes: &["b"],
            must_be_unmodified: &[],
        },
    ];
    let settle_groups = [SettlementGroup {
        group_id: "g",
        terminals: &terms,
    }];
    let node_res = [NodeResourceBound {
        node_id: "n",
        instance_id: "i",
        batches: 2,
        input_per_call: 2048,
        request_per_call: 8192,
        output_per_call: 176,
        fuel_per_call: 10,
        work_per_call: 10,
        instance_call_limit: 2,
    }];
    let res_groups = [GroupResourceBound {
        group_id: "g",
        nodes: &node_res,
        other_work: 4,
        original_events: 2,
        live_bytes: 128,
    }];
    let usage = LogicalUsage {
        calls: 4,
        input_bytes: 8192,
        request_bytes: 32768,
        output_bytes: 1024,
        fuel: 40,
        work: 40,
        live_bytes: 512,
        original_events: 4,
    };
    let make_contracts = || CompileContracts {
        columns: &group_cols,
        max_columns: 8,
        required: &req,
        settlements: &settle_groups,
        ordered_writes: &[],
        settlement_limits: SettlementLimits {
            terminals: 2,
            scope_atoms: 2,
            ordered_permissions: 0,
            comparisons: 4,
        },
        resources: &res_groups,
        persistent_live_bytes: 64,
    };

    let compiled = compile_candidate(&wire, wire_bounds, &limits, usage, make_contracts()).unwrap();
    let borrowed =
        compile_borrowed_candidate(&plan, &wire, wire_bounds, &limits, usage, make_contracts())
            .unwrap();
    let wires = nodes(&group);
    let col_specs = specs();
    let terminals = [0, 1].map(|index| TerminalSpec {
        descriptor: &group.sinks[index].adapter,
        columns: &[TerminalColumn { min: 0, max: 10 }],
    });

    // 1. Public CompiledCandidate::stage_serial_group succeeds and out-of-bounds index fails closed.
    {
        let mut budget = Ledger::default();
        let mut source = Source(false, vec![5, 7]);
        let mut runner = Projection {
            fail_second: false,
            replay_first: false,
            first_trace: String::new(),
            visits: 0,
        };
        let mut sink = PrivateSink::default();
        compiled
            .stage_serial_group(
                0,
                inputs(&wires, &col_specs),
                SerialStage {
                    binding: BINDING,
                    sites: &[site(&group)],
                    source: &mut source,
                    runner: &mut runner,
                    terminals: &terminals,
                    limits: TerminalGroupLimits {
                        max_rows: 2,
                        max_terminals: 2,
                        max_columns: 2,
                        live_bytes: 128,
                    },
                    sink: &mut sink,
                },
                &mut budget,
                &mut Running,
            )
            .unwrap();
        assert_eq!(sink.0, ["left", "right"]);
        assert_eq!(budget.releases, 1);
        assert!(!budget.held);
    }

    // 2. Public BorrowedCandidate::stage_serial_group releases budget when SinkPort::stage errors.
    {
        let mut budget = Ledger::default();
        let mut source = Source(false, vec![5, 7]);
        let mut runner = Projection {
            fail_second: false,
            replay_first: false,
            first_trace: String::new(),
            visits: 0,
        };
        let mut failing_sink = FailingSecondSink(0);
        let err = borrowed.stage_serial_group(
            0,
            inputs(&wires, &col_specs),
            SerialStage {
                binding: BINDING,
                sites: &[site(&group)],
                source: &mut source,
                runner: &mut runner,
                terminals: &terminals,
                limits: TerminalGroupLimits {
                    max_rows: 2,
                    max_terminals: 2,
                    max_columns: 2,
                    live_bytes: 128,
                },
                sink: &mut failing_sink,
            },
            &mut budget,
            &mut Running,
        );
        assert_eq!(err, Err(PortError::Unavailable));
        assert_eq!(failing_sink.0, 2);
        assert_eq!(budget.releases, 1);
        assert!(!budget.held);
    }
}
