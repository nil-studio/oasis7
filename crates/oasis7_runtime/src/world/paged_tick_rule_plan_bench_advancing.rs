//! Multi-tick committed state-progression (`state_progression = "advancing_committed_state"`)
//! Release benchmark scenarios for `#9170` / `#8604`.
//!
//! Unlike `fixed_snapshot_shadow_tick` (which drops each disposable shadow
//! transaction at tick end), every iteration here seals and installs the
//! completed paged tick transaction into `PagedActionWorld<BenchPages>`,
//! submits and drains fresh FIFO actions with zero backlog accumulation,
//! advances `simulation_tick` and `RootSetV1::height`, and runs mark-and-sweep
//! page GC at `#8604` checkpoints (`1,000` ticks).

use super::{
    BENCH_MAX_OWNED, BenchPages, BenchRssSampleJson, BenchScenarioJson, FactoryDepreciationRoute,
    GovernedFactoryWearBenchWorld, GovernedPowerBenchWorld, IndexedCommandControl,
    PagedActionWorld, PowerBenchDomain, PowerBenchPlanShape, PowerBenchTopology, PowerExecMode,
    RawCommandWorker, TickBeforeFifo, TickFrame, TickRulePrefix, bench_cbor_work, bench_no_stop,
    bench_parent, bench_prologue_budget, bench_quota, bench_raw_worker, bench_tx_limits,
    bootstrap_bench_owner, deterministic_power_rows, eval_native_power_row, pay_lookup,
    power_summary_event, support::STATE_PROGRESSION_ADVANCING_COMMITTED_STATE,
};
use super::{host, support::AdvancingProgress};
use crate::{
    Action, MaterialLedgerId,
    world::{
        effect_event_stage::EffectEventStage,
        paged_actions::{
            PagedActionOutcome, PagedActionRequest, commands::fields::ReadyCommandFields,
            effects::event_batch_hash,
        },
        step_staged_clock::TickClockDelta,
    },
};
use oasis7_agent_api::{world_action::GeoPos, world_resource::ResourceKind};
use oasis7_formal_protocol::incremental_execution::{ExecutionError, ExecutionTransaction};
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass};
use oasis7_wasm_executor::bounded_worker::{
    enable_bounded_worker_observation_v1, sample_linux_process_rss_v1, try_reset_self_vm_hwm_v1,
};
use oasis7_world_state::{
    agent_cell::AgentCell,
    agent_state::AgentState,
    control_page_cbor::{
        ControlPageContext, indexed_action_count, read_action_owner_metadata,
        read_indexed_action_front, write_effect_owner_metadata,
    },
};
use std::{
    collections::BTreeMap,
    fs::File,
    sync::{Arc, atomic::AtomicBool},
    time::Instant,
};

fn progress_for(
    owner: &PagedActionWorld<BenchPages>,
    route: &'static str,
    steady_ticks: u64,
) -> AdvancingProgress {
    AdvancingProgress {
        route,
        requested_ticks: steady_ticks,
        first_height: owner.roots().height,
        last_height: owner.roots().height,
        first_tick: owner.roots().simulation_tick,
        last_tick: owner.roots().simulation_tick,
        maintenance_operators: None,
        prefix_roots: std::env::var_os("OASIS7_BENCH_COMMITTED_ROWS")
            .map(|_| Vec::with_capacity(steady_ticks as usize)),
        active_rows: Vec::with_capacity(steady_ticks as usize),
        submit_ns: Vec::with_capacity(steady_ticks as usize),
        gc_ns: Vec::with_capacity(steady_ticks as usize),
        end_to_end_ns: Vec::with_capacity(steady_ticks as usize),
    }
}

fn submit_and_install_one_action(
    owner: &mut PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    action: Action,
) {
    let before = owner.roots().clone();
    let sim_tick = before.simulation_tick;
    let parent = bench_parent(before);
    let guard = parent.fence().expect("action parent fence");
    let mut q = bench_quota();
    let mut ctx =
        ControlPageContext::new(memory, &mut q, bench_cbor_work(), 64_000_000, bench_no_stop)
            .expect("action submit ctx");
    let mut tx = ExecutionTransaction::begin(parent, [0x51; 32], p, memory, bench_tx_limits())
        .expect("action submit tx");
    let mut sink = p.clone();
    let prepared = owner
        .prepare(
            &mut tx,
            &mut sink,
            &mut ctx,
            [PagedActionRequest::Submit(action)],
            BENCH_MAX_OWNED,
        )
        .expect("prepare single FIFO action");
    assert!(matches!(
        prepared.outcomes(),
        [PagedActionOutcome::Submitted(_)]
    ));
    let expected = tx.guard();
    let sealed = tx
        .seal_with_binding_with_work(&expected, &guard, sim_tick, &mut |v, b| {
            ctx.charge_work(v, b).map_err(|_| ExecutionError::Aborted)
        })
        .expect("seal action submit tx");
    p.promote_sealed_nodes(&sealed.transition().new_nodes);
    let ready = prepared
        .qualify(sealed.binding(), &sealed.transition().record.after)
        .expect("qualify action install");
    let _ = ready.install();
}

#[derive(Clone, Copy)]
pub(super) struct AdvancingWorker<'a, C> {
    pub(super) sealed_worker: &'a File,
    pub(super) cancel: C,
    pub(super) shared_stop: Option<&'a AtomicBool>,
}

pub(super) fn measure_extra<C: FnMut() -> bool + Copy>(
    worker: AdvancingWorker<'_, C>,
    cfg: super::RulePlanBenchRunConfig,
    digests: &BTreeMap<String, String>,
) -> (Vec<BenchScenarioJson>, BTreeMap<String, String>) {
    let mut hashes = digests.clone();
    let mut rows = Vec::new();
    measure_suite(worker, cfg, &mut hashes, &mut rows);
    (rows, hashes)
}

pub(super) fn measure_suite<C: FnMut() -> bool + Copy>(
    worker: AdvancingWorker<'_, C>,
    cfg: super::RulePlanBenchRunConfig,
    artifact_digests: &mut BTreeMap<String, String>,
    scenarios: &mut Vec<BenchScenarioJson>,
) {
    // The control page includes size_of::<C>() in its metadata admission.
    // Record the actual type width outside timing, even without host spans.
    if std::env::var_os("OASIS7_BENCH_CHARGE_DISPATCH").is_some() {
        eprintln!("charge-callback-bytes={}", std::mem::size_of::<C>());
    }
    let steady_rows = if cfg.row_scales.contains(&256) {
        256
    } else {
        cfg.row_scales.iter().copied().max().unwrap_or(1)
    };
    let adv_power_native = measure_advancing_power_scenario(
        worker,
        format!(
            "advancing_{}t_diamond_r{steady_rows}_native_v0",
            cfg.long_steady_ticks
        ),
        false,
        steady_rows,
        cfg.batch_rows,
        cfg.long_steady_ticks,
        artifact_digests,
    );
    let adv_power_wasm = measure_advancing_power_scenario(
        worker,
        format!(
            "advancing_{}t_diamond_r{steady_rows}_wasm_synonymous_1mod",
            cfg.long_steady_ticks
        ),
        true,
        steady_rows,
        cfg.batch_rows,
        cfg.long_steady_ticks,
        artifact_digests,
    );
    assert_eq!(
        adv_power_native.state_root_after,
        adv_power_wasm.state_root_after
    );
    scenarios.push(adv_power_native);
    scenarios.push(adv_power_wasm);

    super::factory_wear_bench::measure_advancing_pair(
        worker,
        cfg,
        steady_rows,
        artifact_digests,
        scenarios,
    );
}

/// Execute prologue `build_phase`, complete FIFO + autonomous tail settlement,
/// drop `TickFrame` and `IndexedCommandControl` before sealing `tx` by value,
/// promote durable Merkle/value pages into `p`, and install the committed state
/// and `RootSetV1` onto `owner`.
fn run_and_commit_advancing_tick<F, C: FnMut() -> bool + Copy>(
    owner: &mut PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    worker_config: AdvancingWorker<'_, C>,
    build_phase: F,
) -> (String, u64)
where
    F: for<'frame, 'io, 'parent, 'ctx> FnOnce(
        &'frame PagedActionWorld<BenchPages>,
        &'frame IndexedCommandControl<'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
        &mut RawCommandWorker<'_>,
        &AtomicBool,
    ) -> TickBeforeFifo<
        'frame,
        'io,
        'parent,
        'ctx,
        BenchPages,
        BenchPages,
        C,
    >,
{
    let before = owner.roots().clone();
    let parent = bench_parent(before);
    let tx_fence = parent.fence().expect("tick parent fence");
    let mut sink = p.clone();
    let mut q = bench_quota();
    let mut ctx = ControlPageContext::new(
        memory,
        &mut q,
        bench_cbor_work(),
        128_000_000,
        worker_config.cancel,
    )
    .unwrap();
    let mut tx =
        ExecutionTransaction::begin(parent, [8; 32], p, memory, bench_tx_limits()).unwrap();
    let local_stop = AtomicBool::new(false);
    let stop = worker_config.shared_stop.unwrap_or(&local_stop);
    let mut worker = bench_raw_worker(worker_config.sealed_worker, stop);

    let (
        consensus,
        prefix_root,
        industry,
        backlog_after,
        allocator,
        effects,
        mut parts,
        next_sim_tick,
        actors,
        claim_epoch,
        threat,
    ) = {
        let control =
            IndexedCommandControl::new(&mut tx, p, &mut sink, &mut ctx, 16_384, BENCH_MAX_OWNED)
                .unwrap();
        let phase = build_phase(&*owner, &control, &mut worker, stop);
        let fifo_time = host::span(|t| &mut t.fifo_ns);
        let fifo = phase
            .drain_native_fifo(&mut worker, BENCH_MAX_OWNED)
            .unwrap_or_else(|_| panic!("advancing bench drain_native_fifo failed"));
        drop(fifo_time);
        let settle = host::span(|t| &mut t.settle_ns);
        let done = fifo
            .settle_economy(&mut worker, BENCH_MAX_OWNED, |_| Ok(()))
            .unwrap_or_else(|_| panic!("advancing bench settle_economy failed"))
            .settle_world_rules(&mut worker, BENCH_MAX_OWNED)
            .unwrap_or_else(|_| panic!("advancing bench settle_world_rules failed"))
            .settle_builtin_gameplay(&mut worker, BENCH_MAX_OWNED)
            .unwrap_or_else(|_| panic!("advancing bench settle_builtin_gameplay failed"))
            .settle_organization(&mut worker, BENCH_MAX_OWNED)
            .unwrap_or_else(|_| panic!("advancing bench settle_organization failed"))
            .settle_epochs(&mut worker, BENCH_MAX_OWNED)
            .unwrap_or_else(|_| panic!("advancing bench settle_epochs failed"));

        drop(settle);
        let _output = host::span(|t| &mut t.output_ns);
        let mut frame = done.frame;
        let consensus = done.consensus;
        let prefix_root = (*frame.prefix_state_root(BENCH_MAX_OWNED).unwrap()).clone();
        let industry = frame
            .prepare_industry_output(BENCH_MAX_OWNED)
            .expect("advancing bench prepare_industry_output");

        let (remaining_front, backlog_after, allocator, effects) = {
            let stage = frame
                .commands
                .stage
                .as_ref()
                .expect("advancing bench command stage");
            let events = stage
                .private_batch_events(frame.control)
                .expect("advancing bench private_batch_events");
            let mut effects = frame.control.current_effect_metadata();
            let next_init = frame.base.next_event_id;
            let era_init = frame.base.next_event_id_era;
            let sim_time = frame.clock.time();
            let stage_cursor = stage.stage_s1_authority_event_cursor();
            let eff_alloc = stage.effect_allocator();
            frame
                .control
                .with_io(|tx_inner, source, sink_inner, ctx_inner| {
                    let front =
                        read_indexed_action_front(tx_inner, source, ctx_inner, BENCH_MAX_OWNED)?;
                    let rem = indexed_action_count(tx_inner, source, ctx_inner)?;
                    let alloc = read_action_owner_metadata(tx_inner, source, ctx_inner)?;
                    let mut next = next_init;
                    let mut era = era_init;
                    for ev in events {
                        ctx_inner.charge_work(1, 0)?;
                        let (id, new_next, new_era) =
                            crate::World::preview_next_event_id(next, era);
                        assert_eq!(ev.id, id);
                        assert_eq!(ev.time, sim_time);
                        next = new_next;
                        era = new_era;
                    }
                    assert_eq!((next, era, events.len()), stage_cursor);
                    (effects.next_id, effects.era) = eff_alloc;
                    effects.next_event_id = next;
                    effects.next_event_era = era;
                    effects.event_batch_count = events.len() as u64;
                    effects.event_batch_hash = event_batch_hash(&events, ctx_inner)?;
                    write_effect_owner_metadata(tx_inner, source, sink_inner, ctx_inner, effects)?;
                    Ok::<_, crate::world::paged_actions::PagedActionError>((
                        front, rem, alloc, effects,
                    ))
                })
                .expect("advancing bench write_batch_effects")
        };
        assert!(
            remaining_front.is_none() && backlog_after == 0,
            "head-of-FIFO action must drain cleanly on every advancing tick"
        );

        let stage = frame.commands.stage.take().expect("command stage");
        let mut parts = stage
            .into_indexed_parts()
            .expect("advancing bench into_indexed_parts");
        let next_sim_tick = frame.clock.time();
        let (actors, claim_epoch, threat) = frame
            .control
            .with_io(|_, _, _, ctx_inner| {
                let recipes = &frame.factories.recipes;
                let actors = frame.agents.prepare_output(
                    frame.actor_bank,
                    &mut parts.agent_resource_updates,
                    recipes.has_activities().then_some(recipes),
                    BENCH_MAX_OWNED,
                    ctx_inner,
                )?;
                for (kind, balance) in frame.contracts.treasury_updates().into_iter().flatten() {
                    assert!(parts.resource_updates.insert(kind, balance).is_none());
                }
                let claim_epoch = frame.claims.last_epoch(ctx_inner)?;
                Ok::<_, crate::world::paged_actions::PagedActionError>((
                    actors,
                    claim_epoch,
                    frame.threat,
                ))
            })
            .expect("advancing bench prepare actor/claim outputs");
        (
            consensus,
            prefix_root,
            industry,
            backlog_after,
            allocator,
            effects,
            parts,
            next_sim_tick,
            actors,
            claim_epoch,
            threat,
        )
    };

    let _commit = host::span(|t| &mut t.commit_ns);
    let mut seal_q = bench_quota();
    let mut seal_ctx = ControlPageContext::new(
        memory,
        &mut seal_q,
        bench_cbor_work(),
        64_000_000,
        bench_no_stop,
    )
    .expect("seal ctx");
    let expected_guard = tx.guard();
    let sealed = tx
        .seal_with_binding_with_work(&expected_guard, &tx_fence, next_sim_tick, &mut |v, b| {
            seal_ctx
                .charge_work(v, b)
                .map_err(|_| ExecutionError::Aborted)
        })
        .expect("seal advancing tick tx");
    p.promote_sealed_nodes(&sealed.transition().new_nodes);

    if let Some(t) = &threat {
        t.prepay_replacement(&owner.state().world.threat_heatmap, &mut seal_ctx)
            .expect("prepay threat replacement");
    }
    let events_vec = ReadyCommandFields::detach_tick_events(&mut parts, &mut seal_ctx)
        .expect("detach tick events")
        .expect("ordinary advancing tick events");
    let clock = TickClockDelta::ordinary_after(owner.state().world.state.time);
    assert_eq!(clock.time(), next_sim_tick);
    let journal = EffectEventStage::from_owned_next_tick(
        &owner.state().world,
        clock,
        events_vec,
        &mut seal_ctx,
    )
    .expect("from_owned_next_tick")
    .finish(
        &owner.state().world,
        &owner.state().event_allocations,
        prefix_root.clone(),
        &mut seal_ctx,
    )
    .expect("finish EffectEventStage");
    assert_eq!(
        seal_ctx.canonical_sha256(&*consensus).unwrap().as_str(),
        seal_ctx
            .canonical_sha256(journal.consensus_record())
            .unwrap()
            .as_str()
    );
    let (fields, empty) = ReadyCommandFields::prepare(
        &owner.state().world,
        &owner.state().command_fields,
        parts,
        &mut seal_ctx,
    )
    .expect("prepare ReadyCommandFields");
    assert!(empty.events().is_empty());

    let after_roots = sealed.transition().record.after.clone();
    let roots_fee = memory
        .reserve(8192 + after_roots.world_id.len(), MemoryClass::Ordinary)
        .expect("reserve after roots");
    let after_arc = Arc::new(roots_fee.retain(after_roots));

    let state = owner.state_mut();
    let world = &mut state.world;
    fields.install(world, &mut state.command_fields);
    actors.install(world, &mut state.actor_bank, &mut state.command_fields);
    industry.install(&mut world.state, &mut state.industry_bank);
    if let Some(t) = threat {
        t.install(&mut world.threat_heatmap, &mut state.batch_threat);
    }
    journal.install(world, &mut state.event_allocations);
    world.state.time = next_sim_tick;
    world.state.agent_claim_last_processed_epoch = claim_epoch;
    world.next_action_id = allocator.next_id;
    world.next_action_id_era = allocator.era;
    world.runtime_backpressure_stats.pending_actions_evicted = allocator.evicted;
    world.next_intent_id = effects.next_id;
    world.next_intent_id_era = effects.era;
    world.runtime_backpressure_stats.pending_effects_evicted = effects.pending_evicted;
    world.runtime_backpressure_stats.inflight_effects_evicted = effects.inflight_evicted;
    world
        .runtime_backpressure_stats
        .inflight_effect_dispatch_blocked = effects.dispatch_blocked;
    state.effects = Some(effects);
    state.roots = after_arc;

    (prefix_root, backlog_after)
}

fn run_one_advancing_power_tick<C: FnMut() -> bool + Copy>(
    owner: &mut PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    worker_config: AdvancingWorker<'_, C>,
    fx: &GovernedPowerBenchWorld,
    wasm_enabled: bool,
    source_rows: &[[u64; 4]],
) -> (String, u64) {
    let budget = bench_prologue_budget();
    run_and_commit_advancing_tick(
        owner,
        p,
        memory,
        worker_config,
        |owner_ref, control, worker, stop| {
            if !wasm_enabled {
                let mut frame = TickFrame::begin(owner_ref, control).unwrap();
                let orig_start = frame
                    .commands
                    .stage
                    .as_ref()
                    .map_or(0, |s| s.private_event_count());
                frame
                    .contribute(|c| {
                        c.charge_work(
                            (source_rows.len() as u64).saturating_add(4),
                            (source_rows.len() as u64).saturating_mul(32),
                        )?;
                        Ok(())
                    })
                    .unwrap();
                let mut total_alloc = 0u64;
                let mut total_unused = 0u64;
                for r in source_rows {
                    let (alloc, unused) = eval_native_power_row(*r);
                    total_alloc = total_alloc.saturating_add(alloc);
                    total_unused = total_unused.saturating_add(unused);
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
                                worker,
                                BENCH_MAX_OWNED,
                            )
                            .unwrap_or_else(|_| panic!("advancing bench post_event failed"));
                    }
                }
                frame.finish_before_fifo(true).unwrap()
            } else {
                let mut domain = PowerBenchDomain::new(source_rows.to_vec());
                TickFrame::begin_before_fifo_with_rule_binding(
                    owner_ref,
                    control,
                    &fx.binding,
                    &budget,
                    &mut domain,
                    worker,
                    stop,
                    BENCH_MAX_OWNED,
                )
                .unwrap()
                .phase
            }
        },
    )
}

fn run_one_advancing_factory_wear_tick<C: FnMut() -> bool + Copy>(
    owner: &mut PagedActionWorld<BenchPages>,
    p: &BenchPages,
    memory: &MemoryBudget,
    worker_config: AdvancingWorker<'_, C>,
    wasm_enabled: bool,
) -> (String, u64) {
    run_and_commit_advancing_tick(
        owner,
        p,
        memory,
        worker_config,
        |owner_ref, control, worker, _| {
            let route = FactoryDepreciationRoute::WithModules(worker);
            // Keep the native oracle on the exact same governed world.
            if wasm_enabled {
                TickFrame::begin_before_fifo(owner_ref, control, route, BENCH_MAX_OWNED)
            } else {
                TickFrame::begin_native_v0_shadow_before_fifo(
                    owner_ref,
                    control,
                    route,
                    BENCH_MAX_OWNED,
                )
            }
            .unwrap_or_else(|_| panic!("advancing factory wear prologue failed"))
        },
    )
}

/// Execute `steady_ticks` consecutive committed, state-advancing ordinary ticks
/// (`state_progression = "advancing_committed_state"`) on `diamond_fanin`
/// (`NativeV0` vs `WasmSynonymous1Mod`), submitting and draining 1 `MoveAgent`
/// action per tick and running mark-and-sweep page GC at `#8604` checkpoints.
pub(super) fn measure_advancing_power_scenario<C: FnMut() -> bool + Copy>(
    worker_config: AdvancingWorker<'_, C>,
    scenario_id: String,
    wasm_enabled: bool,
    row_count: usize,
    batch_rows: u64,
    steady_ticks: u64,
    artifact_digests_out: &mut BTreeMap<String, String>,
) -> BenchScenarioJson {
    let shape = wasm_enabled.then_some(PowerBenchPlanShape::Synonymous1Mod);
    let mode = if wasm_enabled {
        PowerExecMode::WasmSynonymous1Mod
    } else {
        PowerExecMode::NativeV0
    };
    let memory = MemoryBudget::new(4 << 30, 0).unwrap();
    let mut fx = GovernedPowerBenchWorld::build(shape, row_count, batch_rows, 0, &memory);
    for (k, v) in &fx.artifact_digests {
        artifact_digests_out.insert(k.clone(), v.clone());
    }
    fx.target_world.runtime_memory_limits.max_journal_events = 256;
    fx.target_world
        .state
        .resources
        .insert(ResourceKind::Electricity, 1_000_000_000);
    const MOVER_POOL: u64 = 64;
    for i in 0..MOVER_POOL {
        let id = format!("fifo-bench-mover-{i:02}");
        let pos = GeoPos::new(10_000 + i64::try_from(i).unwrap_or(0) * 100, 20_000, 0);
        fx.target_world
            .state
            .agents
            .insert(id.clone(), AgentCell::new(AgentState::new(id, pos), 0));
    }

    let pending_before = fx.target_world.pending_actions.len() as u64;
    let initial_time = fx.target_world.state.time;
    let (mut owner, p) = bootstrap_bench_owner((*fx.target_world).clone(), &memory);
    let rows = deterministic_power_rows(row_count);

    // Cold-start tick 0 commits initial `RegisterAgent` ("fifo-bench-alice").
    let t_cold = Instant::now();
    let (mut last_root, mut last_backlog_after) = run_one_advancing_power_tick(
        &mut owner,
        &p,
        &memory,
        worker_config,
        &fx,
        wasm_enabled,
        &rows,
    );
    let cold_start_ns = u64::try_from(t_cold.elapsed().as_nanos()).unwrap_or(u64::MAX);
    p.gc_to_roots(owner.roots());

    let _ = try_reset_self_vm_hwm_v1();
    let obs_guard = enable_bounded_worker_observation_v1();
    let mut worker_trace = super::support::WorkerTrace::new(steady_ticks);
    let mut samples_ns = Vec::with_capacity(steady_ticks as usize);
    let mut rss_checkpoints_1000_kib = Vec::new();
    let mut host_ticks = Vec::with_capacity(steady_ticks as usize);
    // Only the boundary comparison asks for the additional whole-round clock.
    let mut graph_progress = std::env::var_os("OASIS7_BENCH_ADVANCING_BOUNDARY")
        .map(|_| progress_for(&owner, mode.label(), steady_ticks));
    let wall_start = Instant::now();
    for tick_idx in 1..=steady_ticks {
        let mover_idx = (tick_idx - 1) % MOVER_POOL;
        let base_x = 10_000 + i64::try_from(mover_idx).unwrap_or(0) * 100;
        let next_x =
            base_x + i64::try_from(((tick_idx - 1) / MOVER_POOL) % 2).unwrap_or(0) * 10 + 10;
        let start = graph_progress.as_ref().map(|_| Instant::now());
        submit_and_install_one_action(
            &mut owner,
            &p,
            &memory,
            Action::MoveAgent {
                agent_id: format!("fifo-bench-mover-{mover_idx:02}"),
                to: GeoPos {
                    x_cm: next_x,
                    y_cm: 20_000,
                    z_cm: 0,
                },
            },
        );
        let submission = start.map(|t| (t, Instant::now()));
        let capture = host::Capture::for_graph();
        let t0 = Instant::now();
        let (root, backlog_after) = run_one_advancing_power_tick(
            &mut owner,
            &p,
            &memory,
            worker_config,
            &fx,
            wasm_enabled,
            &rows,
        );
        let tick_end = Instant::now();
        let dt = u64::try_from(tick_end.duration_since(t0).as_nanos()).unwrap_or(u64::MAX);
        let gc_due = tick_idx % 64 == 0 || tick_idx % 1_000 == 0;
        if gc_due && submission.is_some() {
            p.gc_to_roots(owner.roots());
        }
        if let (Some(progress), Some((start, submitted))) = (&mut graph_progress, submission) {
            let finish = Instant::now();
            let ns = |from: Instant, to: Instant| {
                u64::try_from(to.duration_since(from).as_nanos()).unwrap()
            };
            if let Some(roots) = &mut progress.prefix_roots {
                roots.push(root.clone());
            }
            progress.active_rows.push(row_count as u64);
            progress.submit_ns.push(ns(start, submitted));
            progress
                .gc_ns
                .push(if gc_due { ns(tick_end, finish) } else { 0 });
            progress.end_to_end_ns.push(ns(start, finish));
            progress.last_height = owner.roots().height;
            progress.last_tick = owner.roots().simulation_tick;
            assert_eq!(progress.last_tick, progress.first_tick + tick_idx);
            assert_eq!(progress.last_height, progress.first_height + 2 * tick_idx);
            assert_eq!(backlog_after, 0);
        }
        samples_ns.push(dt.max(1));
        if let Some(capture) = capture {
            capture.finish_into(&mut host_ticks, &root);
        }
        worker_trace.record(obs_guard.delta());
        last_root = root;
        last_backlog_after = backlog_after;
        if gc_due && submission.is_none() {
            p.gc_to_roots(owner.roots());
        }
        if tick_idx % 1_000 == 0 {
            rss_checkpoints_1000_kib.push(sample_linux_process_rss_v1().parent_vm_rss_kib);
            if std::env::var_os("OASIS7_BENCH_COMMITTED_ROWS").is_some() {
                eprintln!(
                    "{scenario_id} tick={tick_idx} elapsed_s={} rss_kib={}",
                    wall_start.elapsed().as_secs(),
                    rss_checkpoints_1000_kib.last().unwrap()
                );
            }
        }
    }
    p.gc_to_roots(owner.roots());
    let total_wall_ns = u64::try_from(wall_start.elapsed().as_nanos())
        .unwrap_or(u64::MAX)
        .max(1);
    let delta = obs_guard.delta();
    drop(obs_guard);
    let rss = sample_linux_process_rss_v1();

    assert_eq!(
        owner.roots().simulation_tick,
        initial_time + 1 + steady_ticks,
        "advancing power benchmark must commit and advance simulation_tick on every tick"
    );
    assert_eq!(last_backlog_after, 0);

    BenchScenarioJson {
        wear_progress: None,
        graph_progress,
        scenario_id,
        workload_shape: PowerBenchTopology::DiamondFanin.label().into(),
        mode: mode.label().into(),
        state_progression: STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into(),
        row_count: row_count as u64,
        batch_rows,
        group_count: 1,
        node_count: mode.node_count(),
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
        state_root_after: last_root,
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

/// Execute `steady_ticks` consecutive committed, state-advancing `factory_wear_v1`
/// ticks (`state_progression = "advancing_committed_state"`), submitting and
/// draining 1 `MaintainFactory` repair action per tick while `rule_factory_wear_v0_1_0.bin`
/// wears all active factories across ticks.
pub(super) fn measure_advancing_factory_wear_scenario<C: FnMut() -> bool + Copy>(
    worker_config: AdvancingWorker<'_, C>,
    scenario_id: String,
    wasm_enabled: bool,
    factory_count: usize,
    batch_rows: u64,
    steady_ticks: u64,
    artifact_digests_out: &mut BTreeMap<String, String>,
) -> BenchScenarioJson {
    let memory = MemoryBudget::new(4 << 30, 0).unwrap();
    let mut fx =
        GovernedFactoryWearBenchWorld::build(factory_count, batch_rows, wasm_enabled, &memory);
    artifact_digests_out.insert(
        "module.rule_plan.factory_wear_v1@0.1.0".into(),
        fx.wasm_sha256.clone(),
    );
    fx.target_world.runtime_memory_limits.max_journal_events = 256;
    fx.target_world
        .state
        .material_ledgers
        .entry(MaterialLedgerId::world())
        .or_default()
        .insert("hardware_part".into(), 1_000_000);
    fx.target_world
        .state
        .materials
        .insert("hardware_part".into(), 1_000_000);

    // Authorize the actor registered in the cold tick. Draining a rejected
    // MaintainFactory also empties the FIFO but cannot sustain the workload.
    for f in fx.target_world.state.factories.values_mut() {
        f.builder_agent_id = "fifo-fw-bench-alice".into();
    }
    // Only the opt-in long fixture assigns one stable operator to each
    // active row. Preserve every mailbox entry and the per-allocation cap.
    // Alice (row zero) is still registered by the cold FIFO action.
    let active_wear_factories = factory_count.min(8);
    let distributed = std::env::var_os("OASIS7_BENCH_COMMITTED_ROWS").is_some();
    let mut operators = vec!["fifo-fw-bench-alice".to_owned(); active_wear_factories];
    if distributed {
        for (idx, operator) in operators.iter_mut().enumerate().skip(1) {
            *operator = format!("fifo-fw-bench-op-{idx:02}");
            let id = format!("factory-{idx:04}");
            let state = &mut fx.target_world.state;
            state.factories.get_mut(&id).unwrap().builder_agent_id = operator.clone();
            let pos = GeoPos::new(5_000 + idx as i64 * 100, 6_000, 0);
            let actor = AgentCell::new(AgentState::new(operator.clone(), pos), 0);
            assert!(state.agents.insert(operator.clone(), actor).is_none());
        }
    }
    let pending_before = fx.target_world.pending_actions.len() as u64;
    let initial_time = fx.target_world.state.time;
    let (mut owner, p) = bootstrap_bench_owner((*fx.target_world).clone(), &memory);

    if wasm_enabled {
        owner
            .set_active_rule_binding(fx.binding)
            .expect("bind governed factory wear");
    }
    let t_cold = Instant::now();
    let (mut last_root, mut last_backlog_after) =
        run_one_advancing_factory_wear_tick(&mut owner, &p, &memory, worker_config, wasm_enabled);
    let cold_start_ns = u64::try_from(t_cold.elapsed().as_nanos()).unwrap_or(u64::MAX);
    p.gc_to_roots(owner.roots());

    let _ = try_reset_self_vm_hwm_v1();
    let obs_guard = enable_bounded_worker_observation_v1();
    let mut worker_trace = super::support::WorkerTrace::new(steady_ticks);
    let mut samples_ns = Vec::with_capacity(steady_ticks as usize);
    let mut rss_checkpoints_1000_kib = Vec::new();
    let mut progress = progress_for(
        &owner,
        if wasm_enabled {
            "paged_governed"
        } else {
            "native_shadow"
        },
        steady_ticks,
    );
    let mut host_ticks = Vec::with_capacity(steady_ticks as usize);
    if distributed {
        progress.maintenance_operators = Some(operators.clone());
    }
    let wall_start = Instant::now();
    for tick_idx in 1..=steady_ticks {
        let factories = &owner.state().world.state.factories;
        let active = factories
            .values()
            .filter(|f| f.spec.maintenance_per_tick > 0 && f.durability_ppm > 0)
            .count();
        assert_eq!(active, active_wear_factories, "wear load decayed");
        progress.active_rows.push(active as u64);
        let expected = if active_wear_factories > 0 {
            let target_idx = ((tick_idx as usize) - 1) % active_wear_factories;
            let id = format!("factory-{target_idx:04}");
            let before = factories[&id].durability_ppm;
            Some((id, (before - 1_000 + 25_000).min(1_000_000), target_idx))
        } else {
            None
        };
        let capture = host::Capture::for_benchmark();
        let start = Instant::now();
        if let Some((id, _, idx)) = &expected {
            submit_and_install_one_action(
                &mut owner,
                &p,
                &memory,
                Action::MaintainFactory {
                    operator_agent_id: operators[*idx].clone(),
                    factory_id: id.clone(),
                    parts: 1,
                },
            );
        }
        let t0 = Instant::now();
        let (root, backlog_after) = run_one_advancing_factory_wear_tick(
            &mut owner,
            &p,
            &memory,
            worker_config,
            wasm_enabled,
        );
        let tick_end = Instant::now();
        let gc_due = tick_idx % 32 == 0 || tick_idx % 1_000 == 0;
        if gc_due {
            p.gc_to_roots(owner.roots());
        }
        let finish = Instant::now();
        let ns =
            |from: Instant, to: Instant| u64::try_from(to.duration_since(from).as_nanos()).unwrap();
        samples_ns.push(ns(t0, tick_end));
        if let Some(capture) = capture {
            capture.finish_into(&mut host_ticks, &root);
        }
        worker_trace.record(obs_guard.delta());
        last_root = root;
        last_backlog_after = backlog_after;
        if let Some(roots) = &mut progress.prefix_roots {
            roots.push(last_root.clone());
        }
        progress.submit_ns.push(ns(start, t0));
        progress
            .gc_ns
            .push(if gc_due { ns(tick_end, finish) } else { 0 });
        progress.end_to_end_ns.push(ns(start, finish));
        if let Some((id, expected_ppm, _)) = expected {
            assert_eq!(
                owner.state().world.state.factories[&id].durability_ppm,
                expected_ppm,
                "repair must succeed after wear"
            );
        }
        progress.last_height = owner.roots().height;
        progress.last_tick = owner.roots().simulation_tick;
        assert_eq!(progress.last_tick, progress.first_tick + tick_idx);
        // One action submission and one tick each seal a transition.
        assert_eq!(
            progress.last_height,
            progress.first_height + tick_idx * if active > 0 { 2 } else { 1 }
        );
        if tick_idx % 1_000 == 0 {
            rss_checkpoints_1000_kib.push(sample_linux_process_rss_v1().parent_vm_rss_kib);
            if distributed {
                let mailboxes = operators
                    .iter()
                    .map(|id| owner.state().world.state.agents[id].mailbox.len())
                    .collect::<Vec<_>>();
                eprintln!(
                    "{scenario_id} tick={tick_idx} elapsed_s={} rss_kib={} mailbox_counts={mailboxes:?}",
                    wall_start.elapsed().as_secs(),
                    rss_checkpoints_1000_kib.last().unwrap()
                );
            }
        }
    }
    p.gc_to_roots(owner.roots());
    let total_wall_ns = u64::try_from(wall_start.elapsed().as_nanos())
        .unwrap_or(u64::MAX)
        .max(1);
    let delta = obs_guard.delta();
    drop(obs_guard);
    let rss = sample_linux_process_rss_v1();

    assert_eq!(
        owner.roots().simulation_tick,
        initial_time + 1 + steady_ticks,
        "advancing factory_wear benchmark must commit and advance simulation_tick on every tick"
    );
    assert_eq!(last_backlog_after, 0);

    BenchScenarioJson {
        wear_progress: Some(progress),
        graph_progress: None,
        scenario_id,
        workload_shape: "factory_wear_v1_f8_candidate".into(),
        mode: if wasm_enabled {
            "wasm_synonymous_1mod".into()
        } else {
            "native_v0".into()
        },
        state_progression: STATE_PROGRESSION_ADVANCING_COMMITTED_STATE.into(),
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
        state_root_after: last_root,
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
