use super::*;
use crate::{
    ColumnSpec, ColumnWidth, GroupPreparationLimits, GroupReferenceCounts, LogicalUsage,
    TerminalColumn, WireEnvelopeFixed, WireNode,
    rule_plan::{RuleBatchLimitsV1, RuleDescriptorRefV1, RuleInputRefV1},
    schedule::build_schedule,
};

use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1,
};

struct Scratch;

impl CanonicalCborAllocator for Scratch {
    type Charge = ();

    fn reserve(&self, bytes: usize) -> Result<(), CanonicalCborStreamError> {
        if bytes > 65536 {
            return Err(CanonicalCborStreamError::ResourceLimited("test scratch"));
        }
        Ok(())
    }
}

struct Running;

impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

#[derive(Default)]
struct Ledger {
    held: bool,
    releases: usize,
    empty: bool,
}

impl LogicalBudgetPort for Ledger {
    type Reservation = u64;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<u64, PortError> {
        assert!(!self.held);
        assert_eq!(upper.live_bytes, if self.empty { 96 } else { 128 });
        self.held = true;
        Ok(upper.live_bytes)
    }

    fn release(&mut self, reservation: u64) {
        assert!(self.held);
        assert_eq!(reservation, if self.empty { 96 } else { 128 });
        self.held = false;
        self.releases += 1;
    }

    fn settle(&mut self, _: u64, _: LogicalUsage) -> Result<(), PortError> {
        panic!("terminal memory is released, never counted as execution");
    }
}

const BINDING: ExecutionBinding = ExecutionBinding {
    execution: [1; 32],
    plan: [2; 32],
    candidate_read_point: [3; 32],
};

struct Source(bool, Vec<u64>);

impl SourcePort for Source {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        _: &RuleDescriptorRefV1,
        _: usize,
        _: usize,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(binding.execution, BINDING.execution);
        assert_eq!(binding.plan, BINDING.plan);
        assert!(!self.0);
        self.0 = true;
        FrozenRows::try_new(self.1.len(), vec![std::mem::take(&mut self.1)], 2, 1)
    }
}

// Identity projection only. No Worker or fuel evidence is simulated.
struct Projection {
    fail_second: bool,
    replay_first: bool,
    first_trace: String,
    visits: usize,
}

impl SerialNodeRunner<Ledger> for Projection {
    fn run_node(
        &mut self,
        budget: &mut Ledger,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        assert!(budget.held);
        let binding = site.binding;
        assert_eq!(site.node.node_id, "n");
        assert_eq!(site.outputs, &[(0, 10)]);
        let read_point = if site.group_id == "g" {
            [3; 32]
        } else {
            [4; 32]
        };
        assert_eq!(binding.candidate_read_point, read_point);
        assert_eq!(binding.execution, BINDING.execution);
        assert_eq!(binding.plan, BINDING.plan);
        assert_eq!(batch.first as usize, self.visits);
        self.visits += 1;
        if self.fail_second && self.visits == 2 {
            return Err(PortError::Unavailable);
        }
        let mut context = CanonicalCborStreamContextV1::new(
            &Scratch,
            CanonicalCborWorkV1 {
                visits_remaining: 100_000,
                bytes_remaining: 100_000,
                max_depth: 64,
                max_map_keys: 128,
                max_key_bytes: 1024,
            },
            || false,
        );
        let call = site.prepare(batch, inputs, &mut context, cancellation)?;
        let mut trace = &call.request().trace_id;
        if self.first_trace.is_empty() {
            self.first_trace.clone_from(trace);
        } else if self.replay_first && site.group_id == "second" && batch.first == 0 {
            // Same ordinal and legal values, but a trace from the prior group.
            assert_ne!(*trace, self.first_trace);
            trace = &self.first_trace;
        }
        // One-row SDK envelope. The oracle projects its single input unchanged.
        assert_eq!(batch.rows, 1);
        assert!(batch.first < 24 && inputs[0][0] < 24);
        let mut raw = b"\xa5inew_state\xf6geffects\x80eemits\x81\xa2dkind".to_vec();
        raw.extend_from_slice(b"vruntime.rule_result.v1gpayload\x83\x01\x78\x40");
        raw.extend_from_slice(trace.as_bytes());
        raw.extend_from_slice(&[0x81, 0x82, batch.first as u8, 0x81, inputs[0][0] as u8]);
        raw.extend_from_slice(b"ntick_lifecycle\xf6loutput_bytes\x00");
        call.into_columns(&raw, cancellation)
    }
}

#[derive(Default)]
struct PrivateSink(Vec<String>, Vec<u64>);

impl SinkPort for PrivateSink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding.execution, BINDING.execution);
        assert_eq!(binding.plan, BINDING.plan);
        let first_group = self.0.len() < 2;
        let expected = if first_group { [5, 7] } else { [6, 8] };
        assert_eq!(
            binding.candidate_read_point,
            if first_group { [3; 32] } else { [4; 32] }
        );
        assert_eq!(rows.column(0), Some(&expected[..]));
        self.1 = rows.column(0).unwrap().iter().map(|x| x + 1).collect();
        self.0.push(sink.id.clone());
        Ok(())
    }
}

fn fixture() -> (RuleGroupV1, ConsumerSchedule) {
    let descriptor = |id: &str| RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [4; 32],
    };
    let sink = |id| RuleSinkV1 {
        adapter: descriptor(id),
        inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
    };
    let group = RuleGroupV1 {
        group_id: "g".into(),
        source: descriptor("source"),
        max_rows: 2,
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
            schema: descriptor("schema"),
            inputs: vec![RuleInputRefV1::Source(0)],
            batch_limits: RuleBatchLimitsV1 {
                rows: 1,
                input_bytes: 2048,
                request_bytes: 8192,
                output_bytes: 176,
                batches: 2,
            },
        }],
        sinks: vec![sink("left"), sink("right")],
    };
    let counts = GroupReferenceCounts {
        source: vec![1],
        outputs: vec![vec![2]],
    };
    let schedule = build_schedule(&group, &counts, 3).unwrap();
    (group, schedule)
}

fn specs() -> [ColumnSpec<'static>; 2] {
    [
        ColumnSpec {
            min: 0,
            max: 10,
            consumers: &[0],
        },
        ColumnSpec {
            min: 0,
            max: 10,
            consumers: &[1, 2],
        },
    ]
}

fn nodes(group: &RuleGroupV1) -> [WireNode<'_>; 1] {
    [WireNode {
        node_id: "n",
        input_columns: &[ColumnWidth::Source(0)],
        output_values_bytes: 2,
        fixed: WireEnvelopeFixed {
            input: 1024,
            request: 1024,
            output: 171,
        },
        limits: &group.nodes[0].batch_limits,
    }]
}

fn site(group: &RuleGroupV1) -> SerialCallSite<'_> {
    SerialCallSite {
        binding: BINDING,
        group_id: &group.group_id,
        node: &group.nodes[0],
        time: 12,
        journal_height: 41,
        world_config_hash: [5; 32],
        wasm: vec![0, 1].into(),
        module_limits: &oasis7_wasm_abi::ModuleLimits {
            max_mem_bytes: 65536,
            max_gas: 10,
            max_call_rate: 4,
            max_output_bytes: 176,
            max_effects: 0,
            max_emits: 1,
        },
        effective: &group.nodes[0].batch_limits,
        outputs: &[(0, 10)],
        bounds: crate::rule_plan::RuleWireBoundsV1 {
            max_items: 1024,
            max_bytes: 8192,
        },
    }
}

#[test]
fn only_complete_groups_reach_the_private_sink_in_plan_order() {
    let (group, schedule) = fixture();
    let nodes = nodes(&group);
    let specs = specs();
    for (wrong_order, fail_second) in [(true, false), (false, true), (false, false)] {
        let mut budget = Ledger::default();
        let mut source = Source(false, vec![5, 7]);
        let mut runner = Projection {
            fail_second,
            replay_first: false,
            first_trace: String::new(),
            visits: 0,
        };
        let mut sink = PrivateSink::default();
        let mut terminals = [0, 1].map(|index| TerminalSpec {
            descriptor: &group.sinks[index].adapter,
            columns: &[TerminalColumn { min: 0, max: 10 }],
        });
        if wrong_order {
            terminals.swap(0, 1);
        }
        let host = SerialStage {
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
        let inputs = inputs(&nodes, &specs);
        let result = stage_group(&group, &schedule, inputs, host, &mut budget, &mut Running);
        assert!(!budget.held);
        if wrong_order {
            assert_eq!(result, Err(PortError::InvalidData));
            assert!(!source.0 && sink.0.is_empty());
            assert_eq!(budget.releases, 0);
            assert_eq!(runner.visits, 0);
        } else {
            assert!(source.0);
            assert_eq!(runner.visits, 2);
            assert_eq!(budget.releases, 1);
            if fail_second {
                assert_eq!(result, Err(PortError::Unavailable));
                assert!(sink.0.is_empty());
            } else {
                result.unwrap();
                assert_eq!(sink.0, ["left", "right"]);
            }
        }
    }
}

fn inputs<'a>(nodes: &'a [WireNode<'a>], specs: &'a [ColumnSpec<'a>]) -> SerialGroupInputs<'a> {
    SerialGroupInputs {
        nodes,
        specs,
        preparation: GroupPreparationLimits {
            max_rows: 2,
            columns: 1,
            live_bytes: 256,
            planning_work: 64,
            max_batches: 2,
        },
        max_nodes: 1,
        max_columns: 2,
        max_positions: 3,
        arena_bytes: 256,
    }
}

struct Host<'a> {
    source: Source,
    runner: Projection,
    sink: PrivateSink,
    sites: [SerialCallSite<'a>; 2],
    nodes: [WireNode<'a>; 1],
    specs: [ColumnSpec<'a>; 2],
    terminals: [TerminalSpec<'a>; 2],
    change_plan: bool,
    fail_late: bool,
    entered: usize,
}

impl SerialPlanHost<Ledger> for Host<'_> {
    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        _: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'a>, SerialStage<'a, Ledger>), PortError> {
        assert_eq!(index, self.entered);
        self.entered += 1;
        let mut binding = BINDING;
        if index == 1 {
            assert_eq!(group.group_id, "second");
            assert_eq!(self.sink.0, ["left", "right"]);
            self.source = Source(false, self.sink.1.clone());
            self.runner.visits = 0;
            self.runner.fail_second = self.fail_late;
            binding.candidate_read_point = [4; 32];
            if self.change_plan {
                binding.plan = [0; 32];
            }
        } else {
            assert_eq!(group.group_id, "g");
        }
        self.sites[index].binding = binding;
        let stage = SerialStage {
            binding,
            sites: &self.sites[index..=index],
            source: &mut self.source,
            runner: &mut self.runner,
            terminals: &self.terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 2,
                max_columns: 2,
                live_bytes: 128,
            },
            sink: &mut self.sink,
        };
        Ok((inputs(&self.nodes, &self.specs), stage))
    }
}

#[test]
fn later_groups_read_private_results_and_cannot_switch_plans() {
    let (first, a) = fixture();
    let (mut second, b) = fixture();
    second.group_id = "second".into();
    let groups = [first, second];
    let schedules = [a, b];
    for case in 0..7 {
        let fail_second = case == 0;
        let change_plan = case == 1;
        let fail_late = case == 2;
        let mut host = Host {
            source: Source(false, vec![5, 7]),
            runner: Projection {
                fail_second,
                replay_first: false,
                first_trace: String::new(),
                visits: 0,
            },
            sink: PrivateSink::default(),
            sites: [site(&groups[0]), site(&groups[1])],
            nodes: nodes(&groups[0]),
            specs: specs(),
            terminals: [0, 1].map(|index| TerminalSpec {
                descriptor: &groups[0].sinks[index].adapter,
                columns: &[TerminalColumn { min: 0, max: 10 }],
            }),
            change_plan,
            fail_late,
            entered: 0,
        };
        if case == 3 {
            host.sites[1].world_config_hash = [9; 32];
        } else if case == 4 {
            host.sites[1].time += 1;
        }
        host.runner.replay_first = case == 6;
        let mut budget = Ledger::default();
        let result = stage_plan(
            &groups,
            &schedules,
            &BINDING,
            &mut host,
            &mut budget,
            &mut Running,
        );
        assert!(!budget.held);
        if fail_second {
            assert_eq!(result, Err(PortError::Unavailable));
            assert_eq!(host.entered, 1);
            assert!(host.sink.0.is_empty());
        } else if change_plan || matches!(case, 3 | 4) {
            assert_eq!(result, Err(PortError::InvalidData));
            assert_eq!(host.entered, 2);
            assert!(!host.source.0);
            assert_eq!(host.sink.0.len(), 2);
            assert_eq!(budget.releases, 1);
        } else if fail_late || case == 6 {
            if fail_late {
                assert_eq!(result, Err(PortError::Unavailable));
            } else {
                assert_eq!(result, Err(PortError::InvalidData));
                assert_eq!(host.runner.visits, 1);
            }
            assert_eq!(host.entered, 2);
            assert_eq!(host.sink.0, ["left", "right"]);
            assert_eq!(host.sink.1, [6, 8]);
            assert_eq!(budget.releases, 2);
        } else {
            result.unwrap();
            assert_eq!(host.sink.0, ["left", "right", "left", "right"]);
            assert_eq!(host.sink.1, [7, 9]);
            assert_eq!(budget.releases, 2);
        }
    }
}

#[test]
fn empty_sources_still_require_the_complete_site_projection() {
    let (mut group, _) = fixture();
    let mut next = group.nodes[0].clone();
    next.node_id = "next".into();
    next.instance_id = "i2".into();
    group.nodes.push(next);
    group.sinks[1].inputs = vec![RuleInputRefV1::EarlierNode { node: 1, column: 0 }];
    let counts = GroupReferenceCounts {
        source: vec![2],
        outputs: vec![vec![1], vec![1]],
    };
    let schedule = build_schedule(&group, &counts, 4).unwrap();
    let mut different = group.nodes[0].clone();
    different.instance_id = "another-instance".into();
    let mut tighter = group.nodes[0].batch_limits.clone();
    tighter.request_bytes -= 1;
    let [first] = nodes(&group);
    let [next] = nodes(&group);
    let mut wires = [first, next];
    wires[1].node_id = "next";
    let specs = [
        ColumnSpec {
            consumers: &[0, 1],
            min: 0,
            max: 10,
        },
        ColumnSpec {
            consumers: &[2],
            min: 0,
            max: 10,
        },
        ColumnSpec {
            consumers: &[3],
            min: 0,
            max: 10,
        },
    ];
    let zero_mem_limits = oasis7_wasm_abi::ModuleLimits {
        max_mem_bytes: 0,
        max_gas: 10,
        max_call_rate: 4,
        max_output_bytes: 176,
        max_effects: 0,
        max_emits: 1,
    };
    let terminals = [0, 1].map(|index| TerminalSpec {
        descriptor: &group.sinks[index].adapter,
        columns: &[TerminalColumn { min: 0, max: 10 }],
    });
    let inverted_terminals = [
        TerminalSpec {
            descriptor: &group.sinks[0].adapter,
            columns: &[TerminalColumn { min: 11, max: 10 }],
        },
        TerminalSpec {
            descriptor: &group.sinks[1].adapter,
            columns: &[TerminalColumn { min: 0, max: 10 }],
        },
    ];
    let narrow_terminals = [
        TerminalSpec {
            descriptor: &group.sinks[0].adapter,
            columns: &[TerminalColumn { min: 1, max: 10 }],
        },
        TerminalSpec {
            descriptor: &group.sinks[1].adapter,
            columns: &[TerminalColumn { min: 0, max: 10 }],
        },
    ];
    for case in 0..=12 {
        let mut sites = [site(&group), site(&group)];
        sites[1].node = &group.nodes[1];
        match case {
            0 => sites[0].wasm = Vec::new().into(),
            1 => sites[0].binding.candidate_read_point = [9; 32],
            2 => sites[0].group_id = "different",
            3 => sites[0].node = &different,
            4 => sites[0].effective = &tighter,
            5 => sites[0].outputs = &[(0, 11)],
            7 => sites[1].journal_height += 1,
            9 => sites[0].module_limits = &zero_mem_limits,
            6 | 8 | 10 | 11 | 12 => {}
            _ => unreachable!(),
        }
        let mut source = Source(false, Vec::new());
        let mut budget = Ledger {
            empty: true,
            ..Default::default()
        };
        let mut runner = Projection {
            fail_second: false,
            replay_first: false,
            first_trace: String::new(),
            visits: 0,
        };
        let mut sink = PrivateSink::default();
        let active_terminals = match case {
            10 => &inverted_terminals,
            11 => &narrow_terminals,
            _ => &terminals,
        };
        let host = SerialStage {
            binding: BINDING,
            sites: if case == 6 { &[] } else { &sites },
            source: &mut source,
            runner: &mut runner,
            terminals: active_terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 2,
                max_columns: if case == 12 { 1 } else { 2 },
                live_bytes: 128,
            },
            sink: &mut sink,
        };
        let result = stage_group(
            &group,
            &schedule,
            SerialGroupInputs {
                max_columns: 3,
                max_nodes: 2,
                max_positions: 4,
                ..inputs(&wires, &specs)
            },
            host,
            &mut budget,
            &mut Running,
        );
        if case == 8 {
            result.unwrap();
            assert!(source.0);
            assert_eq!(budget.releases, 1);
        } else if case == 12 {
            assert_eq!(result, Err(PortError::Limit));
            assert!(!source.0);
            assert_eq!(budget.releases, 0);
        } else {
            assert_eq!(result, Err(PortError::InvalidData));
            assert!(!source.0);
            assert_eq!(budget.releases, 0);
        }
        assert_eq!(runner.visits, 0);
        assert!(sink.0.is_empty());
        assert!(!budget.held);
    }
}

mod retained;
