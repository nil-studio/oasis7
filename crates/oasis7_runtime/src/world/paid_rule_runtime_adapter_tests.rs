//! End-to-end Linux worker tests for the Runtime rule-plan budget adapter (#9169).
use super::*;
use crate::world::paged_actions::{
    raw_command_worker_tests::{binary, install},
    tests::{quota, work},
};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_abi::{
    ModuleEmit, ModuleLimits, ModuleOutput, encode_canonical_cbor,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleInputRefV1, RuleNodeV1,
        RulePlanLimitsV1, RulePlanV1, RuleSinkV1, RuleWireBoundsV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_executor::bounded_worker::{
    WorkerExecutableV1, WorkerExecutionErrorV1, WorkerLimitsV1,
};
use oasis7_wasm_orchestrator::{
    ColumnContract, ColumnSpec, ColumnWidth, CompileContracts, CompiledCandidate, ExecutionBinding,
    GroupColumns, GroupPreparationLimits, GroupResourceBound, InputContract, NodeColumns,
    NodeResourceBound, RequiredSettlement, ResolvedSettlement, SerialGroupInputs, SerialPlanHost,
    SerialStage, SettlementGroup, SettlementLimits, SinkColumns, SinkPort, SourcePort,
    TerminalColumn, TerminalGroupLimits, TerminalSpec, WireEnvelopeFixed, WireNode,
    canonical_head_len, compile_candidate,
};
use sha2::{Digest, Sha256};
use std::{fs::File, path::Path, sync::Arc};

const BINDING: ExecutionBinding = ExecutionBinding {
    execution: [0x11; 32],
    plan: [0x22; 32],
    candidate_read_point: [0x33; 32],
};

fn with_installed_worker(test: impl FnOnce(&MemoryBudget, usize, &File)) {
    let (file, len) = binary();
    let total = len + (700 << 20);
    let memory = MemoryBudget::new(total, 0).unwrap();
    let worker = install(file, len, &memory);
    let installed = memory.used();
    test(&memory, total, &worker.file);
    assert_eq!(memory.used(), installed);
    drop(worker);
    assert_eq!(memory.used(), 0);
}

fn raw_worker<'a>(
    executable: WorkerExecutableV1<'a>,
    stop: &'a AtomicBool,
) -> RawCommandWorker<'a> {
    RawCommandWorker {
        executable,
        limits: WorkerLimitsV1 {
            address_space_bytes: 512 << 20,
            max_request_bytes: 1 << 20,
            max_output_bytes: 2048,
            wall_time_ms: 10_000,
        },
        cancelled: stop,
        maximum_owned: 1 << 20,
    }
}

struct Running;
impl CancellationPort for Running {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum GuestMode {
    EchoFive,
    Trap,
}

struct SingleNodePlanFixture {
    compiled: CompiledCandidate,
    wasm: Arc<[u8]>,
    module_limits: ModuleLimits,
}

impl SingleNodePlanFixture {
    fn build(mode: GuestMode, rows: u64, max_call_rate: u32, gas: u64) -> Self {
        let desc = |id: &str| RuleDescriptorRefV1 {
            id: id.into(),
            version: "1".into(),
            hash: [4; 32],
        };
        let src_desc = desc("adapter.source");
        let node_desc = desc("adapter.node");
        let sink_desc = desc("adapter.sink");
        let batch_limits = RuleBatchLimitsV1 {
            rows: 1,
            input_bytes: 4096,
            request_bytes: 16_384,
            output_bytes: 1024,
            batches: rows,
        };
        let mk_plan = |wasm_hash: [u8; 32]| RulePlanV1 {
            limits: RulePlanLimitsV1 {
                groups: 1,
                nodes: 1,
                edges: 4,
                chain: 2,
                fanout: 2,
                rows: 4,
                calls: 8,
                input_bytes: 65_536,
                request_bytes: 131_072,
                output_bytes: 32_768,
                fuel: 65_536,
                work: 65_536,
                live_bytes: 32_768,
                original_events: 4,
            },
            groups: vec![RuleGroupV1 {
                group_id: "g0".into(),
                source: src_desc.clone(),
                max_rows: rows,
                nodes: vec![RuleNodeV1 {
                    node_id: "n0".into(),
                    system_id: "sys".into(),
                    instance_id: "inst.n0".into(),
                    module_id: "mod.n0".into(),
                    module_version: "1.0.0".into(),
                    module_manifest_hash: [1; 32],
                    wasm_hash,
                    interface_version: "wasm-1".into(),
                    metering_schedule_hash: [3; 32],
                    schema: node_desc.clone(),
                    inputs: vec![RuleInputRefV1::Source(0)],
                    batch_limits: batch_limits.clone(),
                }],
                sinks: vec![RuleSinkV1 {
                    adapter: sink_desc.clone(),
                    inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
                }],
            }],
        };

        let module_limits = ModuleLimits {
            max_mem_bytes: 2 << 20,
            max_gas: gas,
            max_call_rate,
            max_output_bytes: 1024,
            max_effects: 0,
            max_emits: 1,
        };

        // Measure exact trace_id & batch ordinal byte offsets in canonical request input
        // so the WAT guest echoes the dynamic 64-byte trace_id and 1-byte batch ordinal (0..=9).
        let placeholder_plan = mk_plan([0; 32]);
        let placeholder_node = &placeholder_plan.groups[0].nodes[0];
        let probe_mem = MemoryBudget::new(4 << 20, 0).unwrap();
        let probe_site = SerialCallSite {
            binding: BINDING,
            group_id: "g0",
            node: placeholder_node,
            time: 7,
            journal_height: 8,
            world_config_hash: [9; 32],
            wasm: Arc::from(&b"\x01"[..]),
            module_limits: &module_limits,
            effective: &batch_limits,
            outputs: &[(0, 10)],
            bounds: RuleWireBoundsV1 {
                max_bytes: 16_384,
                max_items: 1024,
            },
        };
        struct ProbeAlloc<'a>(&'a MemoryBudget);
        impl CanonicalCborAllocator for ProbeAlloc<'_> {
            type Charge = MemoryReservation;
            fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
                self.0
                    .reserve(bytes, MemoryClass::Ordinary)
                    .map_err(|_| CanonicalCborStreamError::ResourceLimited("probe"))
            }
        }
        let alloc = ProbeAlloc(&probe_mem);
        let mut stream = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
        let probe_call = probe_site
            .prepare(
                BatchRange { first: 0, rows: 1 },
                &[&[9]],
                &mut stream,
                &mut Running,
            )
            .unwrap();
        let mut stream2 = CanonicalCborStreamContextV1::new(&alloc, work(), || false);
        let probe_call_row1 = probe_site
            .prepare(
                BatchRange { first: 1, rows: 1 },
                &[&[9]],
                &mut stream2,
                &mut Running,
            )
            .unwrap();
        let req0 = probe_call.request();
        let req1 = probe_call_row1.request();
        let trace_in_offset = req0
            .input
            .windows(64)
            .position(|s| s == req0.trace_id.as_bytes())
            .unwrap();
        assert_eq!(req0.input.len(), req1.input.len());
        // Find the single CBOR ordinal byte outside trace_id that advances from 0x00 to 0x01 for `first`.
        let ord_in_offset = (0..req0.input.len())
            .filter(|&idx| !(trace_in_offset..trace_in_offset + 64).contains(&idx))
            .find(|&idx| req0.input[idx] == 0 && req1.input[idx] == 1)
            .expect("CBOR row ordinal byte in canonical request input");

        let trace_placeholder = "x".repeat(64);
        let raw_template = encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: serde_json::json!([1, trace_placeholder, [[0, [5]]]]),
            }],
        })
        .unwrap();
        let raw_template_row1 = encode_canonical_cbor(&ModuleOutput {
            new_state: None,
            effects: vec![],
            tick_lifecycle: None,
            output_bytes: 0,
            emits: vec![ModuleEmit {
                kind: "runtime.rule_result.v1".into(),
                payload: serde_json::json!([1, trace_placeholder, [[1, [5]]]]),
            }],
        })
        .unwrap();
        let trace_out_target = 16
            + raw_template
                .windows(64)
                .position(|s| s == trace_placeholder.as_bytes())
                .unwrap();
        let ord_out_target = 16
            + (0..raw_template.len())
                .find(|&i| raw_template[i] != raw_template_row1[i])
                .unwrap();
        let escaped = raw_template
            .iter()
            .map(|b| format!("\\{b:02x}"))
            .collect::<String>();
        let op = match mode {
            GuestMode::EchoFive => format!(
                "i32.const {trace_out_target} local.get 0 i32.const {trace_in_offset} i32.add i32.const 64 memory.copy \
                 i32.const {ord_out_target} local.get 0 i32.const {ord_in_offset} i32.add i32.load8_u i32.store8"
            ),
            GuestMode::Trap => "unreachable".into(),
        };
        let wat = format!(
            r#"(module (memory (export "memory") 1 1)
            (data (i32.const 16) "{escaped}")
            (func (export "alloc") (param i32) (result i32) i32.const 4096)
            (func (export "call") (param i32 i32) (result i32 i32)
               {op} i32.const 16 i32.const {}))"#,
            raw_template.len()
        );
        let wasm_bytes = wat.into_bytes();
        let wasm_hash: [u8; 32] = Sha256::digest(&wasm_bytes).into();

        let plan = mk_plan(wasm_hash);
        let bounds = RuleWireBoundsV1 {
            max_bytes: 16_384,
            max_items: 4096,
        };
        let wire = encode_rule_plan_v1(&plan, bounds).unwrap();
        let col = ColumnContract {
            semantic: "val",
            unit: "u",
            min: 0,
            max: 10,
        };
        let s0 = RuleInputRefV1::Source(0);
        let n0 = RuleInputRefV1::EarlierNode { node: 0, column: 0 };
        let node_in = [InputContract {
            column: col,
            permitted: &s0,
        }];
        let sink_in = [InputContract {
            column: col,
            permitted: &n0,
        }];
        let out_cols = [col];
        let nodes_cols = [NodeColumns {
            node_id: "n0",
            descriptor: &node_desc,
            inputs: &node_in,
            outputs: &out_cols,
        }];
        let sinks_cols = [SinkColumns {
            descriptor: &sink_desc,
            inputs: &sink_in,
        }];
        let src_cols = [col];
        let group_cols = [GroupColumns {
            group_id: "g0",
            source: &src_desc,
            source_columns: &src_cols,
            nodes: &nodes_cols,
            sinks: &sinks_cols,
        }];
        let req = [RequiredSettlement {
            id: "adapter.settle",
            group_id: "g0",
            read_point: "pre_fifo",
        }];
        let term = [ResolvedSettlement {
            adapter: &sink_desc,
            id: "adapter.settle",
            read_point: "pre_fifo",
            writes: &["adapter_slot"],
            must_be_unmodified: &[],
        }];
        let settlements = [SettlementGroup {
            group_id: "g0",
            terminals: &term,
        }];
        let res_nodes = [NodeResourceBound {
            node_id: "n0",
            instance_id: "inst.n0",
            batches: rows,
            input_per_call: 4096,
            request_per_call: 16_384,
            output_per_call: 1024,
            fuel_per_call: gas,
            work_per_call: 64,
            instance_call_limit: rows,
        }];
        let res_groups = [GroupResourceBound {
            group_id: "g0",
            nodes: &res_nodes,
            other_work: 64,
            original_events: 1,
            live_bytes: 2048,
        }];
        let host_usage = LogicalUsage {
            calls: 8,
            fuel: 65_536,
            work: 65_536,
            input_bytes: 65_536,
            request_bytes: 131_072,
            output_bytes: 32_768,
            live_bytes: 32_768,
            original_events: 4,
        };
        let compiled = compile_candidate(
            &wire,
            bounds,
            &plan.limits,
            host_usage,
            CompileContracts {
                columns: &group_cols,
                max_columns: 8,
                required: &req,
                settlements: &settlements,
                ordered_writes: &[],
                settlement_limits: SettlementLimits {
                    terminals: 2,
                    scope_atoms: 2,
                    ordered_permissions: 0,
                    comparisons: 0,
                },
                resources: &res_groups,
                persistent_live_bytes: 64,
            },
        )
        .unwrap();

        Self {
            compiled,
            wasm: wasm_bytes.into(),
            module_limits,
        }
    }
}

struct TestSource(Option<Vec<u64>>);
impl SourcePort for TestSource {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        descriptor: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        assert_eq!(binding, &BINDING);
        assert_eq!(descriptor.id, "adapter.source");
        let col = self.0.take().ok_or(PortError::Refused)?;
        FrozenRows::try_new(col.len(), vec![col], max_rows, max_columns)
    }
}

#[derive(Default)]
struct TestSink(Vec<Vec<u64>>);
impl SinkPort for TestSink {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        assert_eq!(binding, &BINDING);
        assert_eq!(sink.id, "adapter.sink");
        self.0.push(rows.column(0).unwrap().to_vec());
        Ok(())
    }
}

struct SingleGroupHost<'a, 'r, 'w> {
    specs: Vec<ColumnSpec<'a>>,
    sites: Vec<SerialCallSite<'a>>,
    wnodes: Vec<WireNode<'a>>,
    terminals: Vec<TerminalSpec<'a>>,
    source: TestSource,
    sink: TestSink,
    runner: &'r mut PaidSerialRuleRunner<'w>,
    max_rows: usize,
}

impl<'a, 'r, 'w, 'id, 's, 'b, B: PaidControlBacking>
    SerialPlanHost<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for SingleGroupHost<'a, 'r, 'w>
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
        let inputs = SerialGroupInputs {
            nodes: &self.wnodes,
            specs: &self.specs,
            preparation: GroupPreparationLimits {
                max_rows: self.max_rows,
                columns: 1,
                live_bytes: 2048,
                planning_work: 2048,
                max_batches: 4,
            },
            max_nodes: 1,
            max_columns: 2,
            max_positions: 2,
            arena_bytes: 1024,
        };
        let stage = SerialStage {
            binding: BINDING,
            sites: &self.sites,
            source: &mut self.source,
            runner: self.runner,
            terminals: &self.terminals,
            limits: TerminalGroupLimits {
                max_rows: self.max_rows,
                max_terminals: 1,
                max_columns: 1,
                live_bytes: 256,
            },
            sink: &mut self.sink,
        };
        Ok((inputs, stage))
    }
}

#[test]
fn capability_gating_rejects_fixture_path_and_accepts_sealed_or_native_bound_fd() {
    use crate::world::paged_actions::rule_call_budget::Source;

    with_installed_worker(|_memory, _total, file| {
        let stop = AtomicBool::new(false);
        let fixture_worker = raw_worker(
            WorkerExecutableV1::FixturePath(Path::new("/nonexistent/worker")),
            &stop,
        );
        assert!(matches!(
            Source::from_authenticated_worker(&fixture_worker),
            Err(PortError::Refused)
        ));
        let err = PaidSerialRuleRunner::new(&fixture_worker, work())
            .err()
            .expect("FixturePath must be refused");
        assert_eq!(err.kind, PaidRuleFailureKind::SandboxUnavailable);
        assert!(matches!(
            err.budget,
            PaidRuleBudgetError::Logical(PortError::Refused)
        ));

        let sealed_worker = raw_worker(WorkerExecutableV1::SealedFd(file), &stop);
        assert!(Source::from_authenticated_worker(&sealed_worker).is_ok());
        assert!(PaidSerialRuleRunner::new(&sealed_worker, work()).is_ok());

        let native_worker = raw_worker(
            WorkerExecutableV1::NativeBoundSealedFd {
                file,
                descriptor: b"fenced-s1-descriptor",
            },
            &stop,
        );
        assert!(Source::from_authenticated_worker(&native_worker).is_ok());
        assert!(PaidSerialRuleRunner::new(&native_worker, work()).is_ok());
    });
}

#[test]
fn preparation_adapter_preserves_first_error_and_stop_boundaries() {
    use std::cell::Cell;
    for mode in 0..=5 {
        let run = |adapter, capture| {
            let memory = MemoryBudget::new(1 << 20, 0).unwrap();
            let mut io = quota();
            let stop = AtomicBool::new(false);
            let worker = AtomicBool::new(false);
            let armed = Cell::new(false);
            let polls = Cell::new(0);
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || {
                if armed.get() {
                    polls.set(polls.get() + 1);
                    if matches!(mode, 3 | 4) {
                        stop.store(true, Ordering::Release);
                    }
                    if mode == 5 {
                        worker.store(true, Ordering::Release);
                    }
                    return mode == 4;
                }
                false
            })
            .unwrap();
            let before = memory.used();
            let (status, first) = {
                let mut scope =
                    PaidRuleBudgetScope::new(&mut ctx, LogicalUsage::default()).unwrap();
                let backing = PrepareStreamBacking {
                    scope: RefCell::new(&mut scope),
                    stop: &stop,
                    worker_stop: &worker,
                    first: RefCell::new(None),
                    adapter,
                    capture,
                };
                armed.set(true);
                stop.store(mode == 1, Ordering::Release);
                worker.store(mode == 2, Ordering::Release);
                let status = backing.charge_work(1, 2);
                match mode {
                    0 | 5 => assert!(status.is_ok()),
                    1 | 2 => assert!(matches!(status, Err(CanonicalCborStreamError::Cancelled))),
                    _ => assert!(matches!(
                        status,
                        Err(CanonicalCborStreamError::ResourceLimited(_))
                    )),
                }
                let initial = format!("{:?}", backing.first.borrow());
                match mode {
                    0 | 5 => assert!(backing.first.borrow().is_none()),
                    4 => assert!(matches!(
                        *backing.first.borrow(),
                        Some(PaidRuleBudgetError::Control(_))
                    )),
                    _ => assert!(matches!(
                        *backing.first.borrow(),
                        Some(PaidRuleBudgetError::Logical(PortError::Cancelled))
                    )),
                }
                if mode != 0 {
                    assert!(matches!(
                        backing.charge_work(1, 2),
                        Err(CanonicalCborStreamError::Cancelled)
                    ));
                    if mode != 5 {
                        assert_eq!(format!("{:?}", backing.first.borrow()), initial);
                    }
                }
                (format!("{status:?}"), initial)
            };
            assert_eq!(memory.used(), before);
            assert_eq!(ctx.is_poisoned(), mode == 4);
            let left = ctx.work.as_ref().unwrap();
            (
                status,
                first,
                polls.get(),
                left.visits_remaining,
                left.bytes_remaining,
            )
        };
        let expected = run(Some(false), None);
        assert_eq!(expected, run(Some(true), None));
        assert_eq!(expected, run(None, Some(false)));
        let _trace = host::Capture::begin();
        assert_eq!(expected, run(None, Some(true)));
    }
}

#[path = "paid_rule_runtime_adapter_budget_and_trap_tests.rs"]
mod budget_and_trap_tests;
