//! Multi-group serial `RulePlan` prologue over one private `TickFrame` (#9173).
//!
//! Integrates [`ActiveRuleBinding`] (`NativeV0` vs `GovernedPlan`) into the paid
//! ordinary / committed-context / Stage S1 pre-FIFO prologue:
//! - [`ActiveRuleBinding::NativeV0`] delegates unchanged to `begin_before_fifo`.
//! - [`ActiveRuleBinding::GovernedPlan`] executes the compiled multi-group serial
//!   plan inside one private `TickFrame` under simultaneous physical
//!   [`ControlBudgetFloor`] and logical [`LaterBounds`] protection:
//!   1. All terminals of Group `i` stage their candidate state and original events
//!      `[orig_start..orig_end)` into `TickFrame` before `orig_end` is frozen.
//!   2. Only `[orig_start..orig_end)` routes through `run_private_post_event`
//!      (excluding prior prefixes and subscriber-emitted events), with re-entrancy
//!      forbidden.
//!   3. Group `i + 1` computes a fresh domain-separated `candidate_read_point`
//!      incorporating Group `i`'s applied candidate state and events.
//!   4. Zero-row groups invoke zero WASM calls yet still re-authenticate live
//!      module instances, manifests, artifact SHA-256 bytes, and signed
//!      `ModuleArtifactIdentity`.
//!   5. Any failure poisons `tx` and `ctx` and drops `TickFrame`, discarding
//!      100% of earlier groups' state, events, world event counter, and FIFO front.
//!   6. Committed-context resume (`resume_after_product_validation_intent`) and
//!      non-advancing Stage S1 frames (`advance == false`) skip WASM re-execution.

use super::{
    TickFrame,
    agents::pay_lookup,
    factory_depreciation::{FactoryDepreciationRoute, TickBeforeFifo},
    rule_frame::TickRulePrefix,
};
#[cfg(any(test, feature = "test-support"))]
use crate::world::paged_actions::commands::authorization::tick::rule_plan_bench::host;
use crate::{
    DomainEvent,
    world::{
        ActiveRuleBinding, VerifiedActiveRulePlan,
        capability_authorization_command_stage::{
            IndexedCommandControl, RawCommandWorker, event_route::EventRouteFailure,
        },
        paged_actions::{PagedActionError, PagedActionWorld},
        paid_rule_budget_scope::{
            LaterBounds, PaidRuleBudgetError,
            plan_host::{
                IndexedControlFloorBacking, RulePlanFrameCallbacks,
                VerifiedRulePlanExecutionEvidence, compute_rule_execution_id,
                execute_serial_rule_plan_on_backing, prepare_verified_plan_groups,
            },
            runtime_adapter::{PaidRuleAdapterError, PaidRuleFailureKind},
        },
    },
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::OrdinaryReservation;
use oasis7_wasm_abi::{
    CanonicalCborWorkV1,
    rule_plan::{RuleDescriptorRefV1, RuleGroupV1, RuleHashV1},
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_wasm_orchestrator::{
    ExecutionBinding, FrozenRows, LogicalBudgetArithmetic, LogicalUsage, PortError,
};
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError, DomainEventParts,
};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};

const READ_POINT_DOMAIN: &[u8] = b"oasis7.runtime.rule_plan.read_point.v1";

pub(super) fn copy_cbor_work(work: &CanonicalCborWorkV1) -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: work.visits_remaining,
        bytes_remaining: work.bytes_remaining,
        max_depth: work.max_depth,
        max_map_keys: work.max_map_keys,
        max_key_bytes: work.max_key_bytes,
    }
}

pub(super) fn clone_raw_worker<'a>(worker: &RawCommandWorker<'a>) -> RawCommandWorker<'a> {
    let executable = match &worker.executable {
        WorkerExecutableV1::FixturePath(p) => WorkerExecutableV1::FixturePath(p),
        WorkerExecutableV1::SealedFd(f) => WorkerExecutableV1::SealedFd(f),
        WorkerExecutableV1::NativeBoundSealedFd { file, descriptor } => {
            WorkerExecutableV1::NativeBoundSealedFd { file, descriptor }
        }
    };
    let limits = WorkerLimitsV1 {
        address_space_bytes: worker.limits.address_space_bytes,
        max_request_bytes: worker.limits.max_request_bytes,
        max_output_bytes: worker.limits.max_output_bytes,
        wall_time_ms: worker.limits.wall_time_ms,
    };
    RawCommandWorker {
        executable,
        limits,
        cancelled: worker.cancelled,
        maximum_owned: worker.maximum_owned,
    }
}

/// Domain-independent source/sink adapter over a private [`TickFrame`] candidate.
///
/// Any domain state staged inside `self` remains private to the caller's disposable
/// candidate until the enclosing transaction commits; on any `Err`, neither
/// `TickFrame` nor the domain candidate may be installed.
pub(super) trait RuntimeRuleDomainPort<R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Return a deterministic 32-byte commitment of any private candidate state
    /// staged inside `self` outside `TickFrame`'s built-in projections.
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError>;

    /// Freeze one group's rows from the current private candidate (`frame` + `self`).
    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError>;

    /// Apply validated terminal rows to the private candidate (`frame` + `self`),
    /// appending any original events to `frame` without routing `post_event`.
    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError>;
}

/// Physical control-page floor and logical budget bounds protecting FIFO, due,
/// and commit preparation across a governed `RulePlan` prologue.
pub(in crate::world) struct RulePlanPrologueBudget {
    pub floor: ControlBudgetFloor,
    pub logical_limit: LogicalUsage,
    pub later_bounds: LaterBounds,
    pub cbor_work: CanonicalCborWorkV1,
}

/// Move-only pre-FIFO continuation paired with optional governed `RulePlan`
/// execution evidence and held tail budget reservations.
pub(super) struct TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader,
{
    pub(super) phase: TickBeforeFifo<'frame, 'io, 'parent, 'ctx, R, W, C>,
    pub(super) evidence: Option<VerifiedRulePlanExecutionEvidence>,
    pub(super) tail_ledger: Option<LogicalBudgetArithmetic>,
    pub(super) held_ordinary: Option<OrdinaryReservation>,
}

/// Recovery / replay disposition for governed `RulePlan` tick prologues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::world) enum RulePlanPrologueMode {
    /// Normal advancing tick or predecessor-height historical re-execution.
    ExecuteAdvancingTick,
    /// Resume after persisted `ProductValidationIntent` at the same height:
    /// prologue & FIFO already completed; zero WASM calls are permitted.
    SkipProductValidationResume,
    /// Committed snapshot + journal suffix replay or non-advancing Stage S1
    /// authority-only batch (`advance == false`): zero WASM calls are permitted.
    SkipNonAdvancingOrCommittedReplay,
}

impl RulePlanPrologueMode {
    pub(in crate::world) fn select(
        advance_tick: bool,
        resume_after_product_validation_intent: bool,
        replaying_committed_journal_suffix: bool,
    ) -> Self {
        if resume_after_product_validation_intent {
            Self::SkipProductValidationResume
        } else if !advance_tick || replaying_committed_journal_suffix {
            Self::SkipNonAdvancingOrCommittedReplay
        } else {
            Self::ExecuteAdvancingTick
        }
    }

    pub(in crate::world) fn should_execute_prologue(self) -> bool {
        matches!(self, Self::ExecuteAdvancingTick)
    }
}

pub(in crate::world) enum RulePlanPrologueFailure {
    EventRoute(EventRouteFailure),
    RuleAdapter(PaidRuleAdapterError),
    Control(PagedActionError),
}

impl std::fmt::Debug for RulePlanPrologueFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EventRoute(_) => f.write_str("RulePlanPrologueFailure::EventRoute(..)"),
            Self::RuleAdapter(err) => f.debug_tuple("RuleAdapter").field(err).finish(),
            Self::Control(err) => f.debug_tuple("Control").field(err).finish(),
        }
    }
}

impl From<EventRouteFailure> for RulePlanPrologueFailure {
    fn from(err: EventRouteFailure) -> Self {
        Self::EventRoute(err)
    }
}

impl From<PaidRuleAdapterError> for RulePlanPrologueFailure {
    fn from(err: PaidRuleAdapterError) -> Self {
        Self::RuleAdapter(err)
    }
}

impl From<PagedActionError> for RulePlanPrologueFailure {
    fn from(err: PagedActionError) -> Self {
        Self::Control(err)
    }
}

impl From<ControlPageError> for RulePlanPrologueFailure {
    fn from(err: ControlPageError) -> Self {
        Self::Control(PagedActionError::from(err))
    }
}

struct FrameRuleCallbacks<'cb, 'frame, 'io, 'parent, 'ctx, 'w, R, W, C, D>
where
    R: MerkleNodeReader,
{
    frame: &'cb mut TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>,
    domain: &'cb mut D,
    plan: &'cb VerifiedActiveRulePlan,
    routing_worker: RawCommandWorker<'w>,
    route_failure: Option<EventRouteFailure>,
    maximum: usize,
}

impl<R, W, C, D> RulePlanFrameCallbacks for FrameRuleCallbacks<'_, '_, '_, '_, '_, '_, R, W, C, D>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<R, W, C>,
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
        #[cfg(any(test, feature = "test-support"))]
        let recheck = host::span(|t| &mut t.recheck_ns);
        // Re-verify every node in `group` against the live `ModuleReadView` prior
        // to freezing `source`, including when the group freezes zero rows.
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

        #[cfg(any(test, feature = "test-support"))]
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
        #[cfg(any(test, feature = "test-support"))]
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
        #[cfg(any(test, feature = "test-support"))]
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
                    let kind = match &route_err {
                        EventRouteFailure::Fatal(PagedActionError::Page(_)) => {
                            PaidRuleFailureKind::Control
                        }
                        _ => PaidRuleFailureKind::Logical(PortError::Refused),
                    };
                    let budget = match &route_err {
                        EventRouteFailure::Fatal(PagedActionError::Page(c)) => {
                            PaidRuleBudgetError::Control(ControlPageError::Invalid(
                                "post_event control failure",
                            ))
                            .into_or_preserve(c)
                        }
                        _ => PaidRuleBudgetError::Logical(PortError::Refused),
                    };
                    self.route_failure = Some(route_err);
                    PaidRuleAdapterError::new(kind, budget, None, None)
                })?;
            total_routes = total_routes.saturating_add(delivered);
        }
        Ok(total_routes)
    }
}

trait PreserveControlError {
    fn into_or_preserve(self, err: &ControlPageError) -> PaidRuleBudgetError;
}

impl PreserveControlError for PaidRuleBudgetError {
    fn into_or_preserve(self, err: &ControlPageError) -> PaidRuleBudgetError {
        match err {
            ControlPageError::Poisoned => PaidRuleBudgetError::Control(ControlPageError::Poisoned),
            _ => self,
        }
    }
}

impl<'frame, 'io, 'parent, 'ctx, R, W, C> TickFrame<'frame, 'io, 'parent, 'ctx, R, W, C>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    /// Append one canonical system-rule original event (`DomainEvent::WorldRuleCommitted`
    /// with `action_id == 0` and `caused_by == None`) to this private `TickFrame`
    /// without routing `post_event` yet.
    pub(in crate::world) fn publish_system_rule_event(
        &mut self,
        domain_event: &DomainEvent,
        maximum: usize,
    ) -> Result<u64, PagedActionError> {
        if !matches!(
            domain_event,
            DomainEvent::WorldRuleCommitted { action_id: 0, .. }
        ) {
            return Err(PagedActionError::Invalid(
                "system rule event requires WorldRuleCommitted with action_id == 0",
            ));
        }
        self.ensure_tick_journal_stage()?;
        let meta = self
            .commands
            .stage
            .as_ref()
            .ok_or(PagedActionError::Invalid("missing system rule stage"))?
            .module_event_metadata();
        let event = self.contribute(|ctx| {
            let body = ctx.construct_tick_domain_event_body(
                DomainEventParts::borrow_fields(domain_event),
                maximum,
            )?;
            Ok(ctx.wrap_tick_domain_event(meta, body, maximum)?)
        })?;
        self.commands
            .stage
            .as_mut()
            .ok_or(PagedActionError::Invalid("missing system rule stage"))?
            .append_indexed_system_rule(self.control, event)
    }

    /// Compute a paid, domain-separated 32-byte `candidate_read_point` binding
    /// both `TickFrame`'s private configured state root (`prefix_state_root`)
    /// and any domain-owned private candidate overlay (`candidate_overlay_digest`).
    pub(super) fn compute_rule_candidate_read_point<D>(
        &mut self,
        domain: &D,
        maximum: usize,
    ) -> Result<RuleHashV1, PagedActionError>
    where
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        #[cfg(any(test, feature = "test-support"))]
        let _point = host::span(|t| &mut t.read_point_ns);
        let prefix_root = self.prefix_state_root(maximum)?;
        let private_events = self
            .commands
            .stage
            .as_ref()
            .map_or(0, |s| s.private_event_count());
        let sim_time = self.clock.time();
        self.contribute(|ctx| {
            let overlay = domain.candidate_overlay_digest(ctx)?;
            ctx.charge_work(4, (prefix_root.len() + 64) as u64)?;
            let mut h = Sha256::new();
            h.update(READ_POINT_DOMAIN);
            h.update(sim_time.to_be_bytes());
            h.update((private_events as u64).to_be_bytes());
            h.update((prefix_root.len() as u64).to_be_bytes());
            h.update(prefix_root.as_bytes());
            h.update(overlay);
            Ok(h.finalize().into())
        })
    }

    /// Begin a private `TickFrame` and execute either the default `NativeV0`
    /// depreciation prologue or a multi-group governed `RulePlan` prologue prior
    /// to handing the single-use `TickBeforeFifo` continuation to the FIFO phase.
    ///
    /// Any failure poisons `tx` and `ctx` on `control` and drops the private
    /// `TickFrame` so zero partial state, events, event counters, or FIFO front
    /// removals survive.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_before_fifo_with_rule_binding<D>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        binding: &ActiveRuleBinding,
        budget: &RulePlanPrologueBudget,
        domain: &mut D,
        worker: &mut RawCommandWorker<'_>,
        stop: &AtomicBool,
        maximum: usize,
    ) -> Result<TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>, RulePlanPrologueFailure>
    where
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        Self::begin_before_fifo_with_rule_binding_and_mode(
            owner,
            control,
            binding,
            RulePlanPrologueMode::ExecuteAdvancingTick,
            budget,
            domain,
            worker,
            stop,
            maximum,
        )
    }

    /// Mode-aware [`TickFrame`] prologue entrypoint enforcing zero WASM
    /// invocations during [`RulePlanPrologueMode::SkipProductValidationResume`]
    /// and [`RulePlanPrologueMode::SkipNonAdvancingOrCommittedReplay`].
    #[allow(clippy::too_many_arguments)]
    pub(super) fn begin_before_fifo_with_rule_binding_and_mode<D>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        binding: &ActiveRuleBinding,
        mode: RulePlanPrologueMode,
        budget: &RulePlanPrologueBudget,
        domain: &mut D,
        worker: &mut RawCommandWorker<'_>,
        stop: &AtomicBool,
        maximum: usize,
    ) -> Result<TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>, RulePlanPrologueFailure>
    where
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        if !mode.should_execute_prologue() {
            let res = (|| -> Result<_, RulePlanPrologueFailure> {
                if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
                    return Err(PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(
                        PortError::Cancelled,
                    ))
                    .into());
                }
                let mut frame = Self::begin(owner, control)?;
                frame.clock = crate::world::step_staged_clock::TickClockDelta::unchanged(
                    frame.base.state.time,
                );
                let phase = frame.finish_before_fifo(true)?;
                Ok(TickRulePrologueOutcome {
                    phase,
                    evidence: None,
                    tail_ledger: None,
                    held_ordinary: None,
                })
            })();
            if res.is_err() {
                let failed =
                    || ControlPageError::Invalid("governed rule-plan skip-mode prologue aborted");
                control.with_io(|tx, _, _, ctx| {
                    let _ = tx.contribute::<(), _>(|_| Err(failed()));
                    let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                });
            }
            return res;
        }
        match binding {
            ActiveRuleBinding::NativeV0 { .. } => {
                let phase = Self::begin_before_fifo(
                    owner,
                    control,
                    FactoryDepreciationRoute::WithModules(worker),
                    maximum,
                )?;
                Ok(TickRulePrologueOutcome {
                    phase,
                    evidence: None,
                    tail_ledger: None,
                    held_ordinary: None,
                })
            }
            ActiveRuleBinding::GovernedPlan(plan) => {
                let res = Self::prepare_governed_plan_before_fifo(
                    owner, control, plan, budget, domain, worker, stop, maximum,
                );
                if res.is_err() {
                    let failed =
                        || ControlPageError::Invalid("governed rule-plan prologue aborted");
                    control.with_io(|tx, _, _, ctx| {
                        let _ = tx.contribute::<(), _>(|_| Err(failed()));
                        let _ = ctx.contribute::<(), _>(|_| Err(failed()));
                    });
                }
                res
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_governed_plan_before_fifo<D>(
        owner: &'frame PagedActionWorld<R>,
        control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
        plan: &VerifiedActiveRulePlan,
        budget: &RulePlanPrologueBudget,
        domain: &mut D,
        worker: &mut RawCommandWorker<'_>,
        stop: &AtomicBool,
        maximum: usize,
    ) -> Result<TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>, RulePlanPrologueFailure>
    where
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
            return Err(PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(
                PortError::Cancelled,
            ))
            .into());
        }
        let frame = Self::begin(owner, control)?;
        frame.run_governed_plan_on_frame(plan, budget, domain, worker, stop, maximum)
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::world) fn run_governed_plan_on_frame<D>(
        self,
        plan: &VerifiedActiveRulePlan,
        budget: &RulePlanPrologueBudget,
        domain: &mut D,
        worker: &mut RawCommandWorker<'_>,
        stop: &AtomicBool,
        maximum: usize,
    ) -> Result<TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>, RulePlanPrologueFailure>
    where
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
            return Err(PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(
                PortError::Cancelled,
            ))
            .into());
        }

        let mut frame = self;
        let control = frame.control;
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
            let prep_work = copy_cbor_work(&budget.cbor_work);
            let floor = ControlBudgetFloor {
                visits: budget.floor.visits,
                work_bytes: budget.floor.work_bytes,
                ordinary_bytes: budget.floor.ordinary_bytes,
                nodes: budget.floor.nodes,
                read_bytes: budget.floor.read_bytes,
                write_bytes: budget.floor.write_bytes,
                operations: budget.floor.operations,
            };
            let mut adapter_sidecar: Option<PaidRuleAdapterError> = None;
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
                    .map_err(|err| {
                        adapter_sidecar = Some(err);
                        PagedActionError::Invalid("governed rule-plan preparation failed")
                    })?;
                    // Ensure preparation itself left `budget.floor` intact.
                    ctx.with_protected_budget(floor, |r| r.check())?;
                    Ok(pair)
                })
            });
            match tx_res {
                Ok(pair) => pair,
                Err(_) if adapter_sidecar.is_some() => {
                    return Err(RulePlanPrologueFailure::RuleAdapter(
                        adapter_sidecar.unwrap(),
                    ));
                }
                Err(page_err) => return Err(RulePlanPrologueFailure::Control(page_err)),
            }
        };

        #[cfg(any(test, feature = "test-support"))]
        let schedule = host::span(|t| &mut t.schedule_ns);
        let initial_read_point = frame.compute_rule_candidate_read_point(domain, maximum)?;
        let routing_worker = clone_raw_worker(worker);
        let mut backing = IndexedControlFloorBacking::new(control, &budget.floor);
        let mut route_failure_slot = None;
        let run_work = copy_cbor_work(&budget.cbor_work);

        let exec_res = {
            let callbacks = FrameRuleCallbacks {
                frame: &mut frame,
                domain,
                plan,
                routing_worker,
                route_failure: None,
                maximum,
            };
            // Capture any underlying `EventRouteFailure` if `post_event` aborts.
            execute_serial_rule_plan_with_route_capture(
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
                worker,
                run_work,
                callbacks,
                &mut route_failure_slot,
            )
        };

        let (evidence, tail_ledger, held_ordinary) = match exec_res {
            Ok(tuple) => tuple,
            Err(adapter_err) => {
                if let Some(route_err) = route_failure_slot {
                    return Err(RulePlanPrologueFailure::EventRoute(route_err));
                }
                return Err(RulePlanPrologueFailure::RuleAdapter(adapter_err));
            }
        };

        #[cfg(any(test, feature = "test-support"))]
        drop(schedule);
        #[cfg(any(test, feature = "test-support"))]
        host::evidence(|| evidence.evidence_digest());
        let phase = frame.finish_before_fifo(true)?;
        Ok(TickRulePrologueOutcome {
            phase,
            evidence: Some(evidence),
            tail_ledger: Some(tail_ledger),
            held_ordinary: Some(held_ordinary),
        })
    }
}

#[allow(clippy::too_many_arguments)]
fn execute_serial_rule_plan_with_route_capture<R, W, C, D>(
    backing: &mut IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>,
    stop: &AtomicBool,
    plan: &VerifiedActiveRulePlan,
    precomputed: &[crate::world::paid_rule_budget_scope::plan_host::PreparedGroupMetadata],
    execution_id: RuleHashV1,
    initial_read_point: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    logical_limit: LogicalUsage,
    later_bounds: LaterBounds,
    worker: &RawCommandWorker<'_>,
    cbor_work: CanonicalCborWorkV1,
    mut callbacks: FrameRuleCallbacks<'_, '_, '_, '_, '_, '_, R, W, C, D>,
    route_failure_out: &mut Option<EventRouteFailure>,
) -> Result<
    (
        VerifiedRulePlanExecutionEvidence,
        LogicalBudgetArithmetic,
        OrdinaryReservation,
    ),
    PaidRuleAdapterError,
>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    D: RuntimeRuleDomainPort<R, W, C>,
{
    struct ForwardingCallbacks<'a, 'cb, 'frame, 'io, 'parent, 'ctx, 'w, R, W, C, D>
    where
        R: MerkleNodeReader,
    {
        inner: &'a mut FrameRuleCallbacks<'cb, 'frame, 'io, 'parent, 'ctx, 'w, R, W, C, D>,
    }

    impl<R, W, C, D> RulePlanFrameCallbacks
        for ForwardingCallbacks<'_, '_, '_, '_, '_, '_, '_, R, W, C, D>
    where
        R: MerkleNodeReader + ValueNodeReader + Send + Sync,
        W: ValueNodeWriter,
        C: FnMut() -> bool,
        D: RuntimeRuleDomainPort<R, W, C>,
    {
        fn current_private_event_count(&self) -> usize {
            self.inner.current_private_event_count()
        }
        fn enter_group_candidate(
            &mut self,
            index: usize,
            group: &RuleGroupV1,
            proj: &crate::world::governed_rule_plan_binding::VerifiedGroupProjection,
        ) -> Result<RuleHashV1, PaidRuleAdapterError> {
            self.inner.enter_group_candidate(index, group, proj)
        }
        fn freeze_source(
            &mut self,
            binding: &ExecutionBinding,
            source: &RuleDescriptorRefV1,
            max_rows: usize,
            max_columns: usize,
        ) -> Result<FrozenRows, PortError> {
            self.inner
                .freeze_source(binding, source, max_rows, max_columns)
        }
        fn stage_sink(
            &mut self,
            binding: &ExecutionBinding,
            sink: &RuleDescriptorRefV1,
            rows: &FrozenRows,
        ) -> Result<(), PortError> {
            self.inner.stage_sink(binding, sink, rows)
        }
        fn route_group_original_events(
            &mut self,
            orig_start: usize,
            orig_end: usize,
        ) -> Result<usize, PaidRuleAdapterError> {
            self.inner.route_group_original_events(orig_start, orig_end)
        }
    }

    let res = execute_serial_rule_plan_on_backing(
        backing,
        stop,
        plan,
        precomputed,
        execution_id,
        initial_read_point,
        time,
        initial_journal_height,
        logical_limit,
        later_bounds,
        worker,
        cbor_work,
        ForwardingCallbacks {
            inner: &mut callbacks,
        },
    );
    *route_failure_out = callbacks.route_failure.take();
    res
}

/// Verify that a historical / Stage S1 re-execution produced the exact same
/// governed plan identity, ordered call receipts, and deterministic evidence digest.
pub(in crate::world) fn verify_replayed_rule_plan_evidence(
    expected_digest: &RuleHashV1,
    expected_plan_hash: &RuleHashV1,
    replayed: &VerifiedRulePlanExecutionEvidence,
) -> Result<(), PagedActionError> {
    if &replayed.plan_hash != expected_plan_hash || &replayed.evidence_digest() != expected_digest {
        return Err(PagedActionError::Invalid(
            "replayed governed rule-plan evidence mismatch",
        ));
    }
    Ok(())
}

// keep(dead_code): retains shadow equivalence comparators alongside live PagedFactoryWearRulePort
#[allow(dead_code)]
#[path = "paged_tick_factory_wear_shadow.rs"]
pub(in crate::world) mod factory_wear_shadow;

// keep(dead_code): paged multi-stage RulePlan domain ports shared with paged shadow/conformance tests
#[allow(dead_code)]
#[path = "paged_tick_transit_loss_port.rs"]
pub(in crate::world) mod transit_loss_port;

#[cfg(test)]
#[path = "paged_tick_rule_plan_tests.rs"]
pub(in crate::world) mod tests;

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "paged_tick_rule_plan_four_guest_tests.rs"]
mod four_guest_tests;
