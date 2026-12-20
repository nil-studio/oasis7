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
fn protected_rule_plan_threads_one_context_hands_off_ordinary_reservation_and_records_receipts() {
    with_installed_worker(|memory, total, file| {
        let fx = SingleNodePlanFixture::build(GuestMode::EchoFive, 2, 4, 2048);
        let stop = AtomicBool::new(false);
        let worker = raw_worker(WorkerExecutableV1::SealedFd(file), &stop);

        let mut io = quota();
        let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
        let baseline = memory.used();

        let floor = ControlBudgetFloor {
            visits: 500,
            work_bytes: 4096,
            ordinary_bytes: 8192,
            nodes: 4,
            read_bytes: 1024,
            write_bytes: 1024,
            operations: 3,
        };
        let later_bounds = LaterBounds {
            fifo: LogicalUsage {
                work: 10,
                original_events: 1,
                ..Default::default()
            },
            due: LogicalUsage {
                work: 5,
                ..Default::default()
            },
            commit_preparation: LogicalUsage {
                work: 15,
                ..Default::default()
            },
        };
        let logical_limit = LogicalUsage {
            calls: 2,
            fuel: 4096,
            work: 100,
            input_bytes: 16_384,
            request_bytes: 65_536,
            output_bytes: 4096,
            live_bytes: 4096,
            original_events: 2,
        };

        let mut rules_pool_drain: Option<MemoryReservation> = None;
        let mut tail_pool_drains: Vec<MemoryReservation> = Vec::with_capacity(3);
        let mut tail_splits = Vec::with_capacity(3);

        let outcome = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            floor,
            logical_limit,
            later_bounds,
            |scope| {
                let group = &fx.compiled.plan().groups[0];
                let sched = &fx.compiled.schedules()[0];
                let specs = vec![
                    ColumnSpec {
                        consumers: sched.source(0).unwrap(),
                        min: 0,
                        max: 10,
                    },
                    ColumnSpec {
                        consumers: sched.output(0, 0).unwrap(),
                        min: 0,
                        max: 10,
                    },
                ];
                let sites = vec![SerialCallSite {
                    binding: BINDING,
                    group_id: &group.group_id,
                    node: &group.nodes[0],
                    time: 7,
                    journal_height: 8,
                    world_config_hash: [9; 32],
                    wasm: fx.wasm.clone(),
                    module_limits: &fx.module_limits,
                    effective: &group.nodes[0].batch_limits,
                    outputs: &[(0, 10)],
                    bounds: RuleWireBoundsV1 {
                        max_bytes: 16_384,
                        max_items: 1024,
                    },
                }];
                let widths = [ColumnWidth::Source(0)];
                let fixed = WireEnvelopeFixed {
                    input: 128,
                    request: 256,
                    output: 160,
                };
                let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                let wnodes = vec![WireNode {
                    node_id: &group.nodes[0].node_id,
                    limits: &group.nodes[0].batch_limits,
                    fixed,
                    input_columns: &widths,
                    output_values_bytes: val_bytes,
                }];
                let term_cols = [TerminalColumn { min: 0, max: 10 }];
                let terminals = vec![TerminalSpec {
                    descriptor: &group.sinks[0].adapter,
                    columns: &term_cols,
                }];

                let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                let staged_rows =
                    runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        let mut host = SingleGroupHost {
                            specs,
                            sites,
                            wnodes,
                            terminals,
                            source: TestSource(Some(vec![9, 4])),
                            sink: TestSink::default(),
                            runner,
                            max_rows: 2,
                        };
                        fx.compiled.stage_serial_plan(
                            &BINDING,
                            &mut host,
                            term_budget,
                            &mut Running,
                        )?;
                        Ok(host.sink.0)
                    })?;
                let receipts = runner.into_receipts();
                // Drain 100% of remaining unlocked pool while `floor.ordinary_bytes` is already locked!
                let spare = total - memory.used();
                if spare > 0 {
                    rules_pool_drain = Some(memory.reserve(spare, MemoryClass::Ordinary).unwrap());
                }
                assert!(memory.reserve_ordinary(1).is_err());
                Ok((staged_rows, receipts))
            },
            |phase, tail_ctx, held_ordinary| {
                // Continuing `tail_ctx` still has >= `floor.visits` and `floor.work_bytes`!
                tail_ctx.charge_work(10, 128)?;
                // Also drain the bookkeeping bytes freed when `PaidRuleBudgetScope` exited, proving
                // `held_ordinary` (`floor.ordinary_bytes`) remained continuously held across the handoff!
                let spare = total - memory.used();
                if spare > 0 {
                    tail_pool_drains.push(memory.reserve(spare, MemoryClass::Ordinary).unwrap());
                }
                assert!(memory.reserve_ordinary(1).is_err());
                let slice = held_ordinary.split(2048).expect("split protected floor");
                tail_splits.push((phase, slice));
                Ok(match phase {
                    LaterPhase::Fifo => LogicalUsage {
                        work: 7,
                        original_events: 1,
                        ..Default::default()
                    },
                    LaterPhase::Due => LogicalUsage {
                        work: 3,
                        ..Default::default()
                    },
                    LaterPhase::CommitPreparation => LogicalUsage {
                        work: 11,
                        ..Default::default()
                    },
                })
            },
        )
        .unwrap();

        drop(tail_pool_drains);
        drop(rules_pool_drain);
        let (staged, receipts) = outcome.value;
        assert_eq!(staged, vec![vec![5, 5]]);
        assert_eq!(receipts.len(), 2);
        assert_eq!(receipts[0].batch, BatchRange { first: 0, rows: 1 });
        assert_eq!(receipts[1].batch, BatchRange { first: 1, rows: 1 });
        assert_ne!(
            receipts[0].delivery.request_sha256,
            receipts[1].delivery.request_sha256
        );
        assert!(receipts[0].logical.fuel > 0 && receipts[0].logical.fuel < 2048);
        assert_eq!(outcome.used.calls, 2);
        assert_eq!(outcome.used.work, 7 + 3 + 11);
        assert_eq!(outcome.used.original_events, 1);
        assert_eq!(outcome.remaining_ordinary.bytes(), 8192 - 3 * 2048);
        assert_eq!(tail_splits.len(), 3);

        drop(tail_splits);
        drop(receipts);
        drop(outcome.remaining_ordinary);
        drop(ctx);
        assert_eq!(memory.used(), baseline);
    });
}

#[test]
fn cumulative_call_rate_trap_classification_and_protected_floor_reject_without_leaks() {
    with_installed_worker(|memory, _total, file| {
        let stop = AtomicBool::new(false);
        let worker = raw_worker(WorkerExecutableV1::SealedFd(file), &stop);

        // 1. Cumulative `max_call_rate = 1` across 2 batches rejects batch 2 before dispatch.
        {
            let fx = SingleNodePlanFixture::build(GuestMode::EchoFive, 2, 1, 2048);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let baseline = memory.used();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    calls: 4,
                    fuel: 8192,
                    input_bytes: 16_384,
                    request_bytes: 65_536,
                    output_bytes: 4096,
                    live_bytes: 4096,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage::default(),
                    due: LogicalUsage::default(),
                    commit_preparation: LogicalUsage::default(),
                },
                |scope| {
                    let group = &fx.compiled.plan().groups[0];
                    let sched = &fx.compiled.schedules()[0];
                    let specs = vec![
                        ColumnSpec {
                            consumers: sched.source(0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                        ColumnSpec {
                            consumers: sched.output(0, 0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                    ];
                    let sites = vec![SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    }];
                    let widths = [ColumnWidth::Source(0)];
                    let fixed = WireEnvelopeFixed {
                        input: 128,
                        request: 256,
                        output: 160,
                    };
                    let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                    let wnodes = vec![WireNode {
                        node_id: &group.nodes[0].node_id,
                        limits: &group.nodes[0].batch_limits,
                        fixed,
                        input_columns: &widths,
                        output_values_bytes: val_bytes,
                    }];
                    let term_cols = [TerminalColumn { min: 0, max: 10 }];
                    let terminals = vec![TerminalSpec {
                        descriptor: &group.sinks[0].adapter,
                        columns: &term_cols,
                    }];
                    let retry_site = SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    };
                    let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                    let stage_err = runner
                        .stage_with_scope(scope, &stop, |runner, term_budget| {
                            let mut host = SingleGroupHost {
                                specs,
                                sites,
                                wnodes,
                                terminals,
                                source: TestSource(Some(vec![9, 4])),
                                sink: TestSink::default(),
                                runner,
                                max_rows: 2,
                            };
                            fx.compiled.stage_serial_plan(
                                &BINDING,
                                &mut host,
                                term_budget,
                                &mut Running,
                            )
                        })
                        .unwrap_err();
                    // Poisoned runner hides partial receipts and refuses reuse on a fresh TerminalBudget,
                    // preventing cumulative `max_call_rate` counters from being wiped and bypassed.
                    assert!(runner.is_poisoned());
                    assert!(runner.receipts().is_empty());
                    let retry = scope.with_terminal_budget(&stop, |fresh_budget| {
                        let res = runner.run_node(
                            fresh_budget,
                            &retry_site,
                            BatchRange { first: 0, rows: 1 },
                            &[&[9]],
                            &mut Running,
                        );
                        assert_eq!(res.unwrap_err(), PortError::Refused);
                        Ok(())
                    });
                    assert!(retry.is_err());
                    assert!(runner.into_receipts().is_empty());
                    Err::<(), _>(stage_err)
                },
                |_, _, _| panic!("later phase must not run after rule failure"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::CallRateExceeded);
            assert!(ctx.is_poisoned());
            drop(err);
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }

        // 2. Guest VM trap (`unreachable`) surfaces `Logical(PortError::Refused)` with `Vm` audit.
        {
            let fx = SingleNodePlanFixture::build(GuestMode::Trap, 1, 4, 2048);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let baseline = memory.used();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    calls: 2,
                    fuel: 4096,
                    input_bytes: 16_384,
                    request_bytes: 65_536,
                    output_bytes: 4096,
                    live_bytes: 4096,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage::default(),
                    due: LogicalUsage::default(),
                    commit_preparation: LogicalUsage::default(),
                },
                |scope| {
                    let group = &fx.compiled.plan().groups[0];
                    let sched = &fx.compiled.schedules()[0];
                    let specs = vec![
                        ColumnSpec {
                            consumers: sched.source(0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                        ColumnSpec {
                            consumers: sched.output(0, 0).unwrap(),
                            min: 0,
                            max: 10,
                        },
                    ];
                    let sites = vec![SerialCallSite {
                        binding: BINDING,
                        group_id: &group.group_id,
                        node: &group.nodes[0],
                        time: 7,
                        journal_height: 8,
                        world_config_hash: [9; 32],
                        wasm: fx.wasm.clone(),
                        module_limits: &fx.module_limits,
                        effective: &group.nodes[0].batch_limits,
                        outputs: &[(0, 10)],
                        bounds: RuleWireBoundsV1 {
                            max_bytes: 16_384,
                            max_items: 1024,
                        },
                    }];
                    let widths = [ColumnWidth::Source(0)];
                    let fixed = WireEnvelopeFixed {
                        input: 128,
                        request: 256,
                        output: 160,
                    };
                    let val_bytes = canonical_head_len(1) + canonical_head_len(10);
                    let wnodes = vec![WireNode {
                        node_id: &group.nodes[0].node_id,
                        limits: &group.nodes[0].batch_limits,
                        fixed,
                        input_columns: &widths,
                        output_values_bytes: val_bytes,
                    }];
                    let term_cols = [TerminalColumn { min: 0, max: 10 }];
                    let terminals = vec![TerminalSpec {
                        descriptor: &group.sinks[0].adapter,
                        columns: &term_cols,
                    }];
                    let mut runner = PaidSerialRuleRunner::new(&worker, work())?;
                    runner.stage_with_scope(scope, &stop, |runner, term_budget| {
                        let mut host = SingleGroupHost {
                            specs,
                            sites,
                            wnodes,
                            terminals,
                            source: TestSource(Some(vec![9])),
                            sink: TestSink::default(),
                            runner,
                            max_rows: 1,
                        };
                        fx.compiled.stage_serial_plan(
                            &BINDING,
                            &mut host,
                            term_budget,
                            &mut Running,
                        )
                    })
                },
                |_, _, _| panic!("later phase must not run after VM trap"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Refused));
            let audit = err.failure_audit.as_ref().expect("retained VM trap audit");
            assert!(matches!(audit.cause, WorkerExecutionErrorV1::Vm(_)));
            assert!(ctx.is_poisoned());
            drop(err);
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }

        // 3. Logical `LaterBounds` starvation rejects admission before rule execution.
        {
            let mut io = quota();
            let mut ctx = ControlPageContext::new(memory, &mut io, work(), 100, || false).unwrap();
            let baseline = memory.used();
            let err = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &stop,
                ControlBudgetFloor {
                    visits: 16,
                    work_bytes: 64,
                    ordinary_bytes: 256,
                    nodes: 0,
                    read_bytes: 0,
                    write_bytes: 0,
                    operations: 0,
                },
                LogicalUsage {
                    fuel: 100,
                    ..Default::default()
                },
                LaterBounds {
                    fifo: LogicalUsage {
                        fuel: 60,
                        ..Default::default()
                    },
                    due: LogicalUsage {
                        fuel: 30,
                        ..Default::default()
                    },
                    commit_preparation: LogicalUsage {
                        fuel: 11,
                        ..Default::default()
                    },
                },
                |_| -> Result<(), _> { panic!("rules must not run when LaterBounds exceed limit") },
                |_, _, _| panic!("later phase must not run"),
            )
            .unwrap_err();
            assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Limit));
            assert!(ctx.is_poisoned());
            drop(ctx);
            assert_eq!(memory.used(), baseline);
        }
    });
}

#[test]
fn physical_floor_exact_survival_breach_max_depth_poisoning_and_final_poll_cancel() {
    use std::cell::Cell;

    let memory = MemoryBudget::new(4 << 20, 0).unwrap();
    let empty_later = LaterBounds {
        fifo: LogicalUsage::default(),
        due: LogicalUsage::default(),
        commit_preparation: LogicalUsage::default(),
    };
    let mk_floor = || ControlBudgetFloor {
        visits: 300,
        work_bytes: 1500,
        ordinary_bytes: 3072,
        nodes: 0,
        read_bytes: 0,
        write_bytes: 0,
        operations: 0,
    };
    let floor = mk_floor();
    // Exact pre-rule budget required by `execute_protected_rule_plan_with_tail` + `PaidRuleBudgetScope`:
    // 10 * COUNTER_WORK (10 * 64 = 640) + COUNTER_WORK (scope::new = 64) = 704 visits;
    // phase_bytes (256) + 6 * COUNTER_BYTES (6 * 320 = 1920) + size_of::<PaidRuleBudgetScope>() (128) bytes.
    let scope_bytes = size_of::<
        PaidRuleBudgetScope<'_, RestrictedControlBacking<'_, '_, '_, fn() -> bool>>,
    >() as u64;
    let phase_bytes =
        (size_of::<LaterBounds>() + size_of::<[(LaterPhase, LogicalUsage); 3]>()) as u64;
    let overhead_visits = 11 * COUNTER_WORK;
    let overhead_bytes = phase_bytes + 6 * (COUNTER_BYTES as u64) + scope_bytes;

    // 1. Exact-floor survival: rules spend 100% of their non-floor budget (`rule_visits = 50`,
    // `rule_bytes = 400`), and the 3 tail phases consume 100.0% of `floor` without erosion!
    {
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut allowance = work();
        allowance.visits_remaining = floor.visits + overhead_visits + 50;
        allowance.bytes_remaining = floor.work_bytes + overhead_bytes + 400;
        allowance.max_depth = usize::MAX;
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100, || false).unwrap();
        let mut splits = Vec::new();
        let outcome = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |scope| {
                scope.charge_replay_work(&stop, 50, 400)?;
                Ok(7u32)
            },
            |_phase, tail_ctx, held_ordinary| {
                tail_ctx.charge_work(100, 500)?;
                splits.push(held_ordinary.split(1024).expect("exact 1/3 ordinary floor"));
                Ok(LogicalUsage::default())
            },
        )
        .unwrap();
        assert_eq!(outcome.value, 7);
        assert_eq!(outcome.remaining_ordinary.bytes(), 0);
        // Zero extra visits remain after consuming 100% of `floor`.
        assert!(ctx.charge_work(1, 0).is_err());
        drop(splits);
        drop(outcome);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 2. Physical floor breach (`+1` rule visit into `floor`) with `max_depth == usize::MAX`
    // rejects rule execution AND deterministically poisons `ControlPageContext`.
    {
        let stop = AtomicBool::new(false);
        let mut io = quota();
        let mut allowance = work();
        allowance.visits_remaining = floor.visits + overhead_visits + 50;
        allowance.bytes_remaining = floor.work_bytes + overhead_bytes + 400;
        allowance.max_depth = usize::MAX;
        let mut ctx = ControlPageContext::new(&memory, &mut io, allowance, 100, || false).unwrap();
        let err = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |scope| {
                // Attempt to spend 51 visits (1 visit into `floor.visits`).
                scope.charge_replay_work(&stop, 51, 400)?;
                Ok(())
            },
            |_, _, _| panic!("tail phase must not run on physical floor breach"),
        )
        .unwrap_err();
        assert_eq!(err.kind, PaidRuleFailureKind::Control);
        assert!(ctx.is_poisoned());
        drop(err);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }

    // 3. Final-poll cancellation race: `ctx`'s final `contribute` poll sets `stop = true`
    // while returning `false`; outcome is discarded and `ctx` is poisoned with `Cancelled`.
    {
        let polls = Cell::new(0usize);
        // Measure exact poll count on a clean run first.
        {
            let probe_stop = AtomicBool::new(false);
            let mut io = quota();
            let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || {
                polls.set(polls.get() + 1);
                false
            })
            .unwrap();
            let ok = execute_protected_rule_plan_with_tail(
                &mut ctx,
                &probe_stop,
                mk_floor(),
                LogicalUsage::default(),
                empty_later,
                |_| Ok(()),
                |_, _, _| Ok(LogicalUsage::default()),
            )
            .unwrap();
            drop(ok);
        }
        let final_poll = polls.get();
        assert!(final_poll > 1);

        let stop = AtomicBool::new(false);
        let seen = Cell::new(0usize);
        let mut io = quota();
        let mut ctx = ControlPageContext::new(&memory, &mut io, work(), 100, || {
            let n = seen.get() + 1;
            seen.set(n);
            if n == final_poll {
                stop.store(true, Ordering::Release);
            }
            false
        })
        .unwrap();
        let err = execute_protected_rule_plan_with_tail(
            &mut ctx,
            &stop,
            mk_floor(),
            LogicalUsage::default(),
            empty_later,
            |_| Ok(99u32),
            |_, _, _| Ok(LogicalUsage::default()),
        )
        .unwrap_err();
        assert_eq!(err.kind, PaidRuleFailureKind::Logical(PortError::Cancelled));
        assert!(ctx.is_poisoned());
        drop(err);
        drop(ctx);
        assert_eq!(memory.used(), 0);
    }
}
