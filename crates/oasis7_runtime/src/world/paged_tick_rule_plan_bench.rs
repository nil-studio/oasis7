//! Deterministic Linux full-tick `RulePlan` benchmark harness (#9170).
//!
//! Exercises complete end-to-end paged ticks (`RulePlan` or `NativeV0` prologue ->
//! `post_event` subscriber routing -> `drain_native_fifo` -> `settle_economy` ->
//! `settle_world_rules` -> `settle_builtin_gameplay` -> `settle_organization` ->
//! `settle_epochs` -> `prefix_state_root`) across:
//! - Modes: `native_v0`, `wasm_synonymous_1mod`, `wasm_serial_4mod`, `wasm_parallel_4mod`
//! - Topologies: `power_diamond_fanin`, `power_long_chain_4`, and F8 candidate
//!   `factory_wear_v1` (`182,572`-byte `rule_factory_wear_v0_1_0.bin`)
//! - Scales: `0`, `1`, `255`, `256`, `257`, `512`, `4096` rows (`batch_rows = 256`)
//! - Subscriber fanout: `0`, `1`, `2` (+ non-matching active subscriptions)
//! - Cold-start separated from repeated fixed-snapshot disposable shadow-tick
//!   runs (`state_progression = "fixed_snapshot_shadow_tick"`), plus `10,000`-tick
//!   parent/worker RSS & ephemeral-node reclamation runs with `1,000`-tick RSS
//!   checkpoints (`Active-Path-Impact: None`).

#[path = "paged_tick_rule_plan_bench_guests.rs"]
mod guests;

#[path = "paged_tick_rule_plan_bench_host.rs"]
pub(in crate::world) mod host;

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

struct ParallelFrameCallbacks<'cb, 'frame, 'io, 'parent, 'ctx, 'w, C, D> {
    frame: &'cb mut TickFrame<'frame, 'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
    domain: &'cb mut D,
    plan: &'cb VerifiedActiveRulePlan,
    routing_worker: RawCommandWorker<'w>,
    route_failure: Option<EventRouteFailure>,
    maximum: usize,
}

impl<C, D> RulePlanFrameCallbacks for ParallelFrameCallbacks<'_, '_, '_, '_, '_, '_, C, D>
where
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<BenchPages, BenchPages, C>,
{
    fn current_private_event_count(&self) -> usize {
        self.frame
            .commands
            .stage
            .as_ref()
            .map_or(0, |s| s.private_event_count())
    }

    fn enter_group_candidate(
        &mut self,
        _index: usize,
        group: &RuleGroupV1,
        proj: &crate::world::governed_rule_plan_binding::VerifiedGroupProjection,
    ) -> Result<RuleHashV1, PaidRuleAdapterError> {
        let bad = |p: PortError| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(p));
        let metering_hash = self.plan.metering_schedule_hash();
        let max_artifact = self.plan.node_limits().artifact_bytes;
        let base = self.frame.base;
        let module_view = self.frame.modules.view();
        if group.nodes.len() != proj.nodes.len() {
            return Err(bad(PortError::InvalidData));
        }
        self.frame
            .contribute(|ctx| {
                for (node, proj_node) in group.nodes.iter().zip(&proj.nodes) {
                    base.verify_live_rule_node_candidate(
                        module_view,
                        node,
                        &proj_node.artifact_identity,
                        &metering_hash,
                        max_artifact,
                        ctx,
                    )
                    .map_err(|e| match e {
                        crate::world::rule_plan_compile_candidate::PlanCandidateError::Control(
                            c,
                        ) => PagedActionError::Page(c),
                        _ => PagedActionError::Invalid("live rule node verification failed"),
                    })?;
                }
                Ok(())
            })
            .map_err(|e| match e {
                PagedActionError::Page(c) => PaidRuleAdapterError::from(c),
                _ => bad(PortError::Refused),
            })?;
        self.frame
            .compute_rule_candidate_read_point(self.domain, self.maximum)
            .map_err(|e| match e {
                PagedActionError::Page(c) => PaidRuleAdapterError::from(c),
                _ => bad(PortError::Refused),
            })
    }

    fn freeze_source(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        self.domain
            .freeze_group(self.frame, binding, source, max_rows, max_columns)
    }

    fn stage_sink(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        self.domain
            .stage_terminal(self.frame, binding, sink, rows, self.maximum)
    }

    fn route_group_original_events(
        &mut self,
        orig_start: usize,
        orig_end: usize,
    ) -> Result<usize, PaidRuleAdapterError> {
        if orig_start >= orig_end {
            return Ok(0);
        }
        let base = self.frame.base;
        let reducer_rows = &base.state.module_states;
        let read_reducer = |key: &str, ctx: &mut ControlPageContext<'_, C>| {
            pay_lookup(reducer_rows.len(), key, ctx)?;
            Ok(reducer_rows.get(key).map(Vec::as_slice))
        };
        let mut total_routes = 0usize;
        for event_idx in orig_start..orig_end {
            let delivered = self
                .frame
                .run_private_post_event(
                    event_idx,
                    None,
                    TickRulePrefix {
                        treasury: &base.state.resources,
                        read_reducer_state: &read_reducer,
                    },
                    &mut self.routing_worker,
                    self.maximum,
                )
                .map_err(|route_err| {
                    let (kind, budget) = match &route_err {
                        EventRouteFailure::Fatal(PagedActionError::Page(c)) => {
                            let preserved = match c {
                                ControlPageError::Poisoned => {
                                    PaidRuleBudgetError::Control(ControlPageError::Poisoned)
                                }
                                _ => PaidRuleBudgetError::Control(ControlPageError::Invalid(
                                    "post_event control failure",
                                )),
                            };
                            (PaidRuleFailureKind::Control, preserved)
                        }
                        _ => (
                            PaidRuleFailureKind::Logical(PortError::Refused),
                            PaidRuleBudgetError::Logical(PortError::Refused),
                        ),
                    };
                    self.route_failure = Some(route_err);
                    PaidRuleAdapterError::new(kind, budget, None, None)
                })?;
            total_routes = total_routes.saturating_add(delivered);
        }
        Ok(total_routes)
    }
}

#[allow(clippy::too_many_arguments)]
fn begin_parallel_governed_plan_before_fifo<'frame, 'io, 'parent, 'ctx, C, D>(
    owner: &'frame PagedActionWorld<BenchPages>,
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
    plan: &VerifiedActiveRulePlan,
    budget: &RulePlanPrologueBudget,
    domain: &mut D,
    worker: &mut RawCommandWorker<'_>,
    stop: &AtomicBool,
    max_in_flight: usize,
    maximum: usize,
) -> Result<
    (
        TickBeforeFifo<'frame, 'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
        usize,
    ),
    RulePlanPrologueFailure,
>
where
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<BenchPages, BenchPages, C>,
{
    let res = prepare_parallel_governed_plan_before_fifo(
        owner,
        control,
        plan,
        budget,
        domain,
        worker,
        stop,
        max_in_flight,
        maximum,
    );
    if res.is_err() {
        let failed = || ControlPageError::Invalid("parallel rule-plan prologue aborted");
        control.with_io(|tx, _, _, ctx| {
            let _ = tx.contribute::<(), _>(|_| Err(failed()));
            let _ = ctx.contribute::<(), _>(|_| Err(failed()));
        });
    }
    res
}

#[allow(clippy::too_many_arguments)]
fn prepare_parallel_governed_plan_before_fifo<'frame, 'io, 'parent, 'ctx, C, D>(
    owner: &'frame PagedActionWorld<BenchPages>,
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
    plan: &VerifiedActiveRulePlan,
    budget: &RulePlanPrologueBudget,
    domain: &mut D,
    worker: &mut RawCommandWorker<'_>,
    stop: &AtomicBool,
    max_in_flight: usize,
    maximum: usize,
) -> Result<
    (
        TickBeforeFifo<'frame, 'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
        usize,
    ),
    RulePlanPrologueFailure,
>
where
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<BenchPages, BenchPages, C>,
{
    if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
        return Err(
            PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(PortError::Cancelled)).into(),
        );
    }
    let mut frame = TickFrame::begin(owner, control)?;
    let time = frame.clock.time();
    let journal_limit = frame.base.runtime_memory_limits.max_journal_events.max(1);
    let initial_journal_height = frame.base.journal.events.len().min(journal_limit) as u64;
    let world_id = frame.stage_s1_parent_roots.world_id.clone();
    let parent_roots_digest = control.with_io(|tx, _, _, _| tx.parent_fence().parent_roots);
    let execution_id = compute_rule_execution_id(
        &world_id,
        plan.activation_id(),
        plan.plan_hash(),
        time,
        initial_journal_height,
        &parent_roots_digest,
    );

    let (precomputed, _precomputed_fee) = {
        let base = frame.base;
        let module_view = frame.modules.view();
        let governance = &frame.governance;
        let prep_work = copy_work(&budget.cbor_work);
        let floor = ControlBudgetFloor {
            visits: budget.floor.visits,
            work_bytes: budget.floor.work_bytes,
            ordinary_bytes: budget.floor.ordinary_bytes,
            nodes: budget.floor.nodes,
            read_bytes: budget.floor.read_bytes,
            write_bytes: budget.floor.write_bytes,
            operations: budget.floor.operations,
        };
        let mut sidecar: Option<PaidRuleAdapterError> = None;
        let tx_res: Result<_, PagedActionError> = control.with_io(|tx, _, _, ctx| {
            tx.contribute(|_| {
                let live_manifest = governance.manifest(ctx)?;
                let pair = prepare_verified_plan_groups(
                    base,
                    live_manifest,
                    module_view,
                    plan,
                    time,
                    initial_journal_height,
                    prep_work,
                    ctx,
                )
                .map_err(|e| {
                    sidecar = Some(e);
                    PagedActionError::Invalid("parallel rule-plan group prep failed")
                })?;
                ctx.with_protected_budget(floor, |r| r.check())?;
                Ok(pair)
            })
        });
        match tx_res {
            Ok(pair) => pair,
            Err(err) => {
                if let Some(a) = sidecar {
                    return Err(RulePlanPrologueFailure::RuleAdapter(a));
                }
                return Err(RulePlanPrologueFailure::Control(err));
            }
        }
    };

    let initial_read_point = frame.compute_rule_candidate_read_point(domain, maximum)?;
    let routing_worker = clone_worker(worker);
    let exec_worker = clone_worker(worker);
    let exec_work = copy_work(&budget.cbor_work);
    let mut backing = IndexedControlFloorBacking::new(control, &budget.floor);
    let mut callbacks = ParallelFrameCallbacks {
        frame: &mut frame,
        domain,
        plan,
        routing_worker,
        route_failure: None,
        maximum,
    };
    let res = execute_parallel_rule_plan_on_backing(
        &mut backing,
        stop,
        plan,
        &precomputed,
        execution_id,
        initial_read_point,
        time,
        initial_journal_height,
        budget.logical_limit,
        budget.later_bounds,
        &exec_worker,
        exec_work,
        max_in_flight,
        &mut callbacks,
    );
    match res {
        Ok(out) => {
            drop(out.held_ordinary);
            let phase = frame.finish_before_fifo(true)?;
            Ok((phase, out.peak_in_flight))
        }
        Err(err) => {
            if let Some(rf) = callbacks.route_failure.take() {
                return Err(RulePlanPrologueFailure::EventRoute(rf));
            }
            Err(RulePlanPrologueFailure::RuleAdapter(err))
        }
    }
}

impl<C, D> RulePlanFrameCallbacks for &mut ParallelFrameCallbacks<'_, '_, '_, '_, '_, '_, C, D>
where
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<BenchPages, BenchPages, C>,
{
    fn current_private_event_count(&self) -> usize {
        (**self).current_private_event_count()
    }
    fn enter_group_candidate(
        &mut self,
        index: usize,
        group: &RuleGroupV1,
        proj: &crate::world::governed_rule_plan_binding::VerifiedGroupProjection,
    ) -> Result<RuleHashV1, PaidRuleAdapterError> {
        (**self).enter_group_candidate(index, group, proj)
    }
    fn freeze_source(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        (**self).freeze_source(binding, source, max_rows, max_columns)
    }
    fn stage_sink(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        (**self).stage_sink(binding, sink, rows)
    }
    fn route_group_original_events(
        &mut self,
        orig_start: usize,
        orig_end: usize,
    ) -> Result<usize, PaidRuleAdapterError> {
        (**self).route_group_original_events(orig_start, orig_end)
    }
}

fn finish_full_paged_tick<C: FnMut() -> bool>(
    phase: TickBeforeFifo<'_, '_, '_, '_, BenchPages, BenchPages, C>,
    worker: &mut RawCommandWorker<'_>,
) -> (String, u64) {
    let fifo_time = host::span(|t| &mut t.fifo_ns);
    let fifo = phase
        .drain_native_fifo(worker, BENCH_MAX_OWNED)
        .unwrap_or_else(|_| panic!("bench drain_native_fifo failed"));
    drop(fifo_time);
    let settle = host::span(|t| &mut t.settle_ns);
    let done = fifo
        .settle_economy(worker, BENCH_MAX_OWNED, |_| Ok(()))
        .unwrap_or_else(|_| panic!("bench settle_economy failed"))
        .settle_world_rules(worker, BENCH_MAX_OWNED)
        .unwrap_or_else(|_| panic!("bench settle_world_rules failed"))
        .settle_builtin_gameplay(worker, BENCH_MAX_OWNED)
        .unwrap_or_else(|_| panic!("bench settle_builtin_gameplay failed"))
        .settle_organization(worker, BENCH_MAX_OWNED)
        .unwrap_or_else(|_| panic!("bench settle_organization failed"))
        .settle_epochs(worker, BENCH_MAX_OWNED)
        .unwrap_or_else(|_| panic!("bench settle_epochs failed"));
    drop(settle);
    let _output = host::span(|t| &mut t.output_ns);
    let mut frame = done.frame;
    let root = (*frame.prefix_state_root(BENCH_MAX_OWNED).unwrap()).clone();
    let remaining_front = frame
        .control
        .with_io(|tx, source, _, ctx| read_indexed_action_front(tx, source, ctx, BENCH_MAX_OWNED))
        .unwrap_or_else(|_| panic!("bench read_indexed_action_front failed"));
    assert!(
        remaining_front.is_none(),
        "head-of-FIFO action must be drained during full paged tick"
    );
    let backlog_after = u64::from(remaining_front.is_some());
    (root, backlog_after)
}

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
    let wall_start = Instant::now();
    for tick_idx in 1..=steady_ticks {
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
        host_ticks: Vec::new(),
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
        let capture = host::Capture::begin();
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
        samples_ns.push(dt.max(1));
        host_ticks.push(capture.finish());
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
    if cfg.long_steady_ticks == 0 || cfg.steady_ticks_matrix == 0 || cfg.batch_rows == 0 {
        return Err("benchmark ticks and batch rows must be positive".into());
    }
    bench_checks::verify_row_shuffle_and_batch_boundary_invariance(sealed_worker);

    let mut artifact_digests = BTreeMap::new();
    let mut scenarios = Vec::new();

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

    let steady_rows = if cfg.row_scales.contains(&256) {
        256
    } else {
        cfg.row_scales.iter().copied().max().unwrap_or(1)
    };
    let adv_power_native = advancing::measure_advancing_power_scenario(
        sealed_worker,
        format!(
            "advancing_{}t_diamond_r{steady_rows}_native_v0",
            cfg.long_steady_ticks
        ),
        false,
        steady_rows,
        cfg.batch_rows,
        cfg.long_steady_ticks,
        &mut artifact_digests,
    );
    let adv_power_wasm = advancing::measure_advancing_power_scenario(
        sealed_worker,
        format!(
            "advancing_{}t_diamond_r{steady_rows}_wasm_synonymous_1mod",
            cfg.long_steady_ticks
        ),
        true,
        steady_rows,
        cfg.batch_rows,
        cfg.long_steady_ticks,
        &mut artifact_digests,
    );
    assert_eq!(
        adv_power_native.state_root_after,
        adv_power_wasm.state_root_after
    );
    scenarios.push(adv_power_native);
    scenarios.push(adv_power_wasm);

    let fw_adv_ticks = cfg.long_steady_ticks;
    let adv_fw_native = advancing::measure_advancing_factory_wear_scenario(
        sealed_worker,
        format!("advancing_{fw_adv_ticks}t_f8_factory_wear_r{steady_rows}_native_v0"),
        false,
        steady_rows,
        cfg.batch_rows,
        fw_adv_ticks,
        &mut artifact_digests,
    );
    let adv_fw_wasm = advancing::measure_advancing_factory_wear_scenario(
        sealed_worker,
        format!("advancing_{fw_adv_ticks}t_f8_factory_wear_r{steady_rows}_wasm_1mod"),
        true,
        steady_rows,
        cfg.batch_rows,
        fw_adv_ticks,
        &mut artifact_digests,
    );
    assert_eq!(adv_fw_native.state_root_after, adv_fw_wasm.state_root_after);
    for run in [&adv_fw_native, &adv_fw_wasm] {
        assert_eq!(run.samples_ns.len() as u64, cfg.long_steady_ticks);
    }
    scenarios.push(adv_fw_native);
    scenarios.push(adv_fw_wasm);

    write_bench_report_json(
        RULE_PLAN_BENCH_SCHEMA_V1,
        rustc_version,
        worker_sha256,
        artifact_digests,
        &scenarios,
        out_path,
    )
}
