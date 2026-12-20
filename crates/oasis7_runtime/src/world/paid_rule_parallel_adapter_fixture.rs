//! Shared real-process worker and multi-node DAG fixtures for
//! [`PaidParallelRuleRunner`] tests (#9174).

use super::super::*;
use crate::world::paged_actions::{
    raw_command_worker_tests::{binary, install},
    tests::work,
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError, ModuleEmit,
    ModuleLimits, ModuleOutput, encode_canonical_cbor,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
        RulePlanLimitsV1, RulePlanV1, RuleSinkV1, RuleWireBoundsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_orchestrator::{
    ColumnContract, ColumnSpec, ColumnWidth, CompileContracts, CompiledCandidate, ExecutionBinding,
    FrozenRows, GroupColumns, GroupPreparationLimits, GroupResourceBound, InputContract,
    NodeColumns, NodeResourceBound, ParallelLimits, ParallelPlanHost, ParallelStage,
    RequiredSettlement, ResolvedSettlement, SerialGroupInputs, SerialPlanHost, SerialStage,
    SettlementGroup, SettlementLimits, SinkColumns, SinkPort, SourcePort, TerminalColumn,
    TerminalGroupLimits, TerminalSpec, WireEnvelopeFixed, WireNode, canonical_head_len,
    compile_candidate,
};
use oasis7_world_state::control_page_cbor::ControlBudgetFloor;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

use crate::world::paid_rule_budget_scope::runtime_adapter::PaidSerialRuleRunner;

pub(super) const BINDING: ExecutionBinding = ExecutionBinding {
    execution: [0x21; 32],
    plan: [0x22; 32],
    candidate_read_point: [0x23; 32],
};

pub(super) fn with_installed_worker(test: impl FnOnce(&MemoryBudget, &File)) {
    static WORKER_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = WORKER_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (file, len) = binary();
    let total = len + (3 << 30);
    let memory = MemoryBudget::new(total, 0).unwrap();
    let worker = install(file, len, &memory);
    let installed = memory.used();
    test(&memory, &worker.file);
    assert_eq!(memory.used(), installed);
    drop(worker);
    assert_eq!(memory.used(), 0);
}

pub(super) fn raw_worker_with_wall<'a>(
    executable: WorkerExecutableV1<'a>,
    stop: &'a AtomicBool,
    wall_time_ms: u64,
) -> RawCommandWorker<'a> {
    RawCommandWorker {
        executable,
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2048,
            wall_time_ms,
        },
        cancelled: stop,
        maximum_owned: 1 << 20,
    }
}

pub(super) fn assert_all_pids_reaped_and_tempdirs_cleaned(pids: &[u32]) {
    for &pid in pids {
        assert!(
            !Path::new(&format!("/proc/{pid}")).exists(),
            "child worker pid {pid} was not reaped"
        );
    }
    let prefix = format!("oasis7-spawned-worker-{}-", std::process::id());
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            if let Some(name) = entry.file_name().to_str() {
                assert!(
                    !name.starts_with(&prefix),
                    "leaked spawned worker tempdir: {name}"
                );
            }
        }
    }
}

pub(super) struct Running;
impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

struct ProbeAlloc<'a>(&'a MemoryBudget);
impl CanonicalCborAllocator for ProbeAlloc<'_> {
    type Charge = MemoryReservation;
    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.0
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("probe"))
    }
}

#[derive(Clone, Copy)]
pub(super) enum ParallelGuestBehavior {
    UnaryAdd { delta: u8, burn_iters: u32 },
    UnaryAddTrapOnBatch1 { delta: u8, burn_iters: u32 },
    BinaryAdd { delta: u8, burn_iters: u32 },
    TrapAfter { burn_iters: u32 },
    InfiniteSpin,
}

fn desc(id: &str) -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: id.into(),
        version: "1".into(),
        hash: [0x44; 32],
    }
}

fn wire_bounds() -> RuleWireBoundsV1 {
    RuleWireBoundsV1 {
        max_bytes: 16_384,
        max_items: 2048,
    }
}

fn build_parallel_guest_wasm(
    node_id: &str,
    arity: usize,
    max_gas: u64,
    behavior: ParallelGuestBehavior,
) -> Arc<[u8]> {
    let probe_mem = MemoryBudget::new(4 << 20, 0).unwrap();
    let alloc = ProbeAlloc(&probe_mem);
    let batch_limits = RuleBatchLimitsV1 {
        rows: 1,
        input_bytes: 4096,
        request_bytes: 32_768,
        output_bytes: 1024,
        batches: 4,
    };
    let module_limits = ModuleLimits {
        max_mem_bytes: 16 << 20,
        max_gas,
        max_call_rate: 8,
        max_output_bytes: 1024,
        max_effects: 0,
        max_emits: 1,
    };
    let inputs = (0..arity)
        .map(|i| RuleInputRefV1::Source(i as u64))
        .collect::<Vec<_>>();
    let probe_node = RuleNodeV1 {
        node_id: node_id.into(),
        system_id: "sys.parallel".into(),
        instance_id: format!("inst.{node_id}"),
        module_id: format!("mod.{node_id}"),
        module_version: "1.0.0".into(),
        module_manifest_hash: [0x11; 32],
        wasm_hash: [0x55; 32],
        interface_version: "wasm-1".into(),
        metering_schedule_hash: [0x33; 32],
        schema: desc("node"),
        inputs,
        batch_limits: batch_limits.clone(),
    };
    let site = SerialCallSite {
        binding: BINDING,
        group_id: "g0",
        node: &probe_node,
        time: 7,
        journal_height: 8,
        world_config_hash: [9; 32],
        wasm: Arc::from(&b"\x01"[..]),
        module_limits: &module_limits,
        effective: &batch_limits,
        outputs: &[(0, 23)],
        bounds: wire_bounds(),
    };

    let prep = |first: u64, vals: &[u64]| {
        let slices = vals
            .iter()
            .map(std::slice::from_ref)
            .collect::<Vec<&[u64]>>();
        let mut stream = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
        site.prepare(
            BatchRange { first, rows: 1 },
            &slices,
            &mut stream,
            &mut Running,
        )
        .unwrap()
    };

    let base_vals = if arity == 1 { vec![3] } else { vec![3, 5] };
    let alt0_vals = if arity == 1 { vec![4] } else { vec![4, 5] };
    let alt1_vals = if arity == 1 { vec![3] } else { vec![3, 6] };

    let c_r0 = prep(0, &base_vals);
    let c_r1 = prep(1, &base_vals);
    let c_v0 = prep(0, &alt0_vals);
    let c_v1 = prep(0, &alt1_vals);

    let req0 = c_r0.request();
    let trace_in_offset = req0
        .input
        .windows(64)
        .position(|s| s == req0.trace_id.as_bytes())
        .unwrap();
    let ord_in_offset = (0..req0.input.len())
        .filter(|&i| !(trace_in_offset..trace_in_offset + 64).contains(&i))
        .find(|&i| req0.input[i] == 0 && c_r1.request().input[i] == 1)
        .unwrap();
    let val0_in_offset = (0..req0.input.len())
        .filter(|&i| !(trace_in_offset..trace_in_offset + 64).contains(&i))
        .find(|&i| req0.input[i] == 3 && c_v0.request().input[i] == 4)
        .unwrap();
    let val1_in_offset = if arity == 2 {
        (0..req0.input.len())
            .filter(|&i| !(trace_in_offset..trace_in_offset + 64).contains(&i))
            .find(|&i| req0.input[i] == 5 && c_v1.request().input[i] == 6)
            .unwrap()
    } else {
        val0_in_offset
    };

    let trace_placeholder = "x".repeat(64);
    let mk_tpl = |ord: u64, val: u64| {
        encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: json!([1, trace_placeholder, [[ord, [val]]]]),
            }],
        })
        .unwrap()
    };
    let tpl_0_5 = mk_tpl(0, 5);
    let tpl_1_5 = mk_tpl(1, 5);
    let tpl_0_6 = mk_tpl(0, 6);

    let trace_out_target = 16
        + tpl_0_5
            .windows(64)
            .position(|s| s == trace_placeholder.as_bytes())
            .unwrap();
    let ord_out_target = 16
        + (0..tpl_0_5.len())
            .find(|&i| tpl_0_5[i] != tpl_1_5[i])
            .unwrap();
    let val_out_target = 16
        + (0..tpl_0_5.len())
            .find(|&i| tpl_0_5[i] != tpl_0_6[i])
            .unwrap();
    let escaped = tpl_0_5
        .iter()
        .map(|b| format!("\\{b:02x}"))
        .collect::<String>();

    let burn_wat = |iters: u32| {
        if iters == 0 {
            String::new()
        } else {
            format!(
                "i32.const {iters} local.set 2 \
                 (block $done (loop $spin \
                     local.get 2 i32.eqz br_if $done \
                     local.get 2 i32.const 1 i32.sub local.set 2 \
                     br $spin))"
            )
        }
    };

    let op = match behavior {
        ParallelGuestBehavior::UnaryAdd { delta, burn_iters } => format!(
            "{} \
             i32.const {trace_out_target} local.get 0 i32.const {trace_in_offset} i32.add i32.const 64 memory.copy \
             i32.const {ord_out_target} local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u i32.store8 \
             i32.const {val_out_target} local.get 0 i32.const {val0_in_offset} i32.add i32.load8_u i32.const {delta} i32.add i32.store8",
            burn_wat(burn_iters)
        ),
        ParallelGuestBehavior::UnaryAddTrapOnBatch1 { delta, burn_iters } => format!(
            "{} \
             local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u (if (then unreachable)) \
             i32.const {trace_out_target} local.get 0 i32.const {trace_in_offset} i32.add i32.const 64 memory.copy \
             i32.const {ord_out_target} local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u i32.store8 \
             i32.const {val_out_target} local.get 0 i32.const {val0_in_offset} i32.add i32.load8_u i32.const {delta} i32.add i32.store8",
            burn_wat(burn_iters)
        ),
        ParallelGuestBehavior::BinaryAdd { delta, burn_iters } => format!(
            "{} \
             i32.const {trace_out_target} local.get 0 i32.const {trace_in_offset} i32.add i32.const 64 memory.copy \
             i32.const {ord_out_target} local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u i32.store8 \
             i32.const {val_out_target} \
                 local.get 0 i32.const {val0_in_offset} i32.add i32.load8_u \
                 local.get 0 i32.const {val1_in_offset} i32.add i32.load8_u i32.add \
                 i32.const {delta} i32.add \
             i32.store8",
            burn_wat(burn_iters)
        ),
        ParallelGuestBehavior::TrapAfter { burn_iters } => {
            format!("{} unreachable", burn_wat(burn_iters))
        }
        ParallelGuestBehavior::InfiniteSpin => "(loop $forever br $forever) unreachable".into(),
    };

    let wat = format!(
        r#"(module (memory (export "memory") 1 1)
        (data (i32.const 16) "{escaped}")
        (func (export "alloc") (param i32) (result i32) i32.const 4096)
        (func (export "call") (param i32 i32) (result i32 i32) (local i32)
            {op}
            i32.const 16 i32.const {}))"#,
        tpl_0_5.len()
    );
    Arc::from(wat.into_bytes())
}

pub(super) struct DiamondNodeSpec<'a> {
    pub node_id: &'a str,
    pub inputs: Vec<RuleInputRefV1>,
    pub max_gas: u64,
    pub behavior: ParallelGuestBehavior,
}

pub(super) struct MultiNodePlanFixture {
    pub compiled: CompiledCandidate,
    pub wasms: Vec<Arc<[u8]>>,
    pub module_limits: Vec<ModuleLimits>,
    pub rows: u64,
}

impl MultiNodePlanFixture {
    pub(super) fn build(specs: Vec<DiamondNodeSpec<'_>>, sink_from_node: u64, rows: u64) -> Self {
        let batch_limits = RuleBatchLimitsV1 {
            rows: 1,
            input_bytes: 4096,
            request_bytes: 32_768,
            output_bytes: 1024,
            batches: rows,
        };
        let mut wasms = Vec::new();
        let mut module_limits = Vec::new();
        let mut rule_nodes = Vec::new();

        for spec in &specs {
            let wasm = build_parallel_guest_wasm(
                spec.node_id,
                spec.inputs.len(),
                spec.max_gas,
                spec.behavior,
            );
            let wasm_hash: [u8; 32] = Sha256::digest(&wasm).into();
            let m_lim = ModuleLimits {
                max_mem_bytes: 16 << 20,
                max_gas: spec.max_gas,
                max_call_rate: 8,
                max_output_bytes: 1024,
                max_effects: 0,
                max_emits: 1,
            };
            rule_nodes.push(RuleNodeV1 {
                node_id: spec.node_id.into(),
                system_id: "sys.parallel".into(),
                instance_id: format!("inst.{}", spec.node_id),
                module_id: format!("mod.{}", spec.node_id),
                module_version: "1.0.0".into(),
                module_manifest_hash: [0x11; 32],
                wasm_hash,
                interface_version: "wasm-1".into(),
                metering_schedule_hash: [0x33; 32],
                schema: desc("node"),
                inputs: spec.inputs.clone(),
                batch_limits: batch_limits.clone(),
            });
            wasms.push(wasm);
            module_limits.push(m_lim);
        }

        let total_fuel = specs
            .iter()
            .map(|s| s.max_gas.saturating_mul(rows))
            .fold(20_000_000u64, u64::saturating_add);

        let plan = RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 1,
                nodes: specs.len() as u64,
                edges: 16,
                chain: specs.len() as u64 + 1,
                fanout: 4,
                rows: rows.max(4),
                calls: 32,
                input_bytes: 262_144,
                request_bytes: 1_048_576,
                output_bytes: 65_536,
                fuel: total_fuel,
                work: 262_144,
                live_bytes: 65_536,
                original_events: 8,
            },
            groups: vec![RuleGroupV1 {
                group_id: "g0".into(),
                source: desc("src"),
                max_rows: rows,
                nodes: rule_nodes,
                sinks: vec![RuleSinkV1 {
                    adapter: desc("sink"),
                    inputs: vec![RuleInputRefV1::EarlierNode {
                        node: sink_from_node,
                        column: 0,
                    }],
                }],
            }],
        };

        let wire = encode_rule_plan_v1(&plan, wire_bounds()).unwrap();
        let col = ColumnContract {
            semantic: "val",
            unit: "u",
            min: 0,
            max: 23,
        };
        let out_cols = [col];
        let src_cols = [col];

        let node_input_vecs: Vec<Vec<InputContract<'_>>> = plan.groups[0]
            .nodes
            .iter()
            .map(|n| {
                n.inputs
                    .iter()
                    .map(|r| InputContract {
                        column: col,
                        permitted: r,
                    })
                    .collect()
            })
            .collect();
        let node_desc = desc("node");
        let src_desc = desc("src");
        let sink_desc = desc("sink");
        let node_contracts: Vec<NodeColumns<'_>> = plan.groups[0]
            .nodes
            .iter()
            .zip(&node_input_vecs)
            .map(|(n, ins)| NodeColumns {
                node_id: &n.node_id,
                descriptor: &node_desc,
                inputs: ins.as_slice(),
                outputs: &out_cols,
            })
            .collect();
        let sink_inputs = [InputContract {
            column: col,
            permitted: &plan.groups[0].sinks[0].inputs[0],
        }];
        let sink_contracts = [SinkColumns {
            descriptor: &sink_desc,
            inputs: &sink_inputs,
        }];
        let group_contracts = [GroupColumns {
            group_id: "g0",
            source: &src_desc,
            source_columns: &src_cols,
            nodes: &node_contracts,
            sinks: &sink_contracts,
        }];
        let node_bounds: Vec<NodeResourceBound<'_>> = plan.groups[0]
            .nodes
            .iter()
            .map(|n| NodeResourceBound {
                node_id: &n.node_id,
                instance_id: &n.instance_id,
                batches: rows,
                input_per_call: 4096,
                request_per_call: 32_768,
                output_per_call: 1024,
                fuel_per_call: specs
                    .iter()
                    .find(|s| s.node_id == n.node_id)
                    .unwrap()
                    .max_gas,
                work_per_call: 256,
                instance_call_limit: 8,
            })
            .collect();
        let group_bounds = [GroupResourceBound {
            group_id: "g0",
            nodes: &node_bounds,
            other_work: 256,
            original_events: 2,
            live_bytes: 8192,
        }];
        let req_settlement = [RequiredSettlement {
            id: "settle.s0",
            group_id: "g0",
            read_point: "pre_fifo",
        }];
        let res_settlement = [ResolvedSettlement {
            adapter: &sink_desc,
            id: "settle.s0",
            read_point: "pre_fifo",
            writes: &["parallel_slot"],
            must_be_unmodified: &[],
        }];
        let settle_groups = [SettlementGroup {
            group_id: "g0",
            terminals: &res_settlement,
        }];
        let host_usage = LogicalUsage {
            calls: 32,
            fuel: total_fuel,
            work: 262_144,
            input_bytes: 262_144,
            request_bytes: 1_048_576,
            output_bytes: 65_536,
            live_bytes: 65_536,
            original_events: 8,
        };
        let compiled = compile_candidate(
            &wire,
            wire_bounds(),
            &plan.limits,
            host_usage,
            CompileContracts {
                columns: &group_contracts,
                max_columns: 16,
                required: &req_settlement,
                settlements: &settle_groups,
                ordered_writes: &[],
                settlement_limits: SettlementLimits {
                    terminals: 2,
                    scope_atoms: 2,
                    ordered_permissions: 0,
                    comparisons: 0,
                },
                resources: &group_bounds,
                persistent_live_bytes: 256,
            },
        )
        .unwrap();
        Self {
            compiled,
            wasms,
            module_limits,
            rows,
        }
    }
}

pub(super) struct TestSource(pub Option<Vec<u64>>);
impl SourcePort for TestSource {
    fn freeze(
        &mut self,
        _binding: &ExecutionBinding,
        _source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        let col = self.0.take().unwrap_or_default();
        FrozenRows::try_new(col.len(), vec![col], max_rows, max_columns)
    }
}

#[derive(Default)]
pub(super) struct TestSink(pub Vec<Vec<u64>>);
impl SinkPort for TestSink {
    fn stage(
        &mut self,
        _binding: &ExecutionBinding,
        _sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        self.0.push(rows.column(0).unwrap().to_vec());
        Ok(())
    }
}

pub(super) struct BuiltGroupLayout<'a> {
    pub specs: Vec<ColumnSpec<'a>>,
    pub sites: Vec<SerialCallSite<'a>>,
    pub input_widths: Vec<Vec<ColumnWidth>>,
    pub terminals: Vec<TerminalSpec<'a>>,
}

const OUT_RANGE: [(u64, u64); 1] = [(0, 23)];
const TERM_COLS: [TerminalColumn; 1] = [TerminalColumn { min: 0, max: 23 }];

pub(super) fn build_group_layout(fx: &MultiNodePlanFixture) -> BuiltGroupLayout<'_> {
    let group = &fx.compiled.plan().groups[0];
    let sched = &fx.compiled.schedules()[0];
    let mut specs = vec![ColumnSpec {
        consumers: sched.source(0).unwrap(),
        min: 0,
        max: 23,
    }];
    let mut sites = Vec::new();
    let mut input_widths = Vec::new();

    for (idx, ((node, wasm), m_lim)) in group
        .nodes
        .iter()
        .zip(&fx.wasms)
        .zip(&fx.module_limits)
        .enumerate()
    {
        specs.push(ColumnSpec {
            consumers: sched.output(idx, 0).unwrap(),
            min: 0,
            max: 23,
        });
        let widths = node
            .inputs
            .iter()
            .map(|r| match *r {
                RuleInputRefV1::Source(c) => ColumnWidth::Source(c as usize),
                RuleInputRefV1::EarlierNode { .. } => ColumnWidth::UpstreamMax(23),
            })
            .collect::<Vec<_>>();
        input_widths.push(widths);
        sites.push(SerialCallSite {
            binding: BINDING,
            group_id: &group.group_id,
            node,
            time: 7,
            journal_height: 8,
            world_config_hash: [9; 32],
            wasm: wasm.clone(),
            module_limits: m_lim,
            effective: &node.batch_limits,
            outputs: &OUT_RANGE,
            bounds: wire_bounds(),
        });
    }

    let terminals = vec![TerminalSpec {
        descriptor: &group.sinks[0].adapter,
        columns: &TERM_COLS,
    }];
    BuiltGroupLayout {
        specs,
        sites,
        input_widths,
        terminals,
    }
}

pub(super) fn build_wire_nodes<'a>(
    fx: &'a MultiNodePlanFixture,
    input_widths: &'a [Vec<ColumnWidth>],
) -> Vec<WireNode<'a>> {
    let group = &fx.compiled.plan().groups[0];
    let fixed = WireEnvelopeFixed {
        input: 128,
        request: 256,
        output: 160,
    };
    let val_bytes = canonical_head_len(1) + canonical_head_len(23);
    group
        .nodes
        .iter()
        .zip(input_widths)
        .map(|(node, widths)| WireNode {
            node_id: &node.node_id,
            limits: &node.batch_limits,
            fixed,
            input_columns: widths,
            output_values_bytes: val_bytes,
        })
        .collect()
}

fn mk_group_inputs<'a>(
    wnodes: &'a [WireNode<'a>],
    specs: &'a [ColumnSpec<'a>],
    max_rows: usize,
) -> SerialGroupInputs<'a> {
    SerialGroupInputs {
        nodes: wnodes,
        specs,
        preparation: GroupPreparationLimits {
            max_rows,
            columns: 1,
            live_bytes: 8192,
            planning_work: 256,
            max_batches: max_rows as u64,
        },
        max_nodes: 8,
        max_columns: 16,
        max_positions: 16,
        arena_bytes: 8192,
    }
}

fn mk_term_limits(max_rows: usize) -> TerminalGroupLimits {
    TerminalGroupLimits {
        max_rows,
        max_terminals: 1,
        max_columns: 1,
        live_bytes: 8192,
    }
}

pub(super) struct SerialSingleGroupHost<'a, 'r> {
    pub specs: Vec<ColumnSpec<'a>>,
    pub sites: Vec<SerialCallSite<'a>>,
    pub wnodes: Vec<WireNode<'a>>,
    pub terminals: Vec<TerminalSpec<'a>>,
    pub source: TestSource,
    pub sink: TestSink,
    pub runner: &'r mut PaidSerialRuleRunner<'a>,
    pub max_rows: usize,
}

impl<'id, 's, 'b, B: PaidControlBacking>
    SerialPlanHost<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for SerialSingleGroupHost<'_, '_>
{
    fn enter<'h>(
        &'h mut self,
        index: usize,
        _group: &'h RuleGroupV1,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<
        (
            SerialGroupInputs<'h>,
            SerialStage<'h, TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>,
        ),
        PortError,
    > {
        assert_eq!(index, 0);
        Ok((
            mk_group_inputs(&self.wnodes, &self.specs, self.max_rows),
            SerialStage {
                binding: BINDING,
                sites: &self.sites,
                source: &mut self.source,
                runner: self.runner,
                terminals: &self.terminals,
                limits: mk_term_limits(self.max_rows),
                sink: &mut self.sink,
            },
        ))
    }
}

pub(super) struct ParallelSingleGroupHost<'a, 'r> {
    pub specs: Vec<ColumnSpec<'a>>,
    pub sites: Vec<SerialCallSite<'a>>,
    pub wnodes: Vec<WireNode<'a>>,
    pub terminals: Vec<TerminalSpec<'a>>,
    pub source: TestSource,
    pub sink: TestSink,
    pub runner: &'r mut PaidParallelRuleRunner<'a>,
    pub parallel: ParallelLimits,
    pub max_rows: usize,
}

impl<'a, 'id, 's, 'b, B: PaidControlBacking>
    ParallelPlanHost<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for ParallelSingleGroupHost<'a, '_>
{
    type Runner = PaidParallelRuleRunner<'a>;

    fn enter<'h>(
        &'h mut self,
        index: usize,
        _group: &'h RuleGroupV1,
        _cancellation: &mut dyn CancellationPort,
    ) -> Result<(SerialGroupInputs<'h>, ParallelStage<'h, Self::Runner>), PortError> {
        assert_eq!(index, 0);
        Ok((
            mk_group_inputs(&self.wnodes, &self.specs, self.max_rows),
            ParallelStage {
                binding: BINDING,
                sites: &self.sites,
                source: &mut self.source,
                parallel: self.parallel,
                runner: self.runner,
                terminals: &self.terminals,
                limits: mk_term_limits(self.max_rows),
                sink: &mut self.sink,
            },
        ))
    }
}

pub(super) fn default_floor() -> ControlBudgetFloor {
    ControlBudgetFloor {
        visits: 16,
        work_bytes: 64,
        ordinary_bytes: 256,
        nodes: 0,
        read_bytes: 0,
        write_bytes: 0,
        operations: 0,
    }
}
