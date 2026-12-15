use super::*;
use crate::{
    ColumnSpec, ColumnWidth, GroupPreparationLimits, GroupReferenceCounts, LogicalUsage,
    TerminalColumn, WireEnvelopeFixed, WireNode,
    rule_plan::{RuleBatchLimitsV1, RuleDescriptorRefV1, RuleInputRefV1},
    schedule::build_schedule,
};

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
}

impl LogicalBudgetPort for Ledger {
    type Reservation = u64;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<u64, PortError> {
        assert!(!self.held);
        self.held = true;
        Ok(upper.live_bytes)
    }

    fn release(&mut self, reservation: u64) {
        assert!(self.held);
        assert_eq!(reservation, 128);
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

struct Source(bool);

impl SourcePort for Source {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        _: &RuleDescriptorRefV1,
        _: usize,
        _: usize,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(binding, &BINDING);
        assert!(!self.0);
        self.0 = true;
        FrozenRows::try_new(2, vec![vec![5, 7]], 2, 1)
    }
}

// Identity projection only. No Worker or fuel evidence is simulated.
struct Projection {
    fail_second: bool,
    visits: usize,
}

impl SerialNodeRunner<Ledger> for Projection {
    fn run_node(
        &mut self,
        budget: &mut Ledger,
        binding: &ExecutionBinding,
        _: &RuleNodeV1,
        batch: BatchRange,
        inputs: &[&[u64]],
        _: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        assert!(budget.held);
        assert_eq!(binding, &BINDING);
        assert_eq!(batch.first as usize, self.visits);
        self.visits += 1;
        if self.fail_second && self.visits == 2 {
            return Err(PortError::Unavailable);
        }
        FrozenRows::try_new(1, vec![inputs[0].to_vec()], 1, 1)
    }
}

#[derive(Default)]
struct PrivateSink(Vec<String>);

impl SinkPort for PrivateSink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding, &BINDING);
        assert_eq!(rows.column(0), Some(&[5, 7][..]));
        self.0.push(sink.id.clone());
        Ok(())
    }
}

#[test]
fn only_complete_groups_reach_the_private_sink_in_plan_order() {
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
                input_bytes: 100,
                request_bytes: 100,
                output_bytes: 100,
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
    let specs = [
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
    ];
    let nodes = [WireNode {
        node_id: "n",
        input_columns: &[ColumnWidth::Source(0)],
        output_values_bytes: 2,
        fixed: WireEnvelopeFixed {
            input: 0,
            request: 0,
            output: 0,
        },
        limits: &group.nodes[0].batch_limits,
    }];
    for (wrong_order, fail_second) in [(true, false), (false, true), (false, false)] {
        let mut budget = Ledger::default();
        let mut source = Source(false);
        let mut runner = Projection {
            fail_second,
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
            source: &mut source,
            runner: &mut runner,
            budget: &mut budget,
            terminals: &terminals,
            limits: TerminalGroupLimits {
                max_rows: 2,
                max_terminals: 2,
                max_columns: 2,
                live_bytes: 128,
            },
            sink: &mut sink,
        };
        let inputs = SerialGroupInputs {
            nodes: &nodes,
            specs: &specs,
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
        };
        let result = stage_group(&group, &schedule, inputs, host, &mut Running);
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
