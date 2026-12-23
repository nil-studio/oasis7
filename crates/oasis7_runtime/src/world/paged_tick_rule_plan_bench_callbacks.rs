//! Parallel governed `RulePlan` frame callbacks and full paged-tick completion helpers (#9170).

use super::{
    AtomicBool, BENCH_MAX_OWNED, BenchPages, ControlBudgetFloor, ControlPageContext,
    ControlPageError, EventRouteFailure, ExecutionBinding, FrozenRows, IndexedCommandControl,
    IndexedControlFloorBacking, Ordering, PagedActionError, PagedActionWorld, PaidRuleAdapterError,
    PaidRuleBudgetError, PaidRuleFailureKind, PortError, RawCommandWorker, RuleDescriptorRefV1,
    RuleGroupV1, RuleHashV1, RulePlanFrameCallbacks, RulePlanPrologueBudget,
    RulePlanPrologueFailure, RuntimeRuleDomainPort, TickBeforeFifo, TickFrame, TickRulePrefix,
    VerifiedActiveRulePlan, clone_worker, compute_rule_execution_id, copy_work,
    execute_parallel_rule_plan_on_backing, host, pay_lookup, prepare_verified_plan_groups,
    read_indexed_action_front,
};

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
        let recheck = host::span(|t| &mut t.recheck_ns);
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
        drop(recheck);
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
        let _freeze = host::span(|t| &mut t.freeze_ns);
        self.domain
            .freeze_group(self.frame, binding, source, max_rows, max_columns)
    }

    fn stage_sink(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        let _stage = host::span(|t| &mut t.stage_ns);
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

type ParallelPhase<'frame, 'io, 'parent, 'ctx, C> = Result<
    (
        TickBeforeFifo<'frame, 'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
        usize,
    ),
    RulePlanPrologueFailure,
>;

#[allow(clippy::too_many_arguments)]
pub(super) fn begin_parallel_governed_plan_before_fifo<'frame, 'io, 'parent, 'ctx, C, D>(
    owner: &'frame PagedActionWorld<BenchPages>,
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, BenchPages, BenchPages, C>,
    plan: &VerifiedActiveRulePlan,
    budget: &RulePlanPrologueBudget,
    domain: &mut D,
    worker: &mut RawCommandWorker<'_>,
    stop: &AtomicBool,
    max_in_flight: usize,
    maximum: usize,
) -> ParallelPhase<'frame, 'io, 'parent, 'ctx, C>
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
) -> ParallelPhase<'frame, 'io, 'parent, 'ctx, C>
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

    let schedule = host::span(|t| &mut t.schedule_ns);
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
    drop(schedule);
    match res {
        Ok(out) => {
            host::evidence(|| out.evidence.evidence_digest());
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

pub(super) fn finish_full_paged_tick<C: FnMut() -> bool>(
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
