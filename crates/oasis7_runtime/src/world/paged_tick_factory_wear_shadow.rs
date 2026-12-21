//! Dark-wired `factory-wear` v1 shadow equivalence, provenance-delta isolation,
//! and governed `RulePlanPrologueMode` harness over `TickFrame` (`#9175`,
//! `Active-Path-Impact: None`).
//!
//! Default production tick execution remains `NativeV0` (`"v0"`). This module:
//! 1. Bridges [`FactoryWearDomainAdapter`] onto [`RuntimeRuleDomainPort`] via
//!    [`PagedFactoryWearRulePort`], publishing staged `FactoryDurabilityChanged`
//!    original events through [`TickFrame::publish_depreciation`] before
//!    `[orig_start..orig_end)` routes to `post_event` subscribers.
//! 2. Enforces [`validate_factory_wear_plan_exclusivity`] and [`RulePlanPrologueMode`]
//!    (`ExecuteAdvancingTick` vs zero-WASM resume/replay skip modes) in
//!    [`execute_paged_factory_wear_with_mode`].
//! 3. Provides isolated, non-mutating shadow comparators
//!    ([`compare_paged_factory_wear_shadow_tick`] and
//!    [`compare_ordinary_factory_wear_shadow_prologue`]) that run `NativeV0` and
//!    `GovernedPlan` (`module.rule_plan.factory_wear_v1` `0.1.0`) on disposable
//!    candidates without mutating the live owner or falling back on error,
//!    verifying byte-for-byte business state/root/event/FIFO equivalence while
//!    isolating governed activation/receipt metadata as the sole provenance delta.

use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;

use oasis7_formal_protocol::{
    incremental_execution::{
        AuthorityBinding, ExecutionParent, ExecutionTransaction, TransactionLimits,
    },
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueIoBudget, ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::MemoryBudget;
use oasis7_wasm_abi::{
    CanonicalCborWorkV1, ModuleSandbox,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleHashV1, RulePlanLimitsV1, RuleWireBoundsV1,
        RuleWireErrorV1, encode_rule_plan_v1,
    },
};
use oasis7_wasm_orchestrator::{
    ColumnContract, CompileContracts, ExecutionBinding, FrozenRows, GroupColumns,
    GroupResourceBound, InputContract, LogicalUsage, NodeColumns, NodeResourceBound, PortError,
    RequiredSettlement, ResolvedSettlement, SettlementGroup, SettlementLimits, SinkColumns,
    SinkPort, SourcePort,
};
use oasis7_world_state::control_page_cbor::{
    ControlPageContext, ControlPageError, DomainEventParts, read_indexed_action_front,
};
use sha2::{Digest, Sha256};

use super::{
    RulePlanPrologueBudget, RulePlanPrologueFailure, RulePlanPrologueMode, RuntimeRuleDomainPort,
    TickRulePrologueOutcome, copy_cbor_work,
};
use crate::{
    ActionEnvelope, MaterialLedgerId, World, WorldError, WorldEvent, WorldEventBody,
    world::{
        ActiveRuleBinding, GovernedCompileContracts, GovernedNodeContract, GovernedNodeLimits,
        VerifiedActiveRulePlan,
        capability_authorization_command_stage::{IndexedCommandControl, RawCommandWorker},
        paged_actions::{
            PagedActionError, PagedActionWorld,
            commands::authorization::tick::{
                TickFrame, factory_depreciation::FactoryDepreciationRoute,
                spatial_beacon::BudgetedSpatialPhysics,
            },
        },
        paid_rule_budget_scope::{
            PaidRuleBudgetError, plan_host::VerifiedRulePlanExecutionEvidence,
            runtime_adapter::PaidRuleAdapterError,
        },
        rules::factory_wear_rule_adapter::{
            FACTORY_WEAR_SOURCE_COLUMNS, FACTORY_WEAR_V1_GROUP_ID, FACTORY_WEAR_V1_NODE_ID,
            FactoryWearDomainAdapter, FactoryWearPlanExclusivityError, FactoryWearPlanNodeConfig,
            build_factory_wear_v1_rule_plan, factory_wear_node_schema_descriptor_v1,
            factory_wear_output_column_ranges_v1, factory_wear_sink_descriptor_v1,
            factory_wear_source_column_ranges_v1, factory_wear_source_descriptor_v1,
            validate_factory_wear_plan_exclusivity,
        },
    },
};

const OVERLAY_DOMAIN: &[u8] = b"oasis7.runtime.factory_wear.overlay.v1";
pub(in crate::world) const FACTORY_WEAR_SYSTEM_ID: &str = "system.rule_plan.industrial";
pub(in crate::world) const FACTORY_WEAR_INSTANCE_ID: &str = "inst.rule_plan.factory_wear_v1";

/// `RuntimeRuleDomainPort` bridge wrapping [`FactoryWearDomainAdapter`] over a
/// private [`TickFrame`].
///
/// Candidate durability updates and legacy `hardware_part` ledger normalizations
/// are published directly into `TickFrame` via [`TickFrame::publish_depreciation`],
/// so `TickFrame::prefix_state_root` and `TickFrame::commands.stage` capture the
/// exact pre-`post_event` and post-FIFO state identically to `NativeV0`.
pub(in crate::world) struct PagedFactoryWearRulePort<'a> {
    world: &'a World,
    maximum_spatial_bytes: usize,
    adapter: Option<FactoryWearDomainAdapter<'a>>,
    pub(in crate::world) freeze_calls: usize,
    pub(in crate::world) stage_calls: usize,
    pub(in crate::world) staged_original_events: usize,
    pub(in crate::world) seen_read_points: Vec<RuleHashV1>,
}

impl<'a> PagedFactoryWearRulePort<'a> {
    pub(in crate::world) fn new(world: &'a World) -> Self {
        Self::with_maximum(world, 1 << 20)
    }

    pub(in crate::world) fn with_maximum(world: &'a World, maximum_spatial_bytes: usize) -> Self {
        Self {
            world,
            maximum_spatial_bytes,
            adapter: None,
            freeze_calls: 0,
            stage_calls: 0,
            staged_original_events: 0,
            seen_read_points: Vec::new(),
        }
    }
}

impl<R, W, C> RuntimeRuleDomainPort<R, W, C> for PagedFactoryWearRulePort<'_>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    fn candidate_overlay_digest(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, PagedActionError> {
        ctx.charge_work(2, 32)?;
        let mut h = Sha256::new();
        h.update(OVERLAY_DOMAIN);
        h.update((self.freeze_calls as u64).to_be_bytes());
        h.update((self.stage_calls as u64).to_be_bytes());
        h.update((self.staged_original_events as u64).to_be_bytes());
        Ok(h.finalize().into())
    }

    fn freeze_group(
        &mut self,
        frame: &TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        if self.adapter.is_some() || !std::ptr::eq(self.world, frame.agents.projection_base()) {
            return Err(PortError::Refused);
        }
        let world = self.world;
        let max_spatial = self.maximum_spatial_bytes;
        let tick_time = frame.clock.time();
        // Charge control-page qualification, verify that no earlier group or
        // prologue mutation altered `frame.factories` or `frame.recipes` prior to
        // freezing `factory-wear`'s tick-start view, and meter both active
        // workload collection and spatial physics fail-closed identically to
        // `prepare_factory_depreciation_batch`.
        let (paid_jobs, _workload_fee, site_wear_overrides, _overrides_fee) = frame
            .contribute(|ctx| {
                ctx.qualify_owned_control_allocations()?;
                ctx.charge_work(
                    (world.state.factories.len().saturating_add(2)) as u64,
                    (world.state.factories.len().saturating_mul(64)) as u64,
                )?;
                if !frame.factories.projection_base_matches(&world.state)
                    || frame.factories.recipes.pending_len() != 0
                {
                    return Err(PagedActionError::Invalid(
                        "tick factory depreciation source modified before freeze",
                    ));
                }
                let mut has_eligible = false;
                for factory in world.state.factories.values() {
                    let current = factory.durability_ppm.clamp(0, 1_000_000);
                    let maint = factory.spec.maintenance_per_tick.max(0);
                    if factory.built_at < tick_time && current > 0 && maint > 0 {
                        has_eligible = true;
                        break;
                    }
                }
                let (jobs_map, jobs_fee) = if has_eligible {
                    let (map, fee) = super::super::factory_depreciation::collect_paid_active_jobs_by_embedded_factory_id(
                        world,
                        &frame.factories,
                        tick_time,
                        ctx,
                    )?;
                    (map, Some(fee))
                } else {
                    (BTreeMap::new(), None)
                };
                let spatial = BudgetedSpatialPhysics::decode_from_state(
                    &world.state,
                    true,
                    max_spatial,
                    ctx,
                )?;
                let max_override_bytes = if spatial.is_some() {
                    world.state.factories.values().fold(
                        std::mem::size_of::<BTreeMap<String, u32>>(),
                        |acc, f| acc.saturating_add(f.site_id.len()).saturating_add(64),
                    )
                } else {
                    std::mem::size_of::<BTreeMap<String, u32>>()
                };
                let overrides_fee = ctx.memory_budget().reserve(
                    max_override_bytes,
                    oasis7_proto::memory_budget::MemoryClass::Ordinary,
                )?;
                let mut overrides = BTreeMap::new();
                if let Some(phys) = spatial.as_ref() {
                    for factory in world.state.factories.values() {
                        let current = factory.durability_ppm.clamp(0, 1_000_000);
                        let maint = factory.spec.maintenance_per_tick.max(0);
                        if factory.built_at < tick_time && current > 0 && maint > 0 {
                            let bps = phys.site_wear_bps(&factory.site_id, tick_time, ctx)?;
                            overrides.insert(factory.site_id.clone(), bps);
                        }
                    }
                }
                Ok((jobs_map, jobs_fee, overrides, overrides_fee))
            })
            .map_err(|err| match err {
                PagedActionError::Page(_) => PortError::Limit,
                _ => PortError::Refused,
            })?;

        let mut adapter = FactoryWearDomainAdapter::with_paid_workload_and_site_wear_overrides(
            world,
            tick_time,
            paid_jobs,
            site_wear_overrides,
        );
        let frozen = adapter.freeze(binding, source, max_rows, max_columns)?;
        self.freeze_calls = self.freeze_calls.saturating_add(1);
        self.seen_read_points.push(binding.candidate_read_point);
        self.adapter = Some(adapter);
        Ok(frozen)
    }

    fn stage_terminal(
        &mut self,
        frame: &mut TickFrame<'_, '_, '_, '_, R, W, C>,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
        maximum: usize,
    ) -> Result<(), PortError> {
        let Some(mut adapter) = self.adapter.take() else {
            return Err(PortError::Refused);
        };
        adapter.stage(binding, sink, rows)?;
        let staged = adapter.into_staged()?;
        for body in staged.staged_event_bodies() {
            let WorldEventBody::Domain(domain_event) = body else {
                return Err(PortError::InvalidData);
            };
            let owned_body = frame
                .contribute(|ctx| {
                    Ok(ctx.construct_tick_domain_event_body(
                        DomainEventParts::borrow_fields(domain_event),
                        maximum,
                    )?)
                })
                .map_err(|_| PortError::Refused)?;
            frame
                .publish_depreciation(owned_body, maximum)
                .map_err(|_| PortError::Refused)?;
        }
        self.stage_calls = self.stage_calls.saturating_add(1);
        self.staged_original_events = self
            .staged_original_events
            .saturating_add(staged.staged_event_bodies().len());
        Ok(())
    }
}

/// Validate `factory-wear` plan exclusivity on a governed plan before execution,
/// refusing any plan that omits `factory-wear`, duplicates it, splits source/sink,
/// or places an earlier group ahead of `factory-wear`.
pub(in crate::world) fn ensure_verified_factory_wear_plan_exclusivity(
    plan: &VerifiedActiveRulePlan,
) -> Result<usize, FactoryWearPlanExclusivityError> {
    validate_factory_wear_plan_exclusivity(plan.compiled().plan(), |_earlier_group| true)
}

/// Execute one paged `factory-wear` prologue respecting [`RulePlanPrologueMode`]
/// and [`validate_factory_wear_plan_exclusivity`] without silent fallback to `NativeV0`.
#[allow(clippy::too_many_arguments)]
pub(super) fn execute_paged_factory_wear_with_mode<'frame, 'io, 'parent, 'ctx, R, W, C>(
    owner: &'frame PagedActionWorld<R>,
    control: &'frame IndexedCommandControl<'io, 'parent, 'ctx, R, W, C>,
    binding: &ActiveRuleBinding,
    mode: RulePlanPrologueMode,
    budget: &RulePlanPrologueBudget,
    domain: &mut PagedFactoryWearRulePort<'_>,
    worker: &mut RawCommandWorker<'_>,
    stop: &AtomicBool,
    maximum: usize,
) -> Result<TickRulePrologueOutcome<'frame, 'io, 'parent, 'ctx, R, W, C>, RulePlanPrologueFailure>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    if !mode.should_execute_prologue() {
        if stop.load(std::sync::atomic::Ordering::Acquire)
            || worker.cancelled.load(std::sync::atomic::Ordering::Acquire)
        {
            return Err(PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(
                PortError::Cancelled,
            ))
            .into());
        }
        let mut frame = TickFrame::begin(owner, control)?;
        frame.clock =
            crate::world::step_staged_clock::TickClockDelta::unchanged(frame.base.state.time);
        let phase = frame.finish_before_fifo(true)?;
        return Ok(TickRulePrologueOutcome {
            phase,
            evidence: None,
            tail_ledger: None,
            held_ordinary: None,
        });
    }
    if let ActiveRuleBinding::GovernedPlan(plan) = binding
        && ensure_verified_factory_wear_plan_exclusivity(plan).is_err()
    {
        let err = PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(PortError::Refused));
        control.with_io(|tx, _, _, ctx| {
            let failed = || {
                oasis7_world_state::control_page_cbor::ControlPageError::Invalid(
                    "factory-wear plan exclusivity refused",
                )
            };
            let _ = tx.contribute::<(), _>(|_| Err(failed()));
            let _ = ctx.contribute::<(), _>(|_| Err(failed()));
        });
        return Err(RulePlanPrologueFailure::RuleAdapter(err));
    }
    TickFrame::begin_before_fifo_with_rule_binding(
        owner, control, binding, budget, domain, worker, stop, maximum,
    )
}

/// Governed execution provenance isolated from business state/events during
/// shadow comparison (`Active-Path-Impact: None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in crate::world) struct FactoryWearShadowProvenanceDelta {
    pub activation_id: RuleHashV1,
    pub plan_hash: RuleHashV1,
    pub evidence_digest: RuleHashV1,
    pub frozen_rows: usize,
    pub wasm_calls: u64,
    pub total_fuel_used: u64,
    pub original_events: usize,
    pub post_event_routes: usize,
}

/// Result of comparing disposable `NativeV0` and `GovernedPlan` (`factory_wear_v1`)
/// shadow transactions over the same untouched [`PagedActionWorld`].
#[derive(Debug, Clone, PartialEq)]
pub(in crate::world) struct PagedFactoryWearShadowReport {
    pub business_equivalent: bool,
    pub prefix_state_root: String,
    pub governed_prefix_state_root: String,
    pub events: Vec<WorldEvent>,
    pub governed_events: Vec<WorldEvent>,
    pub factory_durabilities: BTreeMap<String, i64>,
    pub governed_factory_durabilities: BTreeMap<String, i64>,
    pub world_hardware_parts: i64,
    pub governed_world_hardware_parts: i64,
    pub remaining_fifo_front: Option<ActionEnvelope>,
    pub governed_remaining_fifo_front: Option<ActionEnvelope>,
    pub provenance_delta: FactoryWearShadowProvenanceDelta,
}

#[derive(Debug)]
pub(in crate::world) enum FactoryWearShadowError {
    ExpectedGovernedPlanBinding,
    NativeFailed(RulePlanPrologueFailure),
    GovernedFailed(RulePlanPrologueFailure),
    FifoFailed,
    Control(PagedActionError),
}

impl From<PagedActionError> for FactoryWearShadowError {
    fn from(err: PagedActionError) -> Self {
        Self::Control(err)
    }
}

impl From<ControlPageError> for FactoryWearShadowError {
    fn from(err: ControlPageError) -> Self {
        Self::Control(PagedActionError::from(err))
    }
}

struct CapturedCandidateSnapshot {
    prefix_state_root: String,
    events: Vec<WorldEvent>,
    factory_durabilities: BTreeMap<String, i64>,
    world_hardware_parts: i64,
    remaining_fifo_front: Option<ActionEnvelope>,
}

fn capture_frame_snapshot<R, W, C>(
    frame: &mut TickFrame<'_, '_, '_, '_, R, W, C>,
    control: &IndexedCommandControl<'_, '_, '_, R, W, C>,
    maximum: usize,
) -> Result<CapturedCandidateSnapshot, PagedActionError>
where
    R: MerkleNodeReader + ValueNodeReader + Send + Sync,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
{
    let prefix_state_root = (*frame.prefix_state_root(maximum)?).clone();
    let mut events = Vec::new();
    if let Some(stage) = frame.commands.stage.as_ref() {
        for idx in 0..stage.private_event_count() {
            events.push(
                stage
                    .clone_private_tick_event(control, idx, maximum)?
                    .value()
                    .clone(),
            );
        }
    }
    let factory_keys: Vec<String> = frame.base.state.factories.keys().cloned().collect();
    let (factory_durabilities, world_hardware_parts, remaining_fifo_front) =
        control.with_io(|tx, source, _, ctx| -> Result<_, PagedActionError> {
            let mut durabilities = BTreeMap::new();
            for key in &factory_keys {
                if let Some(view) = frame.factories.read(key, ctx)? {
                    durabilities.insert(key.clone(), view.durability_ppm());
                }
            }
            let ledger = MaterialLedgerId::World;
            let hw_parts = frame.materials.raw_balance(&ledger, "hardware_part", ctx)?;
            let front = read_indexed_action_front(tx, source, ctx, maximum)?
                .map(|reserved| (*reserved).clone());
            Ok((durabilities, hw_parts, front))
        })?;

    Ok(CapturedCandidateSnapshot {
        prefix_state_root,
        events,
        factory_durabilities,
        world_hardware_parts,
        remaining_fifo_front,
    })
}

/// Shadow comparison parameters for [`compare_paged_factory_wear_shadow_tick`].
pub(in crate::world) struct PagedShadowComparisonConfig<'a> {
    pub memory: &'a MemoryBudget,
    pub io_quota: ValueIoBudget,
    pub cbor_work: CanonicalCborWorkV1,
    pub work_visits: u64,
    pub tx_limits: TransactionLimits,
    pub budget: &'a RulePlanPrologueBudget,
    pub drain_fifo: bool,
    pub maximum: usize,
}

fn shadow_execution_parent(
    roots: oasis7_formal_protocol::incremental_execution::RootSetV1,
) -> ExecutionParent {
    ExecutionParent {
        commit: [6; 32],
        roots,
        authority: AuthorityBinding {
            token: [7; 32],
            epoch: 1,
        },
    }
}

/// Run isolated `NativeV0` and `GovernedPlan` (`module.rule_plan.factory_wear_v1`)
/// shadow transactions against `owner` without mutating `owner` or falling back
/// on error, and compare their resulting state roots, event streams, durability
/// projections, normalized material ledgers, and FIFO queues.
pub(in crate::world) fn compare_paged_factory_wear_shadow_tick<R>(
    owner: &PagedActionWorld<R>,
    pages: &R,
    governed_binding: &ActiveRuleBinding,
    cfg: &PagedShadowComparisonConfig<'_>,
    worker_template: &RawCommandWorker<'_>,
) -> Result<PagedFactoryWearShadowReport, FactoryWearShadowError>
where
    R: MerkleNodeReader + ValueNodeReader + ValueNodeWriter + Clone + Send + Sync,
{
    let ActiveRuleBinding::GovernedPlan(_) = governed_binding else {
        return Err(FactoryWearShadowError::ExpectedGovernedPlanBinding);
    };
    let before_roots = owner.roots().clone();
    let before_metadata = owner.metadata();
    let before_journal_len = owner.state().world.journal.events.len();

    let native_snap = {
        let mut sink = pages.clone();
        let mut q = cfg.io_quota.clone();
        let mut ctx = ControlPageContext::new(
            cfg.memory,
            &mut q,
            copy_cbor_work(&cfg.cbor_work),
            cfg.work_visits,
            || false,
        )
        .map_err(PagedActionError::from)?;
        let parent = shadow_execution_parent(before_roots.clone());
        let mut tx = ExecutionTransaction::begin(parent, [8; 32], pages, cfg.memory, cfg.tx_limits)
            .map_err(PagedActionError::from)?;
        let control =
            IndexedCommandControl::new(&mut tx, pages, &mut sink, &mut ctx, 8192, cfg.maximum)?;
        let stop = AtomicBool::new(false);
        let base_worker = super::clone_raw_worker(worker_template);
        let mut worker = RawCommandWorker {
            executable: base_worker.executable,
            limits: base_worker.limits,
            cancelled: &stop,
            maximum_owned: base_worker.maximum_owned,
        };
        let phase = TickFrame::begin_native_v0_shadow_before_fifo(
            owner,
            &control,
            FactoryDepreciationRoute::WithModules(&mut worker),
            cfg.maximum,
        )
        .map_err(|e| FactoryWearShadowError::NativeFailed(e.into()))?;
        if cfg.drain_fifo {
            let mut drained = phase
                .drain_native_fifo(&mut worker, cfg.maximum)
                .map_err(|_| FactoryWearShadowError::FifoFailed)?;
            capture_frame_snapshot(&mut drained.frame, &control, cfg.maximum)?
        } else {
            let mut frame = phase.into_tick();
            capture_frame_snapshot(&mut frame, &control, cfg.maximum)?
        }
    };

    let (governed_snap, evidence) = {
        let mut sink = pages.clone();
        let mut q = cfg.io_quota.clone();
        let mut ctx = ControlPageContext::new(
            cfg.memory,
            &mut q,
            copy_cbor_work(&cfg.cbor_work),
            cfg.work_visits,
            || false,
        )
        .map_err(PagedActionError::from)?;
        let parent = shadow_execution_parent(before_roots.clone());
        let mut tx = ExecutionTransaction::begin(parent, [8; 32], pages, cfg.memory, cfg.tx_limits)
            .map_err(PagedActionError::from)?;
        let control =
            IndexedCommandControl::new(&mut tx, pages, &mut sink, &mut ctx, 8192, cfg.maximum)?;
        let stop = AtomicBool::new(false);
        let base_worker = super::clone_raw_worker(worker_template);
        let mut worker = RawCommandWorker {
            executable: base_worker.executable,
            limits: base_worker.limits,
            cancelled: &stop,
            maximum_owned: base_worker.maximum_owned,
        };
        let mut domain = PagedFactoryWearRulePort::new(&owner.state().world);
        let outcome = execute_paged_factory_wear_with_mode(
            owner,
            &control,
            governed_binding,
            RulePlanPrologueMode::ExecuteAdvancingTick,
            cfg.budget,
            &mut domain,
            &mut worker,
            &stop,
            cfg.maximum,
        )
        .map_err(FactoryWearShadowError::GovernedFailed)?;
        let ev: VerifiedRulePlanExecutionEvidence = outcome
            .evidence
            .ok_or(FactoryWearShadowError::ExpectedGovernedPlanBinding)?;
        let snap = if cfg.drain_fifo {
            let mut drained = outcome
                .phase
                .drain_native_fifo(&mut worker, cfg.maximum)
                .map_err(|_| FactoryWearShadowError::FifoFailed)?;
            capture_frame_snapshot(&mut drained.frame, &control, cfg.maximum)?
        } else {
            let mut frame = outcome.phase.into_tick();
            capture_frame_snapshot(&mut frame, &control, cfg.maximum)?
        };
        (snap, ev)
    };

    debug_assert_eq!(owner.roots(), &before_roots);
    debug_assert_eq!(owner.metadata(), before_metadata);
    debug_assert_eq!(owner.state().world.journal.events.len(), before_journal_len);

    let total_fuel_used = evidence
        .call_receipts
        .iter()
        .map(|r| r.delivery.usage.fuel_used)
        .sum();
    let group_ev = evidence.groups.first();
    let frozen_rows = group_ev.map_or(0, |g| g.frozen_rows);
    let original_events = group_ev.map_or(0, |g| {
        g.original_events_end
            .saturating_sub(g.original_events_start)
    });
    let post_event_routes = group_ev.map_or(0, |g| g.post_event_routes);

    let business_equivalent = native_snap.prefix_state_root == governed_snap.prefix_state_root
        && native_snap.events == governed_snap.events
        && native_snap.factory_durabilities == governed_snap.factory_durabilities
        && native_snap.world_hardware_parts == governed_snap.world_hardware_parts
        && native_snap.remaining_fifo_front == governed_snap.remaining_fifo_front;

    Ok(PagedFactoryWearShadowReport {
        business_equivalent,
        prefix_state_root: native_snap.prefix_state_root,
        governed_prefix_state_root: governed_snap.prefix_state_root,
        events: native_snap.events,
        governed_events: governed_snap.events,
        factory_durabilities: native_snap.factory_durabilities,
        governed_factory_durabilities: governed_snap.factory_durabilities,
        world_hardware_parts: native_snap.world_hardware_parts,
        governed_world_hardware_parts: governed_snap.world_hardware_parts,
        remaining_fifo_front: native_snap.remaining_fifo_front,
        governed_remaining_fifo_front: governed_snap.remaining_fifo_front,
        provenance_delta: FactoryWearShadowProvenanceDelta {
            activation_id: evidence.activation_id,
            plan_hash: evidence.plan_hash,
            evidence_digest: evidence.evidence_digest(),
            frozen_rows,
            wasm_calls: evidence.used.calls,
            total_fuel_used,
            original_events,
            post_event_routes,
        },
    })
}

/// Ordinary (`World` hot-candidate) shadow equivalence report comparing native
/// `World::process_factory_depreciation` + subscriber routing against staged
/// `FactoryWearDomainAdapter::apply_to_world_candidate` on disposable clones.
#[derive(Debug, Clone, PartialEq)]
pub(in crate::world) struct OrdinaryFactoryWearShadowReport {
    pub business_equivalent: bool,
    pub native_events: Vec<WorldEvent>,
    pub governed_events: Vec<WorldEvent>,
    pub native_factory_durabilities: BTreeMap<String, i64>,
    pub governed_factory_durabilities: BTreeMap<String, i64>,
    pub native_world_hardware_parts: i64,
    pub governed_world_hardware_parts: i64,
}

/// Compare ordinary `World` native factory depreciation against a staged
/// [`FactoryWearDomainAdapter`] result on two disposable `World` candidates
/// without mutating `base_world`.
pub(in crate::world) fn compare_ordinary_factory_wear_shadow_prologue(
    base_world: &World,
    staged_events_from_governed: &[WorldEventBody],
    native_sandbox: Option<&mut dyn ModuleSandbox>,
    governed_sandbox: Option<&mut dyn ModuleSandbox>,
) -> Result<(OrdinaryFactoryWearShadowReport, World), WorldError> {
    let start_idx = base_world.journal.events.len();

    let mut native_candidate = base_world.clone();
    native_candidate.state.time = native_candidate.state.time.saturating_add(1);
    let orig_native = native_candidate.process_factory_depreciation()?;
    if let Some(sb) = native_sandbox {
        for ev in &orig_native {
            native_candidate.route_event_to_modules(ev, sb)?;
        }
    }

    let mut governed_candidate = base_world.clone();
    governed_candidate.state.time = governed_candidate.state.time.saturating_add(1);
    let mut orig_governed = Vec::with_capacity(staged_events_from_governed.len());
    for body in staged_events_from_governed {
        governed_candidate.append_event(body.clone(), None)?;
        if let Some(ev) = governed_candidate.journal.events.last() {
            orig_governed.push(ev.clone());
        }
    }
    if let Some(sb) = governed_sandbox {
        for ev in &orig_governed {
            governed_candidate.route_event_to_modules(ev, sb)?;
        }
    }

    let native_events = native_candidate.journal.events[start_idx..].to_vec();
    let governed_events = governed_candidate.journal.events[start_idx..].to_vec();
    let native_factory_durabilities: BTreeMap<String, i64> = native_candidate
        .state
        .factories
        .iter()
        .map(|(k, f)| (k.clone(), f.durability_ppm))
        .collect();
    let governed_factory_durabilities: BTreeMap<String, i64> = governed_candidate
        .state
        .factories
        .iter()
        .map(|(k, f)| (k.clone(), f.durability_ppm))
        .collect();
    let ledger = MaterialLedgerId::World;
    let native_hw = native_candidate.ledger_material_balance(&ledger, "hardware_part");
    let governed_hw = governed_candidate.ledger_material_balance(&ledger, "hardware_part");

    let business_equivalent = native_events == governed_events
        && native_factory_durabilities == governed_factory_durabilities
        && native_hw == governed_hw
        && native_candidate.next_event_id == governed_candidate.next_event_id
        && native_candidate.state.module_states == governed_candidate.state.module_states;

    Ok((
        OrdinaryFactoryWearShadowReport {
            business_equivalent,
            native_events,
            governed_events,
            native_factory_durabilities,
            governed_factory_durabilities,
            native_world_hardware_parts: native_hw,
            governed_world_hardware_parts: governed_hw,
        },
        governed_candidate,
    ))
}

/// Reusable builder for canonical `factory-wear` v1 `RulePlanV1` bytes and
/// `GovernedCompileContracts` verification callback (`max_rows`, `batch_rows`).
pub(in crate::world) fn encode_canonical_factory_wear_plan_bytes(
    module_manifest_hash: RuleHashV1,
    wasm_hash: RuleHashV1,
    metering_schedule_hash: RuleHashV1,
    max_rows: u64,
    batch_rows: u64,
) -> Result<(RulePlanLimitsV1, Vec<u8>), RuleWireErrorV1> {
    let max_batches = max_rows.div_ceil(batch_rows.max(1)).max(1);
    let plan_limits = RulePlanLimitsV1 {
        groups: 1,
        nodes: 1,
        edges: 6,
        chain: 1,
        fanout: 1,
        rows: max_rows.max(16),
        calls: max_batches.max(16),
        input_bytes: max_batches.saturating_mul(16_384).max(262_144),
        request_bytes: max_batches.saturating_mul(524_288).max(4_194_304),
        output_bytes: max_batches.saturating_mul(4_096).max(262_144),
        fuel: max_batches.saturating_mul(2_000_000).max(8_000_000),
        work: max_batches
            .saturating_mul(50_000)
            .saturating_add(50_000)
            .max(500_000),
        live_bytes: 524_288,
        original_events: max_rows.max(16),
    };
    let plan = build_factory_wear_v1_rule_plan(FactoryWearPlanNodeConfig {
        system_id: FACTORY_WEAR_SYSTEM_ID.to_owned(),
        instance_id: FACTORY_WEAR_INSTANCE_ID.to_owned(),
        module_version: crate::rule_builtin_wasm_artifact::RULE_FACTORY_WEAR_V0_1_0_VERSION
            .to_owned(),
        module_manifest_hash,
        wasm_hash,
        metering_schedule_hash,
        max_rows,
        batch_limits: RuleBatchLimitsV1 {
            rows: batch_rows,
            input_bytes: 16_384,
            request_bytes: 524_288,
            output_bytes: 4_096,
            batches: max_batches,
        },
        plan_limits: plan_limits.clone(),
    });
    let bytes = encode_rule_plan_v1(
        &plan,
        RuleWireBoundsV1 {
            max_bytes: 65_536,
            max_items: 16_384,
        },
    )?;
    Ok((plan_limits, bytes))
}

/// Invoke `f` with the canonical [`GovernedCompileContracts`] for `factory-wear` v1.
pub(in crate::world) fn with_factory_wear_compile_contracts<T>(
    plan_limits: &RulePlanLimitsV1,
    max_rows: u64,
    batch_rows: u64,
    wasm_byte_len: usize,
    f: impl FnOnce(GovernedCompileContracts<'_>) -> T,
) -> T {
    let max_batches = max_rows.div_ceil(batch_rows.max(1)).max(1);
    let src_ranges = factory_wear_source_column_ranges_v1();
    let out_ranges = factory_wear_output_column_ranges_v1();
    let src_desc = factory_wear_source_descriptor_v1();
    let sink_desc = factory_wear_sink_descriptor_v1();
    let node_schema = factory_wear_node_schema_descriptor_v1();
    let labels = [
        ("built_at", "tick"),
        ("current_ppm", "ppm"),
        ("maintenance", "units_per_tick"),
        ("slots", "slots"),
        ("jobs", "jobs"),
    ];
    let src_contracts: [ColumnContract<'_>; FACTORY_WEAR_SOURCE_COLUMNS] =
        std::array::from_fn(|i| ColumnContract {
            semantic: labels[i].0,
            unit: labels[i].1,
            min: src_ranges[i].0,
            max: src_ranges[i].1,
        });
    let out_contracts = [ColumnContract {
        semantic: "loss_ppm",
        unit: "ppm",
        min: out_ranges[0].0,
        max: out_ranges[0].1,
    }];
    let permitted_src: [oasis7_wasm_abi::rule_plan::RuleInputRefV1; FACTORY_WEAR_SOURCE_COLUMNS] =
        std::array::from_fn(|i| oasis7_wasm_abi::rule_plan::RuleInputRefV1::Source(i as u64));
    let permitted_sink =
        [oasis7_wasm_abi::rule_plan::RuleInputRefV1::EarlierNode { node: 0, column: 0 }];
    let node_inputs: [InputContract<'_>; FACTORY_WEAR_SOURCE_COLUMNS] =
        std::array::from_fn(|i| InputContract {
            column: src_contracts[i],
            permitted: &permitted_src[i],
        });
    let sink_inputs = [InputContract {
        column: out_contracts[0],
        permitted: &permitted_sink[0],
    }];
    let node_cols = [NodeColumns {
        node_id: FACTORY_WEAR_V1_NODE_ID,
        descriptor: &node_schema,
        inputs: &node_inputs,
        outputs: &out_contracts,
    }];
    let sink_cols = [SinkColumns {
        descriptor: &sink_desc,
        inputs: &sink_inputs,
    }];
    let group_cols = [GroupColumns {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        source: &src_desc,
        source_columns: &src_contracts,
        nodes: &node_cols,
        sinks: &sink_cols,
    }];
    let required = [RequiredSettlement {
        id: "settlement.industrial.factory_wear_v1",
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        read_point: "tick_prologue",
    }];
    let terminals = [ResolvedSettlement {
        adapter: &sink_desc,
        id: "settlement.industrial.factory_wear_v1",
        read_point: "tick_prologue",
        writes: &["industrial.factory_durability"],
        must_be_unmodified: &["industrial.factories", "industrial.workload"],
    }];
    let settlements = [SettlementGroup {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        terminals: &terminals,
    }];
    let node_res = [NodeResourceBound {
        node_id: FACTORY_WEAR_V1_NODE_ID,
        instance_id: FACTORY_WEAR_INSTANCE_ID,
        batches: max_batches,
        input_per_call: 16_384,
        request_per_call: 524_288,
        output_per_call: 4_096,
        fuel_per_call: 2_000_000,
        work_per_call: 50_000,
        instance_call_limit: max_batches.clamp(16, 64),
    }];
    let group_res = [GroupResourceBound {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        nodes: &node_res,
        other_work: 50_000,
        live_bytes: 131_072,
        original_events: max_rows,
    }];
    let node_contracts = [GovernedNodeContract {
        group_id: FACTORY_WEAR_V1_GROUP_ID,
        node_id: FACTORY_WEAR_V1_NODE_ID,
        system_id: FACTORY_WEAR_SYSTEM_ID,
        instance_id: FACTORY_WEAR_INSTANCE_ID,
        descriptor: &node_schema,
    }];
    f(GovernedCompileContracts {
        host_limits: plan_limits,
        host_usage: LogicalUsage {
            calls: plan_limits.calls,
            fuel: plan_limits.fuel,
            work: plan_limits.work,
            input_bytes: plan_limits.input_bytes,
            request_bytes: plan_limits.request_bytes,
            output_bytes: plan_limits.output_bytes,
            live_bytes: plan_limits.live_bytes,
            original_events: plan_limits.original_events,
        },
        contracts: CompileContracts {
            columns: &group_cols,
            max_columns: 16,
            required: &required,
            settlements: &settlements,
            ordered_writes: &[],
            settlement_limits: SettlementLimits {
                terminals: 2,
                scope_atoms: 4,
                ordered_permissions: 0,
                comparisons: 8,
            },
            resources: &group_res,
            persistent_live_bytes: 32_768,
        },
        node_contracts: &node_contracts,
        node_limits: GovernedNodeLimits {
            groups: 1,
            nodes: 1,
            artifact_bytes: wasm_byte_len,
            total_artifact_bytes: wasm_byte_len,
        },
    })
}

#[cfg(test)]
#[path = "paged_tick_factory_wear_shadow_tests.rs"]
pub(in crate::world) mod tests;
