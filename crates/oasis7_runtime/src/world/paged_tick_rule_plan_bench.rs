//! Deterministic Linux full-tick `RulePlan` benchmark harness (#9170).
//!
//! Times the full paged tick from the RulePlan or NativeV0 prologue through event
//! routing, FIFO drain, all settlement stages and prefix_state_root.
//! Compares native, single-module, serial and parallel execution across batch
//! boundaries, fanout, diamond, chain and factory-wear workloads.
//! Separates cold starts, fixed shadow ticks and advancing commits. Long runs
//! check parent/worker RSS and node reclamation every 1,000 ticks over 10,000 ticks.
//! Active-Path-Impact: None.

pub(super) use oasis7_runtime_kernel::world::paged_tick_rule_plan_bench_guests as guests;

pub(in crate::world) use oasis7_runtime_paged_plan::world::paged_tick_rule_plan_bench_host as host;

#[path = "paged_tick_rule_plan_bench_support.rs"]
mod support;

#[path = "paged_tick_rule_plan_bench_fixture.rs"]
mod fixture;

#[path = "paged_tick_rule_plan_bench_factory_wear.rs"]
mod factory_wear_bench;

#[path = "paged_tick_rule_plan_bench_advancing.rs"]
mod advancing;

#[path = "paged_tick_rule_plan_bench_tests.rs"]
mod bench_checks;

#[path = "paged_tick_rule_plan_bench_callbacks.rs"]
mod callbacks;
use super::{
    TickFrame,
    agents::pay_lookup,
    factory_depreciation::{FactoryDepreciationRoute, TickBeforeFifo},
    rule_frame::TickRulePrefix,
    rule_plan::{RulePlanPrologueBudget, RulePlanPrologueFailure, RuntimeRuleDomainPort},
};
use crate::world::{
    VerifiedActiveRulePlan,
    capability_authorization_command_stage::{
        IndexedCommandControl, RawCommandWorker, event_route::EventRouteFailure,
    },
    paged_actions::{PagedActionError, PagedActionWorld},
    paid_rule_budget_scope::{
        PaidRuleBudgetError,
        parallel_plan_host::execute_parallel_rule_plan_on_backing,
        plan_evidence::{IndexedControlFloorBacking, compute_rule_execution_id},
        plan_host::{RulePlanFrameCallbacks, prepare_verified_plan_groups},
        runtime_adapter::{PaidRuleAdapterError, PaidRuleFailureKind},
    },
};
use factory_wear_bench::{BenchFactoryWearPort, GovernedFactoryWearBenchWorld};
use fixture::{
    BENCH_MAX_OWNED, BenchPages, GovernedPowerBenchWorld, PowerBenchDomain, PowerBenchPlanShape,
    PowerBenchTopology, bench_cbor_work, bench_no_stop, bench_parent, bench_prologue_budget,
    bench_quota, bench_raw_worker, bench_tx_limits, bootstrap_bench_owner,
    deterministic_power_rows, eval_native_power_row, power_summary_event,
};
use oasis7_formal_protocol::incremental_execution::ExecutionTransaction;
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::rule_plan::{RuleDescriptorRefV1, RuleGroupV1, RuleHashV1};
use oasis7_wasm_executor::bounded_worker::{
    enable_bounded_worker_observation_v1, sample_linux_process_rss_v1, try_reset_self_vm_hwm_v1,
};
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError};
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError, read_indexed_action_front,
};
use std::{
    collections::BTreeMap,
    fs::File,
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
    time::Instant,
};
use support::{
    BenchRssSampleJson, BenchScenarioJson, STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK,
    clone_worker, copy_work, write_bench_report_json,
};

pub const RULE_PLAN_BENCH_SCHEMA_V1: &str = "oasis7.rule_plan.full_tick_bench.v1";

#[derive(Debug, Clone, Copy)]
pub struct RulePlanBenchRunConfig {
    pub batch_rows: u64,
    pub steady_ticks_matrix: u64,
    pub long_steady_ticks: u64,
    pub parallel_max_in_flight: usize,
    pub row_scales: &'static [usize],
}

impl Default for RulePlanBenchRunConfig {
    fn default() -> Self {
        Self {
            batch_rows: 256,
            steady_ticks_matrix: 16,
            long_steady_ticks: 10_000,
            parallel_max_in_flight: 4,
            row_scales: &[0, 1, 255, 256, 257, 512, 4096],
        }
    }
}

use callbacks::{begin_parallel_governed_plan_before_fifo, finish_full_paged_tick};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PowerExecMode {
    NativeV0,
    WasmSynonymous1Mod,
    WasmSerial4Mod,
    WasmParallel4Mod,
}

impl PowerExecMode {
    fn label(self) -> &'static str {
        match self {
            Self::NativeV0 => "native_v0",
            Self::WasmSynonymous1Mod => "wasm_synonymous_1mod",
            Self::WasmSerial4Mod => "wasm_serial_4mod",
            Self::WasmParallel4Mod => "wasm_parallel_4mod",
        }
    }

    fn node_count(self) -> u32 {
        match self {
            Self::NativeV0 => 0,
            Self::WasmSynonymous1Mod => 1,
            Self::WasmSerial4Mod | Self::WasmParallel4Mod => 4,
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_one_power_full_tick(
    owner: &PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    sealed_worker: &File,
    fx: &GovernedPowerBenchWorld,
    mode: PowerExecMode,
    source_rows: &[[u64; 4]],
    max_in_flight: usize,
) -> (String, u64, usize) {
    let out = {
        let before = owner.roots().clone();
        let mut sink = p.clone();
        let mut q = bench_quota();
        let mut ctx = ControlPageContext::new(
            memory,
            &mut q,
            bench_cbor_work(),
            128_000_000,
            bench_no_stop,
        )
        .unwrap();
        let mut tx = ExecutionTransaction::begin(
            bench_parent(before),
            [8; 32],
            p,
            memory,
            bench_tx_limits(),
        )
        .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, p, &mut sink, &mut ctx, 16_384, BENCH_MAX_OWNED)
                .unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = bench_raw_worker(sealed_worker, &stop);
        let budget = bench_prologue_budget();

        match mode {
            PowerExecMode::NativeV0 => {
                let mut frame = TickFrame::begin(owner, &control).unwrap();
                let orig_start = frame
                    .commands
                    .stage
                    .as_ref()
                    .map_or(0, |s| s.private_event_count());
                let mut total_alloc = 0u64;
                let mut total_unused = 0u64;
                for &row in source_rows {
                    let (a, u) = eval_native_power_row(row);
                    total_alloc = total_alloc.saturating_add(a);
                    total_unused = total_unused.saturating_add(u);
                }
                if !source_rows.is_empty() {
                    let ev = power_summary_event(source_rows.len(), total_alloc, total_unused);
                    frame
                        .publish_system_rule_event(&ev, BENCH_MAX_OWNED)
                        .unwrap();
                }
                let orig_end = frame
                    .commands
                    .stage
                    .as_ref()
                    .map_or(0, |s| s.private_event_count());
                if orig_end > orig_start {
                    let base = frame.base;
                    let reducer_rows = &base.state.module_states;
                    let read_reducer = |key: &str, c: &mut ControlPageContext<'_, _>| {
                        pay_lookup(reducer_rows.len(), key, c)?;
                        Ok(reducer_rows.get(key).map(Vec::as_slice))
                    };
                    for idx in orig_start..orig_end {
                        let _ = frame
                            .run_private_post_event(
                                idx,
                                None,
                                TickRulePrefix {
                                    treasury: &base.state.resources,
                                    read_reducer_state: &read_reducer,
                                },
                                &mut worker,
                                BENCH_MAX_OWNED,
                            )
                            .unwrap_or_else(|_| panic!("bench native post_event failed"));
                    }
                }
                let phase = frame.finish_before_fifo(true).unwrap();
                let (root, backlog_after) = finish_full_paged_tick(phase, &mut worker);
                (root, backlog_after, 0)
            }
            PowerExecMode::WasmSynonymous1Mod | PowerExecMode::WasmSerial4Mod => {
                let mut domain = PowerBenchDomain::new(source_rows.to_vec());
                let out = TickFrame::begin_before_fifo_with_rule_binding(
                    owner,
                    &control,
                    &fx.binding,
                    &budget,
                    &mut domain,
                    &mut worker,
                    &stop,
                    BENCH_MAX_OWNED,
                )
                .unwrap();
                let (root, backlog_after) = finish_full_paged_tick(out.phase, &mut worker);
                (root, backlog_after, 1)
            }
            PowerExecMode::WasmParallel4Mod => {
                let mut domain = PowerBenchDomain::new(source_rows.to_vec());
                let plan = fx.verified_plan().expect("governed 4-mod plan");
                let (phase, peak) = begin_parallel_governed_plan_before_fifo(
                    owner,
                    &control,
                    plan,
                    &budget,
                    &mut domain,
                    &mut worker,
                    &stop,
                    max_in_flight,
                    BENCH_MAX_OWNED,
                )
                .unwrap();
                let (root, backlog_after) = finish_full_paged_tick(phase, &mut worker);
                (root, backlog_after, peak)
            }
        }
    };
    p.clear_ephemeral();
    out
}

fn execute_one_factory_wear_full_tick(
    owner: &PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    sealed_worker: &File,
    fx: &GovernedFactoryWearBenchWorld,
    wasm_enabled: bool,
) -> (String, u64) {
    let pre = if wasm_enabled {
        None
    } else {
        host::span(|t| &mut t.native_before_fifo_ns)
    };
    let out = {
        let before = owner.roots().clone();
        let mut sink = p.clone();
        let mut q = bench_quota();
        let mut ctx = ControlPageContext::new(
            memory,
            &mut q,
            bench_cbor_work(),
            128_000_000,
            bench_no_stop,
        )
        .unwrap();
        let mut tx = ExecutionTransaction::begin(
            bench_parent(before),
            [8; 32],
            p,
            memory,
            bench_tx_limits(),
        )
        .unwrap();
        let control =
            IndexedCommandControl::new(&mut tx, p, &mut sink, &mut ctx, 16_384, BENCH_MAX_OWNED)
                .unwrap();
        let stop = AtomicBool::new(false);
        let mut worker = bench_raw_worker(sealed_worker, &stop);
        let phase = if wasm_enabled {
            let budget = bench_prologue_budget();
            let mut port = BenchFactoryWearPort::new(&owner.state().world);
            TickFrame::begin_before_fifo_with_rule_binding(
                owner,
                &control,
                &fx.binding,
                &budget,
                &mut port,
                &mut worker,
                &stop,
                BENCH_MAX_OWNED,
            )
            .unwrap()
            .phase
        } else {
            TickFrame::begin_native_v0_shadow_before_fifo(
                owner,
                &control,
                FactoryDepreciationRoute::WithModules(&mut worker),
                BENCH_MAX_OWNED,
            )
            .unwrap_or_else(|_| panic!("bench native factory_wear begin_before_fifo failed"))
        };
        drop(pre);
        finish_full_paged_tick(phase, &mut worker)
    };
    p.clear_ephemeral();
    out
}

#[allow(clippy::too_many_arguments)]
fn measure_power_scenario(
    sealed_worker: &File,
    scenario_id: String,
    topology: PowerBenchTopology,
    mode: PowerExecMode,
    row_count: usize,
    batch_rows: u64,
    subscriber_fanout: u32,
    steady_ticks: u64,
    max_in_flight: usize,
    artifact_digests_out: &mut BTreeMap<String, String>,
) -> BenchScenarioJson {
    let shape = match mode {
        PowerExecMode::NativeV0 => None,
        PowerExecMode::WasmSynonymous1Mod => Some(PowerBenchPlanShape::Synonymous1Mod),
        PowerExecMode::WasmSerial4Mod | PowerExecMode::WasmParallel4Mod => {
            Some(PowerBenchPlanShape::FourMod(topology))
        }
    };
    let memory = MemoryBudget::new(4 << 30, 0).unwrap();
    let fx =
        GovernedPowerBenchWorld::build(shape, row_count, batch_rows, subscriber_fanout, &memory);
    for (k, v) in &fx.artifact_digests {
        artifact_digests_out.insert(k.clone(), v.clone());
    }
    let pending_before = fx.target_world.pending_actions.len() as u64;
    let (owner, p) = bootstrap_bench_owner((*fx.target_world).clone(), &memory);
    let mem_baseline = memory.used();
    let rows = deterministic_power_rows(row_count);

    // 1. Isolated cold-start tick (never mixed into steady-state `samples_ns`).
    let t_cold = Instant::now();
    let (cold_root, cold_backlog_after, cold_peak) = execute_one_power_full_tick(
        &owner,
        &p,
        &memory,
        sealed_worker,
        &fx,
        mode,
        &rows,
        max_in_flight,
    );
    let cold_start_ns = u64::try_from(t_cold.elapsed().as_nanos()).unwrap_or(u64::MAX);
    assert_eq!(memory.used(), mem_baseline);
    if mode == PowerExecMode::WasmParallel4Mod
        && topology == PowerBenchTopology::DiamondFanin
        && row_count > 0
    {
        assert!(
            cold_peak >= 2,
            "parallel 4-mod diamond_fanin must dispatch >= 2 workers concurrently"
        );
    }

    // 2. Steady-state ticks under `BoundedWorkerObservationGuardV1`.
    let _ = try_reset_self_vm_hwm_v1();
    let obs_guard = enable_bounded_worker_observation_v1();
    let mut worker_trace = support::WorkerTrace::new(steady_ticks);
    let mut samples_ns = Vec::with_capacity(steady_ticks as usize);
    let mut rss_checkpoints_1000_kib = Vec::new();
    let mut last_backlog_after = cold_backlog_after;
    let mut host_ticks = Vec::with_capacity(steady_ticks as usize);
    let wall_start = Instant::now();
    for tick_idx in 1..=steady_ticks {
        let capture = host::Capture::for_graph();
        let t0 = Instant::now();
        let (root, backlog_after, _) = execute_one_power_full_tick(
            &owner,
            &p,
            &memory,
            sealed_worker,
            &fx,
            mode,
            &rows,
            max_in_flight,
        );
        let dt = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        samples_ns.push(dt.max(1));
        if let Some(capture) = capture {
            capture.finish_into(&mut host_ticks, &root);
        }
        worker_trace.record(obs_guard.delta());
        assert_eq!(root, cold_root);
        assert_eq!(memory.used(), mem_baseline);
        last_backlog_after = backlog_after;
        if tick_idx % 1_000 == 0 {
            rss_checkpoints_1000_kib.push(sample_linux_process_rss_v1().parent_vm_rss_kib);
        }
    }
    let total_wall_ns = u64::try_from(wall_start.elapsed().as_nanos())
        .unwrap_or(u64::MAX)
        .max(1);
    let delta = obs_guard.delta();
    drop(obs_guard);
    let rss = sample_linux_process_rss_v1();

    if row_count == 0 {
        assert_eq!(delta.completed_calls, 0);
        assert_eq!(delta.spawns_succeeded, 0);
    }

    BenchScenarioJson {
        wear_progress: None,
        graph_progress: None,
        scenario_id,
        workload_shape: topology.label().into(),
        mode: mode.label().into(),
        state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
        row_count: row_count as u64,
        batch_rows,
        group_count: 1,
        node_count: mode.node_count(),
        subscriber_fanout,
        cold_start_ns,
        steady_state_ticks: steady_ticks,
        samples_ns,
        total_wall_ns,
        pending_fifo_backlog_before: pending_before,
        pending_fifo_backlog_after: last_backlog_after,
        host_ticks,
        worker_ticks: worker_trace.ticks,
        worker_calls: delta.completed_calls,
        worker_spawns: delta.spawns_succeeded,
        parallel_worker_spawns: delta.parallel_spawns_succeeded,
        request_wire_bytes: delta.request_wire_bytes,
        response_wire_bytes: delta.response_wire_bytes,
        fuel_used_total: delta.fuel_used_total,
        state_root_after: cold_root,
        rss: BenchRssSampleJson {
            parent_vm_rss_kib: rss.parent_vm_rss_kib,
            parent_vm_hwm_kib: rss.parent_vm_hwm_kib,
            waited_child_max_rss_kib: rss.waited_child_max_rss_kib,
            cgroup_memory_peak_bytes: rss.cgroup_memory_peak_bytes,
            exact_tree_peak: rss.exact_tree_peak,
        },
        rss_checkpoints_1000_kib,
    }
}

#[allow(clippy::too_many_arguments)]
fn measure_factory_wear_scenario(
    active: Option<usize>,
    mut cpu: Option<&mut factory_wear_bench::ThreadTimer>,
    sealed_worker: &File,
    scenario_id: String,
    wasm_enabled: bool,
    factory_count: usize,
    batch_rows: u64,
    steady_ticks: u64,
    artifact_digests_out: &mut BTreeMap<String, String>,
) -> BenchScenarioJson {
    let memory = MemoryBudget::new(2 << 30, 0).unwrap();
    let mut fx =
        GovernedFactoryWearBenchWorld::build(factory_count, batch_rows, wasm_enabled, &memory);
    let mut workload_shape = "factory_wear_v1_f8_candidate".to_string();
    if let Some(count) = active {
        workload_shape = format!("factory_wear_v1_active_{count}");
        for (idx, factory) in fx.target_world.state.factories.values_mut().enumerate() {
            factory.spec.maintenance_per_tick = i64::from(idx < count);
        }
    }
    artifact_digests_out.insert(
        "module.rule_plan.factory_wear_v1@0.1.0".into(),
        fx.wasm_sha256.clone(),
    );
    let pending_before = fx.target_world.pending_actions.len() as u64;
    let (owner, p) = bootstrap_bench_owner((*fx.target_world).clone(), &memory);
    let mem_baseline = memory.used();

    let t_cold = Instant::now();
    let (cold_root, cold_backlog_after) =
        execute_one_factory_wear_full_tick(&owner, &p, &memory, sealed_worker, &fx, wasm_enabled);
    let cold_start_ns = u64::try_from(t_cold.elapsed().as_nanos()).unwrap_or(u64::MAX);
    assert_eq!(memory.used(), mem_baseline);

    let _ = try_reset_self_vm_hwm_v1();
    let obs_guard = enable_bounded_worker_observation_v1();
    let mut worker_trace = support::WorkerTrace::new(steady_ticks);
    let mut samples_ns = Vec::with_capacity(steady_ticks as usize);
    let mut rss_checkpoints_1000_kib = Vec::new();
    let mut last_backlog_after = cold_backlog_after;
    let mut host_ticks = Vec::with_capacity(steady_ticks as usize);
    let wall_start = Instant::now();
    for tick_idx in 1..=steady_ticks {
        let capture = host::Capture::for_benchmark();
        let start_cpu = cpu.as_ref().map(|timer| timer.start());
        let t0 = Instant::now();
        let (root, backlog_after) = execute_one_factory_wear_full_tick(
            &owner,
            &p,
            &memory,
            sealed_worker,
            &fx,
            wasm_enabled,
        );
        let dt = u64::try_from(t0.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if let (Some(timer), Some(start)) = (cpu.as_mut(), start_cpu) {
            timer.finish(start);
        }
        samples_ns.push(dt.max(1));
        if let Some(capture) = capture {
            capture.finish_into(&mut host_ticks, &root);
        }
        worker_trace.record(obs_guard.delta());
        assert_eq!(root, cold_root);
        assert_eq!(memory.used(), mem_baseline);
        last_backlog_after = backlog_after;
        if tick_idx % 1_000 == 0 {
            rss_checkpoints_1000_kib.push(sample_linux_process_rss_v1().parent_vm_rss_kib);
        }
    }
    let total_wall_ns = u64::try_from(wall_start.elapsed().as_nanos())
        .unwrap_or(u64::MAX)
        .max(1);
    let delta = obs_guard.delta();
    drop(obs_guard);
    let rss = sample_linux_process_rss_v1();

    if !wasm_enabled || factory_count == 0 {
        assert_eq!(delta.completed_calls, 0);
        assert_eq!(delta.spawns_succeeded, 0);
    }

    BenchScenarioJson {
        wear_progress: None,
        graph_progress: None,
        scenario_id,
        workload_shape,
        mode: if wasm_enabled {
            "wasm_synonymous_1mod".into()
        } else {
            "native_v0".into()
        },
        state_progression: STATE_PROGRESSION_FIXED_SNAPSHOT_SHADOW_TICK.into(),
        row_count: factory_count as u64,
        batch_rows,
        group_count: 1,
        node_count: u32::from(wasm_enabled),
        subscriber_fanout: 0,
        cold_start_ns,
        steady_state_ticks: steady_ticks,
        samples_ns,
        total_wall_ns,
        pending_fifo_backlog_before: pending_before,
        pending_fifo_backlog_after: last_backlog_after,
        host_ticks,
        worker_ticks: worker_trace.ticks,
        worker_calls: delta.completed_calls,
        worker_spawns: delta.spawns_succeeded,
        parallel_worker_spawns: delta.parallel_spawns_succeeded,
        request_wire_bytes: delta.request_wire_bytes,
        response_wire_bytes: delta.response_wire_bytes,
        fuel_used_total: delta.fuel_used_total,
        state_root_after: cold_root,
        rss: BenchRssSampleJson {
            parent_vm_rss_kib: rss.parent_vm_rss_kib,
            parent_vm_hwm_kib: rss.parent_vm_hwm_kib,
            waited_child_max_rss_kib: rss.waited_child_max_rss_kib,
            cgroup_memory_peak_bytes: rss.cgroup_memory_peak_bytes,
            exact_tree_peak: rss.exact_tree_peak,
        },
        rss_checkpoints_1000_kib,
    }
}

/// Run the full-tick `RulePlan` benchmark suite over an authenticated kernel-sealed
/// worker descriptor and write compact-per-scenario JSON (`oasis7.rule_plan.full_tick_bench.v1`).
pub fn run_full_tick_rule_plan_benchmark_to_json(
    sealed_worker: &File,
    worker_sha256: &str,
    rustc_version: &str,
    out_path: &Path,
    cfg: RulePlanBenchRunConfig,
) -> Result<(), String> {
    let _sizing = host::configure_sizing();
    if cfg.long_steady_ticks == 0 || cfg.steady_ticks_matrix == 0 || cfg.batch_rows == 0 {
        return Err("benchmark ticks and batch rows must be positive".into());
    }
    bench_checks::verify_row_shuffle_and_batch_boundary_invariance(sealed_worker);

    let mut artifact_digests = BTreeMap::new();
    let mut scenarios = Vec::new();

    // A separate process owns one uninterrupted boundary run. Do not
    // multiply a long sample by the short callback permutations.
    if let Some(rows) = std::env::var_os("OASIS7_BENCH_COMMITTED_ROWS") {
        if cfg.long_steady_ticks != 10_000
            || cfg.batch_rows != 256
            || std::env::var_os("OASIS7_BENCH_ADVANCING_BOUNDARY").is_none()
        {
            return Err("committed probe requires 10000 ticks and the 256-row boundary".into());
        }
        let row_scales: &'static [usize] = match rows.to_str() {
            Some("256") => &[256],
            Some("257") => &[257],
            _ => return Err("expected 256 or 257 committed rows".into()),
        };
        let stop = AtomicBool::new(false);
        let flag = std::hint::black_box(&stop);
        let worker = advancing::AdvancingWorker {
            sealed_worker,
            cancel: move || flag.load(Ordering::Acquire),
            shared_stop: Some(flag),
        };
        advancing::measure_suite(
            worker,
            RulePlanBenchRunConfig { row_scales, ..cfg },
            &mut artifact_digests,
            &mut scenarios,
        );
        return write_bench_report_json(
            "oasis7.rule_plan.committed_shared.v1",
            rustc_version,
            worker_sha256,
            artifact_digests,
            &scenarios,
            out_path,
        );
    }

    // 1. 4-mode power-allocation matrix across all configured row scales (`0..=4096`)
    //    on `diamond_fanin`. `NativeV0` and `WasmSynonymous1Mod` share the 1-module
    //    governed manifest digest (`state_root_after` byte-identical), while
    //    `WasmSerial4Mod` and `WasmParallel4Mod` share the 4-module governed manifest
    //    digest (`state_root_after` byte-identical between serial and parallel DAGs).
    let mut diamond_chain_rows_1mod_root: Option<String> = None;
    let target_chain_rows = if cfg.row_scales.contains(&256) {
        Some(256)
    } else {
        cfg.row_scales.last().copied()
    };
    for &rows in cfg.row_scales {
        let mut root_1mod: Option<String> = None;
        let mut root_4mod: Option<String> = None;
        for mode in [
            PowerExecMode::NativeV0,
            PowerExecMode::WasmSynonymous1Mod,
            PowerExecMode::WasmSerial4Mod,
            PowerExecMode::WasmParallel4Mod,
        ] {
            let sid = format!("diamond_r{rows}_{}", mode.label());
            let sc = measure_power_scenario(
                sealed_worker,
                sid,
                PowerBenchTopology::DiamondFanin,
                mode,
                rows,
                cfg.batch_rows,
                0,
                cfg.steady_ticks_matrix,
                cfg.parallel_max_in_flight,
                &mut artifact_digests,
            );
            let slot = match mode {
                PowerExecMode::NativeV0 | PowerExecMode::WasmSynonymous1Mod => &mut root_1mod,
                PowerExecMode::WasmSerial4Mod | PowerExecMode::WasmParallel4Mod => &mut root_4mod,
            };
            if let Some(exp) = slot {
                assert_eq!(
                    &sc.state_root_after, exp,
                    "state_root_after mismatch at rows={rows} mode={:?}",
                    mode
                );
            } else {
                *slot = Some(sc.state_root_after.clone());
            }
            scenarios.push(sc);
        }
        if Some(rows) == target_chain_rows {
            diamond_chain_rows_1mod_root = root_1mod;
        }
    }

    // 2. Depth-4 `long_chain_4` topology comparison (`256` rows) across all 4 modes.
    if let Some(chain_rows) = target_chain_rows {
        let mut root_1mod: Option<String> = None;
        let mut root_4mod: Option<String> = None;
        for mode in [
            PowerExecMode::NativeV0,
            PowerExecMode::WasmSynonymous1Mod,
            PowerExecMode::WasmSerial4Mod,
            PowerExecMode::WasmParallel4Mod,
        ] {
            let sid = format!("chain4_r{chain_rows}_{}", mode.label());
            let sc = measure_power_scenario(
                sealed_worker,
                sid,
                PowerBenchTopology::LongChain4,
                mode,
                chain_rows,
                cfg.batch_rows,
                0,
                cfg.steady_ticks_matrix,
                cfg.parallel_max_in_flight,
                &mut artifact_digests,
            );
            let slot = match mode {
                PowerExecMode::NativeV0 | PowerExecMode::WasmSynonymous1Mod => &mut root_1mod,
                PowerExecMode::WasmSerial4Mod | PowerExecMode::WasmParallel4Mod => &mut root_4mod,
            };
            if let Some(exp) = slot {
                assert_eq!(&sc.state_root_after, exp);
            } else {
                *slot = Some(sc.state_root_after.clone());
            }
            scenarios.push(sc);
        }
        if let (Some(d_root), Some(c_root)) = (&diamond_chain_rows_1mod_root, &root_1mod) {
            assert_eq!(d_root, c_root);
        }

        // 3. Subscriber fanout (`1`, `2` matching subscribers + `4` non-matching
        //    active subscriptions) across all 4 modes.
        for fanout in [1u32, 2u32] {
            let mut fanout_1mod: Option<String> = None;
            let mut fanout_4mod: Option<String> = None;
            for mode in [
                PowerExecMode::NativeV0,
                PowerExecMode::WasmSynonymous1Mod,
                PowerExecMode::WasmSerial4Mod,
                PowerExecMode::WasmParallel4Mod,
            ] {
                let sid = format!("diamond_r{chain_rows}_fanout{fanout}_{}", mode.label());
                let sc = measure_power_scenario(
                    sealed_worker,
                    sid,
                    PowerBenchTopology::DiamondFanin,
                    mode,
                    chain_rows,
                    cfg.batch_rows,
                    fanout,
                    cfg.steady_ticks_matrix,
                    cfg.parallel_max_in_flight,
                    &mut artifact_digests,
                );
                let slot = match mode {
                    PowerExecMode::NativeV0 | PowerExecMode::WasmSynonymous1Mod => &mut fanout_1mod,
                    PowerExecMode::WasmSerial4Mod | PowerExecMode::WasmParallel4Mod => {
                        &mut fanout_4mod
                    }
                };
                if let Some(exp) = slot {
                    assert_eq!(&sc.state_root_after, exp);
                } else {
                    *slot = Some(sc.state_root_after.clone());
                }
                scenarios.push(sc);
            }
        }
    }

    factory_wear_bench::measure_matrix(sealed_worker, cfg, &mut artifact_digests, &mut scenarios);

    // Keep the pointer arm in the original report. Reverse the whole order
    // between paired runs so each callback sees both positions.
    let order = std::env::var_os("OASIS7_BENCH_CHARGE_DISPATCH");
    let signals = std::env::var_os("OASIS7_BENCH_CHARGE_SIGNAL").is_some();
    let boundary = std::env::var_os("OASIS7_BENCH_ADVANCING_BOUNDARY").is_some();
    if boundary
        && (!signals || order.is_none() || cfg.batch_rows != 256 || !cfg.row_scales.contains(&256))
    {
        return Err("advancing boundary needs signal dispatch and 256-row batches".into());
    }
    let crossover = std::env::var_os("OASIS7_BENCH_CALLBACK_CROSSOVER");
    if crossover.is_some() && !boundary {
        return Err("callback crossover requires the advancing boundary".into());
    }
    let extras = |digests: &BTreeMap<String, String>, first: bool| -> Result<(), String> {
        let report = |arm: &str, rows: Vec<BenchScenarioJson>, digests| {
            write_bench_report_json(
                &format!("oasis7.rule_plan.advancing_{arm}.v1"),
                rustc_version,
                worker_sha256,
                digests,
                &rows,
                &out_path.with_extension(format!("{arm}.json")),
            )
        };
        let concrete = || {
            let worker = advancing::AdvancingWorker {
                sealed_worker,
                cancel: bench_no_stop,
                shared_stop: None,
            };
            let (rows, hashes) = advancing::measure_extra(worker, cfg, digests);
            report("concrete", rows, hashes)
        };
        // Stage S1 local control does not capture the worker's stop flag.
        let local = |config, arm| {
            let worker = advancing::AdvancingWorker {
                sealed_worker,
                cancel: || false,
                shared_stop: None,
            };
            let (rows, hashes) = advancing::measure_extra(worker, config, digests);
            report(arm, rows, hashes)
        };
        // Stress a captured atomic load without cancelling timed work.
        let shared = |config, arm| {
            let stop = AtomicBool::new(false);
            let flag = std::hint::black_box(&stop);
            let worker = advancing::AdvancingWorker {
                sealed_worker,
                cancel: move || flag.load(Ordering::Acquire),
                shared_stop: Some(flag),
            };
            let (rows, hashes) = advancing::measure_extra(worker, config, digests);
            report(arm, rows, hashes)
        };
        // Only the extra signal runs cross the boundary. Reverse both
        // callback and row order, keeping the ordinary matrix unchanged.
        let edge = RulePlanBenchRunConfig {
            row_scales: &[257],
            ..cfg
        };
        if let Some(pass) = &crossover {
            // Six Williams sequences. Each traced / plain pair uses exact
            // reversals, so a callback and row count do not share one order.
            let mut slots = match pass.to_str() {
                Some("base" | "candidate") => [0, 1, 5, 2, 4, 3],
                Some("base1" | "base2") => [1, 2, 0, 3, 5, 4],
                Some("candidate1" | "candidate2") => [2, 3, 1, 4, 0, 5],
                _ => return Err("unknown callback crossover pass".into()),
            };
            if first {
                concrete()?;
            } else {
                slots.reverse();
            }
            for slot in slots {
                let config = if slot < 3 { cfg } else { edge };
                let arm = [
                    "local",
                    "captured",
                    "shared",
                    "edge_local",
                    "edge_captured",
                    "edge_shared",
                ][slot];
                eprintln!("callback-slot={arm}");
                match slot % 3 {
                    0 => local(config, arm)?,
                    1 => {
                        // Match the shared callback's capture width and Worker
                        // stop wiring. The extra signal is thread-local only.
                        let stop = AtomicBool::new(false);
                        let signal = std::cell::Cell::new(false);
                        let flag = std::hint::black_box(&signal);
                        let worker = advancing::AdvancingWorker {
                            sealed_worker,
                            cancel: move || flag.get(),
                            shared_stop: Some(std::hint::black_box(&stop)),
                        };
                        let (rows, hashes) = advancing::measure_extra(worker, config, digests);
                        report(arm, rows, hashes)?;
                    }
                    _ => shared(config, arm)?,
                }
            }
            if !first {
                concrete()?;
            }
            return Ok(());
        }
        if first {
            concrete()?;
            if signals {
                if boundary {
                    shared(edge, "edge_shared")?;
                }
                shared(cfg, "shared")?;
                if boundary {
                    local(edge, "edge_local")?;
                }
                local(cfg, "local")?;
            }
        } else {
            if signals {
                local(cfg, "local")?;
                if boundary {
                    local(edge, "edge_local")?;
                }
                shared(cfg, "shared")?;
                if boundary {
                    shared(edge, "edge_shared")?;
                }
            }
            concrete()?;
        }
        Ok(())
    };
    if let Some(position) = &order {
        assert!(position == "first" || position == "last");
        eprintln!("charge-dispatch={}", position.to_string_lossy());
        if position == "first" {
            extras(&artifact_digests, true)?;
        }
    }
    let worker = advancing::AdvancingWorker {
        sealed_worker,
        cancel: bench_no_stop as fn() -> bool,
        shared_stop: None,
    };
    advancing::measure_suite(worker, cfg, &mut artifact_digests, &mut scenarios);
    if order.is_some_and(|position| position == "last") {
        extras(&artifact_digests, false)?;
    }

    write_bench_report_json(
        RULE_PLAN_BENCH_SCHEMA_V1,
        rustc_version,
        worker_sha256,
        artifact_digests,
        &scenarios,
        out_path,
    )
}
