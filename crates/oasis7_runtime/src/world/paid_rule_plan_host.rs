//! Runtime multi-group serial `RulePlan` host, non-reentrant control-floor backing,
//! and deterministic execution evidence (#9173).
//!
//! Bridges [`VerifiedActiveRulePlan`] and [`PaidSerialRuleRunner`] across:
//! 1. Non-reentrant [`IndexedControlFloorBacking`] implementing [`PaidControlBacking`]
//!    over [`IndexedCommandControl`] while an upfront [`OrdinaryReservation`] locks
//!    `floor.ordinary_bytes` continuously with zero drop-and-reacquire gap.
//! 2. Pre-group live node/manifest/artifact/modsig verification (including for
//!    zero-row groups) and exact [`measure_wire_envelope`] outer CBOR template sizing.
//! 3. Multi-group [`SerialPlanHost`] execution that applies all terminal rows of
//!    Group `i` to the private candidate first, freezes `[orig_start..orig_end)` so
//!    subscriber-derived events are excluded, routes Group `i` original events via
//!    `post_event`, and computes Group `i + 1`'s fresh `candidate_read_point` before
//!    Group `i + 1` freezes its source.
//! 4. Ordered [`VerifiedRulePlanExecutionEvidence`] with deterministic domain-separated
//!    `evidence_digest()`, consuming zero business event IDs.

pub(in crate::world) use super::plan_evidence::{
    IndexedControlFloorBacking, VerifiedGroupExecutionEvidence, VerifiedRulePlanExecutionEvidence,
    compute_rule_execution_id,
};
use super::{
    COUNTER_BYTES, COUNTER_WORK, LaterBounds, PaidControlBacking, PaidRuleBudgetError,
    PaidRuleBudgetScope,
    runtime_adapter::{
        PaidRuleAdapterError, PaidRuleFailureKind, PaidSerialRuleRunner, RetainedRuleRows,
    },
    terminal::TerminalBudget,
};
use crate::world::{
    World,
    capability_authorization_command_stage::RawCommandWorker,
    governed_rule_plan_binding::{VerifiedActiveRulePlan, VerifiedGroupProjection},
    paged_actions::commands::authorization::tick::{
        manifest_hash::ManifestHashSource, module_read_view::ModuleReadView,
    },
    rule_plan_candidate::matches_manifest,
};
use oasis7_formal_protocol::{
    incremental_state::MerkleNodeReader,
    incremental_value::{ValueNodeReader, ValueNodeWriter},
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryReservation, OrdinaryReservation};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, ModuleCallCaller, ModuleCallInput, ModuleCallOrigin, ModuleCallRequest,
    ModuleContext, ModuleEmit, ModuleLimits, ModuleOutput,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleHashV1, RuleInputRefV1,
        rule_hash_hex_v1,
    },
};
use oasis7_wasm_orchestrator::{
    CancellationPort, ColumnSpec, ColumnWidth, ExecutionBinding, FrozenRows,
    GroupPreparationLimits, LogicalBudgetArithmetic, LogicalUsage, PortError, SerialCallSite,
    SerialGroupInputs, SerialPlanHost, SerialStage, SinkPort, SourcePort, TerminalGroupLimits,
    TerminalSpec, WireEnvelopeFixed, WireNode, canonical_head_len, measure_wire_envelope,
};
use oasis7_world_state::control_page_cbor::{
    ControlBudgetFloor, ControlPageContext, ControlPageError,
};
use std::{
    cell::RefCell,
    mem::size_of,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};

pub(in crate::world) struct PreparedNodeMetadata {
    pub input_columns: Vec<ColumnWidth>,
    pub output_values_bytes: u64,
    pub fixed: WireEnvelopeFixed,
    pub effective_limits: RuleBatchLimitsV1,
    pub module_limits: ModuleLimits,
    pub wasm: Arc<[u8]>,
    _fee: MemoryReservation,
}

pub(in crate::world) struct PreparedGroupMetadata {
    pub nodes: Vec<PreparedNodeMetadata>,
    _fee: MemoryReservation,
}

struct CtxStreamAllocator<'a, 'ctx, C> {
    ctx: RefCell<&'a mut ControlPageContext<'ctx, C>>,
    first: RefCell<Option<ControlPageError>>,
}

impl<C: FnMut() -> bool> CanonicalCborAllocator for CtxStreamAllocator<'_, '_, C> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        match self
            .ctx
            .borrow_mut()
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
        {
            Ok(charge) => Ok(charge),
            Err(err) => {
                self.first
                    .borrow_mut()
                    .get_or_insert_with(|| ControlPageError::from(err));
                Err(CanonicalCborStreamError::ResourceLimited(
                    "wire envelope measure allocation",
                ))
            }
        }
    }

    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        match self.ctx.borrow_mut().charge_work(visits, bytes) {
            Ok(()) => Ok(()),
            Err(err) => {
                self.first.borrow_mut().get_or_insert(err);
                Err(CanonicalCborStreamError::ResourceLimited(
                    "wire envelope measure work",
                ))
            }
        }
    }
}

fn try_alloc_string(src: &str) -> Result<String, PortError> {
    let mut out = String::new();
    out.try_reserve_exact(src.len())
        .map_err(|_| PortError::Limit)?;
    out.push_str(src);
    Ok(out)
}

/// Verify plan ownership, world manifest match, and every group/node installation
/// against the live Tick `ModuleReadView`, measuring exact canonical wire templates
/// under paid `ControlPageContext` accounting.
#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn prepare_verified_plan_groups<C: FnMut() -> bool>(
    base_world: &World,
    live_manifest: &crate::Manifest,
    module_view: ModuleReadView<'_>,
    plan: &VerifiedActiveRulePlan,
    time: u64,
    initial_journal_height: u64,
    cbor_work: CanonicalCborWorkV1,
    ctx: &mut ControlPageContext<'_, C>,
) -> Result<(Vec<PreparedGroupMetadata>, MemoryReservation), PaidRuleAdapterError> {
    let bad = |port: PortError| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(port));

    if !plan.uses_budget(ctx.memory_budget()) {
        return Err(bad(PortError::Refused));
    }
    let expected_manifest = plan.governing_manifest_hash();
    if !matches_manifest(
        ManifestHashSource::World(&base_world.manifest),
        &expected_manifest,
        ctx,
    )
    .map_err(|_| bad(PortError::Refused))?
        || !matches_manifest(
            ManifestHashSource::World(live_manifest),
            &expected_manifest,
            ctx,
        )
        .map_err(|_| bad(PortError::Refused))?
    {
        return Err(bad(PortError::Refused));
    }

    let raw_plan = plan.plan();
    let verified_groups = plan.verified_groups();
    if raw_plan.groups.len() != verified_groups.len() || raw_plan.groups.is_empty() {
        return Err(bad(PortError::InvalidData));
    }

    let node_limits = plan.node_limits();
    let metering_hash = plan.metering_schedule_hash();
    let _shared_tpl_fee = ctx
        .memory_budget()
        .reserve(512, MemoryClass::Ordinary)
        .map_err(ControlPageError::from)?;
    let world_config_hex = rule_hash_hex_v1(&expected_manifest);
    let dummy_trace = "0".repeat(64);
    let emit_payload: serde_json::Value = serde_json::json!([1, dummy_trace, []]);

    let groups_bytes = raw_plan
        .groups
        .len()
        .checked_mul(size_of::<PreparedGroupMetadata>())
        .ok_or_else(|| bad(PortError::Limit))?;
    let outer_fee = ctx
        .memory_budget()
        .reserve(groups_bytes, MemoryClass::Ordinary)
        .map_err(ControlPageError::from)?;
    let mut groups_out = Vec::new();
    groups_out
        .try_reserve_exact(raw_plan.groups.len())
        .map_err(|_| bad(PortError::Limit))?;
    let mut total_bytes = groups_bytes;

    for (group, proj_group) in raw_plan.groups.iter().zip(verified_groups) {
        if group.nodes.len() != proj_group.nodes.len()
            || group.sinks.len() != proj_group.sinks.len()
        {
            return Err(bad(PortError::InvalidData));
        }
        let nodes_bytes = group
            .nodes
            .len()
            .checked_mul(size_of::<PreparedNodeMetadata>())
            .ok_or_else(|| bad(PortError::Limit))?;
        let group_fee = ctx
            .memory_budget()
            .reserve(nodes_bytes, MemoryClass::Ordinary)
            .map_err(ControlPageError::from)?;
        let mut nodes_out = Vec::new();
        nodes_out
            .try_reserve_exact(group.nodes.len())
            .map_err(|_| bad(PortError::Limit))?;
        total_bytes = total_bytes
            .checked_add(nodes_bytes)
            .ok_or_else(|| bad(PortError::Limit))?;

        for (node, proj_node) in group.nodes.iter().zip(&proj_group.nodes) {
            let resolved = base_world
                .verify_live_rule_node_candidate(
                    module_view,
                    node,
                    &proj_node.artifact_identity,
                    &metering_hash,
                    node_limits.artifact_bytes,
                    ctx,
                )
                .map_err(|err| match err {
                    crate::world::rule_plan_compile_candidate::PlanCandidateError::Control(c) => {
                        PaidRuleAdapterError::from(c)
                    }
                    _ => bad(PortError::Refused),
                })?;

            let wasm_len = resolved.artifact_bytes.len();
            let cols_len = node
                .inputs
                .len()
                .checked_mul(size_of::<ColumnWidth>())
                .ok_or_else(|| bad(PortError::Limit))?;
            let node_bytes = wasm_len
                .checked_add(cols_len)
                .ok_or_else(|| bad(PortError::Limit))?;
            total_bytes = total_bytes
                .checked_add(node_bytes)
                .ok_or_else(|| bad(PortError::Limit))?;
            let tpl_bytes = 1024usize
                .saturating_add(node.interface_version.len())
                .saturating_add(node.module_id.len().saturating_mul(2))
                .saturating_add(node.system_id.len().saturating_mul(2))
                .saturating_add(node.module_version.len());
            let node_fee = ctx
                .memory_budget()
                .reserve(node_bytes, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;
            let _tpl_fee = ctx
                .memory_budget()
                .reserve(tpl_bytes, MemoryClass::Ordinary)
                .map_err(ControlPageError::from)?;

            let mut input_columns = Vec::new();
            input_columns
                .try_reserve_exact(node.inputs.len())
                .map_err(|_| bad(PortError::Limit))?;
            for input_ref in &node.inputs {
                let width = match *input_ref {
                    RuleInputRefV1::Source(col) => {
                        let idx = usize::try_from(col).map_err(|_| bad(PortError::Limit))?;
                        if idx >= proj_group.source_ranges.len() {
                            return Err(bad(PortError::InvalidData));
                        }
                        ColumnWidth::Source(idx)
                    }
                    RuleInputRefV1::EarlierNode {
                        node: prod,
                        column: col,
                    } => {
                        let p_idx = usize::try_from(prod).map_err(|_| bad(PortError::Limit))?;
                        let c_idx = usize::try_from(col).map_err(|_| bad(PortError::Limit))?;
                        let max_val = proj_group
                            .nodes
                            .get(p_idx)
                            .and_then(|n| n.outputs.get(c_idx))
                            .map(|&(_, max)| max)
                            .ok_or_else(|| bad(PortError::InvalidData))?;
                        ColumnWidth::UpstreamMax(max_val)
                    }
                };
                input_columns.push(width);
            }

            let mut output_values_bytes = canonical_head_len(proj_node.outputs.len() as u64);
            for &(_, max_val) in &proj_node.outputs {
                output_values_bytes = output_values_bytes
                    .checked_add(canonical_head_len(max_val))
                    .ok_or_else(|| bad(PortError::Limit))?;
            }

            let eff_in = node.batch_limits.input_bytes.min(proj_node.input_per_call);
            let eff_req = node
                .batch_limits
                .request_bytes
                .min(proj_node.request_per_call);
            let eff_out = node
                .batch_limits
                .output_bytes
                .min(proj_node.output_per_call)
                .min(resolved.manifest.limits.max_output_bytes);
            let eff_batches = node.batch_limits.batches.min(proj_node.max_batches);
            let eff_gas = resolved
                .manifest
                .limits
                .max_gas
                .min(proj_node.fuel_per_call);
            let eff_rate = resolved
                .manifest
                .limits
                .max_call_rate
                .min(u32::try_from(proj_node.instance_call_limit).unwrap_or(u32::MAX));
            if eff_in == 0
                || eff_req == 0
                || eff_out == 0
                || eff_batches == 0
                || eff_gas == 0
                || eff_rate == 0
            {
                return Err(bad(PortError::Limit));
            }
            let module_limits = ModuleLimits {
                max_gas: eff_gas,
                max_output_bytes: eff_out,
                max_call_rate: eff_rate,
                ..resolved.manifest.limits.clone()
            };
            let effective_limits = RuleBatchLimitsV1 {
                rows: node.batch_limits.rows,
                input_bytes: eff_in,
                request_bytes: eff_req,
                output_bytes: eff_out,
                batches: eff_batches,
            };

            let wasm: Arc<[u8]> = Arc::from(resolved.artifact_bytes);
            let tpl_input = ModuleCallInput {
                ctx: ModuleContext {
                    v: node.interface_version.clone(),
                    module_id: node.module_id.clone(),
                    trace_id: dummy_trace.clone(),
                    time,
                    origin: ModuleCallOrigin {
                        kind: "system".into(),
                        id: node.system_id.clone(),
                    },
                    caller: ModuleCallCaller::System {
                        system_id: node.system_id.clone(),
                    },
                    limits: module_limits.clone(),
                    stage: Some("rule_plan_v1".into()),
                    world_config_hash: Some(world_config_hex.clone()),
                    manifest_hash: Some(rule_hash_hex_v1(&node.module_manifest_hash)),
                    journal_height: Some(initial_journal_height),
                    module_version: Some(node.module_version.clone()),
                    module_kind: Some("pure".into()),
                    module_role: Some("domain".into()),
                },
                event: None,
                action: Some(Vec::new()),
                state: None,
            };
            let tpl_request = ModuleCallRequest {
                module_id: node.module_id.clone(),
                wasm_hash: rule_hash_hex_v1(&node.wasm_hash),
                trace_id: dummy_trace.clone(),
                entrypoint: "call".into(),
                input: Vec::new(),
                limits: module_limits.clone(),
                wasm_bytes: wasm.clone(),
            };
            let tpl_output = ModuleOutput {
                new_state: None,
                effects: Vec::new(),
                emits: vec![ModuleEmit {
                    kind: "runtime.rule_result.v1".into(),
                    payload: emit_payload.clone(),
                }],
                tick_lifecycle: None,
                output_bytes: u64::MAX,
            };

            let zero_floor = ControlBudgetFloor {
                visits: 0,
                work_bytes: 0,
                ordinary_bytes: 0,
                nodes: 0,
                read_bytes: 0,
                write_bytes: 0,
                operations: 0,
            };
            let local_work = CanonicalCborWorkV1 {
                visits_remaining: cbor_work.visits_remaining,
                bytes_remaining: cbor_work.bytes_remaining,
                max_depth: cbor_work.max_depth,
                max_map_keys: cbor_work.max_map_keys,
                max_key_bytes: cbor_work.max_key_bytes,
            };
            let restricted_work = ctx
                .with_protected_budget(zero_floor, |r| r.restrict_cbor_structure(local_work))
                .map(|(w, _)| w)?;
            let fixed = {
                let allocator = CtxStreamAllocator {
                    ctx: RefCell::new(ctx),
                    first: RefCell::new(None),
                };
                let measured = {
                    let mut stream =
                        CanonicalCborStreamContextV1::new(&allocator, restricted_work, || false);
                    measure_wire_envelope(&tpl_input, &tpl_request, &tpl_output, &mut stream)
                };
                if let Some(ctrl_err) = allocator.first.borrow_mut().take() {
                    return Err(PaidRuleAdapterError::from(ctrl_err));
                }
                measured.map_err(bad)?
            };

            nodes_out.push(PreparedNodeMetadata {
                input_columns,
                output_values_bytes,
                fixed,
                effective_limits,
                module_limits,
                wasm,
                _fee: node_fee,
            });
        }
        groups_out.push(PreparedGroupMetadata {
            nodes: nodes_out,
            _fee: group_fee,
        });
    }

    ctx.charge_work(1 + (total_bytes as u64).div_ceil(64), total_bytes as u64)?;
    Ok((groups_out, outer_fee))
}

/// Callback environment linking a domain-independent source/sink + private
/// `TickFrame` journal/event router into [`PaidSerialPlanHost`].
pub(in crate::world) trait RulePlanFrameCallbacks {
    fn current_private_event_count(&self) -> usize;

    /// Re-verify Group `index` nodes against the live `ModuleReadView` (even
    /// when Group `index` freezes zero rows) and compute the current private
    /// candidate read point after Group `index - 1` and its `post_event` routes.
    fn enter_group_candidate(
        &mut self,
        index: usize,
        group: &RuleGroupV1,
        proj: &VerifiedGroupProjection,
    ) -> Result<RuleHashV1, PaidRuleAdapterError>;

    fn freeze_source(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError>;

    fn stage_sink(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError>;

    /// Route only `[orig_start..orig_end)` original events emitted by the just-staged
    /// group, returning the number of `post_event` subscriber deliveries executed.
    fn route_group_original_events(
        &mut self,
        orig_start: usize,
        orig_end: usize,
    ) -> Result<usize, PaidRuleAdapterError>;
}

struct SharedGroupState<F> {
    callbacks: F,
    in_callback: bool,
    active_group_index: Option<usize>,
    last_frozen_rows: usize,
    sidecar_error: Option<PaidRuleAdapterError>,
}

struct HostSourceAdapter<'s, F> {
    shared: &'s RefCell<SharedGroupState<F>>,
}

impl<F: RulePlanFrameCallbacks> SourcePort for HostSourceAdapter<'_, F> {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        let mut guard = self
            .shared
            .try_borrow_mut()
            .map_err(|_| PortError::Refused)?;
        if guard.in_callback {
            return Err(PortError::Refused);
        }
        guard.in_callback = true;
        let res = guard
            .callbacks
            .freeze_source(binding, source, max_rows, max_columns);
        guard.in_callback = false;
        let rows = res?;
        guard.last_frozen_rows = rows.row_count();
        Ok(rows)
    }
}

struct HostSinkAdapter<'s, F> {
    shared: &'s RefCell<SharedGroupState<F>>,
}

impl<F: RulePlanFrameCallbacks> SinkPort for HostSinkAdapter<'_, F> {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        let mut guard = self
            .shared
            .try_borrow_mut()
            .map_err(|_| PortError::Refused)?;
        if guard.in_callback {
            return Err(PortError::Refused);
        }
        guard.in_callback = true;
        let res = guard.callbacks.stage_sink(binding, sink, rows);
        guard.in_callback = false;
        res
    }
}

struct PendingGroupEvidence {
    group_id: String,
    candidate_read_point: RuleHashV1,
    orig_start: usize,
    max_original_events: u64,
}

struct PaidSerialPlanHost<'plan, 'shared, 'worker, F> {
    plan: &'plan VerifiedActiveRulePlan,
    precomputed: &'plan [PreparedGroupMetadata],
    initial_binding: ExecutionBinding,
    world_config_hash: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    stop: &'shared AtomicBool,
    shared: &'shared RefCell<SharedGroupState<F>>,
    source_adapter: HostSourceAdapter<'shared, F>,
    sink_adapter: HostSinkAdapter<'shared, F>,
    runner: PaidSerialRuleRunner<'worker>,
    current_nodes: Vec<WireNode<'plan>>,
    current_specs: Vec<ColumnSpec<'plan>>,
    current_sites: Vec<SerialCallSite<'plan>>,
    current_terminals: Vec<TerminalSpec<'plan>>,
    pending_group: Option<PendingGroupEvidence>,
    completed_groups: Vec<VerifiedGroupExecutionEvidence>,
}

impl<'plan, 'shared, 'worker, F: RulePlanFrameCallbacks>
    PaidSerialPlanHost<'plan, 'shared, 'worker, F>
{
    fn latch_sidecar(&self, err: PaidRuleAdapterError) -> PortError {
        let port = match err.kind {
            PaidRuleFailureKind::Logical(p) => p,
            PaidRuleFailureKind::CallRateExceeded => PortError::Limit,
            PaidRuleFailureKind::SandboxUnavailable => PortError::Unavailable,
            PaidRuleFailureKind::Control => PortError::Refused,
        };
        if let Ok(mut guard) = self.shared.try_borrow_mut()
            && guard.sidecar_error.is_none()
        {
            guard.sidecar_error = Some(err);
        }
        port
    }

    fn flush_pending_group(
        &mut self,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<(), PortError> {
        let Some(pending) = self.pending_group.take() else {
            return Ok(());
        };
        if self.stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled);
        }
        cancellation.check()?;
        let (frozen_rows, orig_end, routes, post_total) = {
            let mut guard = self
                .shared
                .try_borrow_mut()
                .map_err(|_| PortError::Refused)?;
            if guard.in_callback {
                return Err(PortError::Refused);
            }
            let frozen_rows = guard.last_frozen_rows;
            // Freeze `orig_end` before any `post_event` subscriber runs so
            // subscriber-emitted events are strictly excluded from routing.
            let orig_end = guard.callbacks.current_private_event_count();
            if orig_end < pending.orig_start {
                return Err(PortError::InvalidData);
            }
            if ((orig_end - pending.orig_start) as u64) > pending.max_original_events {
                return Err(PortError::Limit);
            }
            guard.in_callback = true;
            let routed = guard
                .callbacks
                .route_group_original_events(pending.orig_start, orig_end);
            guard.in_callback = false;
            let routes = match routed {
                Ok(count) => count,
                Err(err) => {
                    drop(guard);
                    return Err(self.latch_sidecar(err));
                }
            };
            let post_total = guard.callbacks.current_private_event_count();
            (frozen_rows, orig_end, routes, post_total)
        };
        if self.stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled);
        }
        cancellation.check()?;
        if self.completed_groups.len() >= self.plan.plan().groups.len() {
            return Err(PortError::Limit);
        }
        self.completed_groups.push(VerifiedGroupExecutionEvidence {
            group_id: pending.group_id,
            candidate_read_point: pending.candidate_read_point,
            frozen_rows,
            original_events_start: pending.orig_start,
            original_events_end: orig_end,
            post_event_routes: routes,
            post_group_private_events: post_total,
        });
        Ok(())
    }
}

impl<'id, 's, 'b, B, F> SerialPlanHost<TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>
    for PaidSerialPlanHost<'_, '_, '_, F>
where
    B: PaidControlBacking,
    F: RulePlanFrameCallbacks,
{
    fn enter<'a>(
        &'a mut self,
        index: usize,
        group: &'a RuleGroupV1,
        cancellation: &mut dyn CancellationPort,
    ) -> Result<
        (
            SerialGroupInputs<'a>,
            SerialStage<'a, TerminalBudget<'id, 's, 'b, B>, RetainedRuleRows>,
        ),
        PortError,
    > {
        if self.stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled);
        }
        cancellation.check()?;
        if index == 0 {
            if self.pending_group.is_some() || !self.completed_groups.is_empty() {
                return Err(PortError::Refused);
            }
        } else {
            if self.completed_groups.len().checked_add(1) != Some(index)
                || self.pending_group.is_none()
            {
                return Err(PortError::InvalidData);
            }
            self.flush_pending_group(cancellation)?;
        }

        let plan_group = self
            .plan
            .plan()
            .groups
            .get(index)
            .ok_or(PortError::InvalidData)?;
        if plan_group != group {
            return Err(PortError::InvalidData);
        }
        let schedule = self
            .plan
            .compiled()
            .schedules()
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let proj_group = self
            .plan
            .verified_groups()
            .get(index)
            .ok_or(PortError::InvalidData)?;
        let pre_group = self.precomputed.get(index).ok_or(PortError::InvalidData)?;

        let (read_point, orig_start) = {
            let mut guard = self
                .shared
                .try_borrow_mut()
                .map_err(|_| PortError::Refused)?;
            if guard.in_callback {
                return Err(PortError::Refused);
            }
            guard.active_group_index = Some(index);
            guard.last_frozen_rows = 0;
            guard.in_callback = true;
            let entered = guard
                .callbacks
                .enter_group_candidate(index, plan_group, proj_group);
            guard.in_callback = false;
            let verified_point = match entered {
                Ok(pt) => pt,
                Err(err) => {
                    drop(guard);
                    return Err(self.latch_sidecar(err));
                }
            };
            let pt = if index == 0 {
                if verified_point != self.initial_binding.candidate_read_point {
                    return Err(PortError::InvalidData);
                }
                self.initial_binding.candidate_read_point
            } else {
                verified_point
            };
            (pt, guard.callbacks.current_private_event_count())
        };

        let binding = ExecutionBinding {
            execution: self.initial_binding.execution,
            plan: self.initial_binding.plan,
            candidate_read_point: read_point,
        };

        self.current_nodes.clear();
        self.current_specs.clear();
        self.current_sites.clear();
        self.current_terminals.clear();

        let total_cols = proj_group
            .source_ranges
            .len()
            .checked_add(
                proj_group
                    .nodes
                    .iter()
                    .try_fold(0usize, |acc, n| acc.checked_add(n.outputs.len()))
                    .ok_or(PortError::Limit)?,
            )
            .ok_or(PortError::Limit)?;
        self.current_nodes
            .try_reserve_exact(plan_group.nodes.len())
            .map_err(|_| PortError::Limit)?;
        self.current_specs
            .try_reserve_exact(total_cols)
            .map_err(|_| PortError::Limit)?;
        self.current_sites
            .try_reserve_exact(plan_group.nodes.len())
            .map_err(|_| PortError::Limit)?;
        self.current_terminals
            .try_reserve_exact(plan_group.sinks.len())
            .map_err(|_| PortError::Limit)?;

        for (src_idx, &(min, max)) in proj_group.source_ranges.iter().enumerate() {
            let consumers = schedule.source(src_idx).ok_or(PortError::InvalidData)?;
            self.current_specs.push(ColumnSpec {
                consumers,
                min,
                max,
            });
        }

        let mut min_batches = u64::MAX;
        let mut total_positions = 0usize;
        for (node_idx, ((node, proj_node), pre_node)) in plan_group
            .nodes
            .iter()
            .zip(&proj_group.nodes)
            .zip(&pre_group.nodes)
            .enumerate()
        {
            min_batches = min_batches.min(pre_node.effective_limits.batches);
            total_positions = total_positions
                .checked_add(node.inputs.len())
                .ok_or(PortError::Limit)?;
            for (out_idx, &(min, max)) in proj_node.outputs.iter().enumerate() {
                let consumers = schedule
                    .output(node_idx, out_idx)
                    .ok_or(PortError::InvalidData)?;
                self.current_specs.push(ColumnSpec {
                    consumers,
                    min,
                    max,
                });
            }
            self.current_nodes.push(WireNode {
                node_id: &node.node_id,
                input_columns: &pre_node.input_columns,
                output_values_bytes: pre_node.output_values_bytes,
                fixed: pre_node.fixed,
                limits: &pre_node.effective_limits,
            });
            self.current_sites.push(SerialCallSite {
                binding,
                group_id: &plan_group.group_id,
                node,
                time: self.time,
                journal_height: self.initial_journal_height,
                world_config_hash: self.world_config_hash,
                wasm: pre_node.wasm.clone(),
                module_limits: &pre_node.module_limits,
                effective: &pre_node.effective_limits,
                outputs: &proj_node.outputs,
                bounds: self.plan.wire_bounds(),
            });
        }

        let mut total_sink_cols = 0usize;
        for (sink, proj_sink) in plan_group.sinks.iter().zip(&proj_group.sinks) {
            total_positions = total_positions
                .checked_add(sink.inputs.len())
                .ok_or(PortError::Limit)?;
            total_sink_cols = total_sink_cols
                .checked_add(proj_sink.columns.len())
                .ok_or(PortError::Limit)?;
            self.current_terminals.push(TerminalSpec {
                descriptor: &sink.adapter,
                columns: &proj_sink.columns,
            });
        }

        let max_rows = usize::try_from(plan_group.max_rows).map_err(|_| PortError::Limit)?;
        let max_nodes =
            usize::try_from(self.plan.host_limits().nodes).map_err(|_| PortError::Limit)?;
        let max_columns = self.plan.max_columns().max(total_cols);
        let max_positions = usize::try_from(self.plan.host_limits().edges)
            .unwrap_or(usize::MAX)
            .max(total_positions);

        let group_id_owned = try_alloc_string(&plan_group.group_id)?;
        self.pending_group = Some(PendingGroupEvidence {
            group_id: group_id_owned,
            candidate_read_point: read_point,
            orig_start,
            max_original_events: proj_group.original_events,
        });

        let inputs = SerialGroupInputs {
            nodes: &self.current_nodes,
            specs: &self.current_specs,
            preparation: GroupPreparationLimits {
                max_rows,
                columns: proj_group.source_ranges.len(),
                live_bytes: proj_group.live_bytes,
                planning_work: proj_group.other_work.max(1),
                max_batches: min_batches,
            },
            max_nodes,
            max_columns,
            max_positions,
            arena_bytes: proj_group.live_bytes,
        };
        let stage = SerialStage {
            binding,
            sites: &self.current_sites,
            source: &mut self.source_adapter,
            runner: &mut self.runner,
            terminals: &self.current_terminals,
            limits: TerminalGroupLimits {
                max_rows,
                max_terminals: plan_group.sinks.len(),
                max_columns: total_sink_cols,
                live_bytes: proj_group.live_bytes,
            },
            sink: &mut self.sink_adapter,
        };
        Ok((inputs, stage))
    }
}

struct AtomicCancel<'a> {
    stop: &'a AtomicBool,
    worker_stop: &'a AtomicBool,
}

impl CancellationPort for AtomicCancel<'_> {
    fn check(&mut self) -> Result<(), PortError> {
        if self.stop.load(Ordering::Acquire) || self.worker_stop.load(Ordering::Acquire) {
            return Err(PortError::Cancelled);
        }
        Ok(())
    }
}

/// Execute a complete multi-group governed [`VerifiedActiveRulePlan`] in canonical
/// serial order on `backing` while reserving `later_bounds` (`fifo + due + commit`)
/// on the logical ledger and `floor` (`held_ordinary`) on the continuing control page.
#[allow(clippy::too_many_arguments)]
pub(in crate::world) fn execute_serial_rule_plan_on_backing<R, W, C, F>(
    backing: &mut IndexedControlFloorBacking<'_, '_, '_, '_, R, W, C>,
    stop: &AtomicBool,
    plan: &VerifiedActiveRulePlan,
    precomputed: &[PreparedGroupMetadata],
    execution_id: RuleHashV1,
    initial_read_point: RuleHashV1,
    time: u64,
    initial_journal_height: u64,
    logical_limit: LogicalUsage,
    later_bounds: LaterBounds,
    worker: &RawCommandWorker<'_>,
    cbor_work: CanonicalCborWorkV1,
    callbacks: F,
) -> Result<
    (
        VerifiedRulePlanExecutionEvidence,
        LogicalBudgetArithmetic,
        OrdinaryReservation,
    ),
    PaidRuleAdapterError,
>
where
    R: MerkleNodeReader + ValueNodeReader,
    W: ValueNodeWriter,
    C: FnMut() -> bool,
    F: RulePlanFrameCallbacks,
{
    if stop.load(Ordering::Acquire) || worker.cancelled.load(Ordering::Acquire) {
        return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
    }

    let bad = |p: PortError| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(p));

    // Compute host scratch vector peak + evidence vector bytes + logical work/event
    // upper bounds BEFORE locking `floor` so 100% of `floor` survives intact.
    let mut max_nodes = 0usize;
    let mut max_cols = 0usize;
    let mut max_sinks = 0usize;
    let mut max_gid = 0usize;
    let mut work_upper = 0u64;
    let mut orig_events_upper = 0u64;
    for ((g, proj_g), pre_g) in plan
        .plan()
        .groups
        .iter()
        .zip(plan.verified_groups())
        .zip(precomputed)
    {
        let cols = proj_g
            .source_ranges
            .len()
            .checked_add(
                proj_g
                    .nodes
                    .iter()
                    .try_fold(0usize, |acc, n| acc.checked_add(n.outputs.len()))
                    .ok_or_else(|| bad(PortError::Limit))?,
            )
            .ok_or_else(|| bad(PortError::Limit))?;
        max_nodes = max_nodes.max(g.nodes.len());
        max_cols = max_cols.max(cols);
        max_sinks = max_sinks.max(g.sinks.len());
        max_gid = max_gid.max(g.group_id.len());

        let mut group_work = proj_g.other_work;
        for (proj_n, pre_n) in proj_g.nodes.iter().zip(&pre_g.nodes) {
            let node_work = pre_n
                .effective_limits
                .batches
                .checked_mul(proj_n.work_per_call)
                .ok_or_else(|| bad(PortError::Limit))?;
            group_work = group_work
                .checked_add(node_work)
                .ok_or_else(|| bad(PortError::Limit))?;
        }
        work_upper = work_upper
            .checked_add(group_work)
            .ok_or_else(|| bad(PortError::Limit))?;
        orig_events_upper = orig_events_upper
            .checked_add(proj_g.original_events)
            .ok_or_else(|| bad(PortError::Limit))?;
    }
    let max_host_scratch = max_nodes
        .checked_mul(size_of::<WireNode<'_>>() + size_of::<SerialCallSite<'_>>())
        .and_then(|n| n.checked_add(max_cols.checked_mul(size_of::<ColumnSpec<'_>>())?))
        .and_then(|n| n.checked_add(max_sinks.checked_mul(size_of::<TerminalSpec<'_>>())?))
        .and_then(|n| n.checked_add(max_gid))
        .ok_or_else(|| bad(PortError::Limit))?;

    let evidence_bytes = plan
        .plan()
        .groups
        .iter()
        .try_fold(0usize, |acc, g| {
            acc.checked_add(size_of::<VerifiedGroupExecutionEvidence>())
                .and_then(|n| n.checked_add(g.group_id.len()))
        })
        .and_then(|n| n.checked_add(size_of::<VerifiedRulePlanExecutionEvidence>()))
        .ok_or_else(|| bad(PortError::Limit))?;
    let phase_bytes = size_of::<LaterBounds>()
        .checked_add(4 * COUNTER_BYTES)
        .and_then(|n| n.checked_add(max_host_scratch))
        .ok_or_else(|| bad(PortError::Limit))?;
    backing.charge_work(
        9 * COUNTER_WORK + 1 + ((phase_bytes + evidence_bytes) as u64).div_ceil(64),
        (phase_bytes + evidence_bytes) as u64,
    )?;
    let _phase_scratch = backing.reserve_ordinary(phase_bytes)?;
    let evidence_fee = backing.reserve_ordinary(evidence_bytes)?;

    let mut ledger = LogicalBudgetArithmetic::new(logical_limit);
    for upper in [
        later_bounds.fifo,
        later_bounds.due,
        later_bounds.commit_preparation,
    ] {
        backing.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
        ledger
            .reserve(upper)
            .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;
    }
    let tail_outstanding = ledger.outstanding();

    let plan_work_events_upper = LogicalUsage {
        work: work_upper,
        original_events: orig_events_upper,
        ..LogicalUsage::default()
    };
    backing.charge_work(COUNTER_WORK, COUNTER_BYTES as u64)?;
    ledger
        .reserve(plan_work_events_upper)
        .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;

    let held_ordinary = backing.lock_ordinary_floor()?;
    let runner = PaidSerialRuleRunner::new(worker, cbor_work)?;
    let initial_binding = ExecutionBinding {
        execution: execution_id,
        plan: plan.plan_hash(),
        candidate_read_point: initial_read_point,
    };
    let shared = RefCell::new(SharedGroupState {
        callbacks,
        in_callback: false,
        active_group_index: None,
        last_frozen_rows: 0,
        sidecar_error: None,
    });

    let mut completed_groups = Vec::new();
    completed_groups
        .try_reserve_exact(plan.plan().groups.len())
        .map_err(|_| bad(PortError::Limit))?;
    let mut scope = PaidRuleBudgetScope::new_with_ledger(backing, ledger)?;
    let mut host = PaidSerialPlanHost {
        plan,
        precomputed,
        initial_binding,
        world_config_hash: plan.governing_manifest_hash(),
        time,
        initial_journal_height,
        stop,
        shared: &shared,
        source_adapter: HostSourceAdapter { shared: &shared },
        sink_adapter: HostSinkAdapter { shared: &shared },
        runner,
        current_nodes: Vec::new(),
        current_specs: Vec::new(),
        current_sites: Vec::new(),
        current_terminals: Vec::new(),
        pending_group: None,
        completed_groups,
    };

    let worker_cancelled = worker.cancelled;
    let stage_res = scope.with_terminal_budget(stop, |term_budget| {
        let mut cancel = AtomicCancel {
            stop,
            worker_stop: worker_cancelled,
        };
        plan.compiled()
            .stage_serial_plan(&initial_binding, &mut host, term_budget, &mut cancel)?;
        host.flush_pending_group(&mut cancel)?;
        cancel.check()
    });

    if let Err(budget_err) = stage_res {
        let sidecar = shared
            .try_borrow_mut()
            .ok()
            .and_then(|mut g| g.sidecar_error.take());
        if let Some(sidecar_err) = sidecar {
            host.runner.poison();
            return Err(sidecar_err);
        }
        return Err(host.runner.promote_budget_error(budget_err));
    }

    if stop.load(Ordering::Acquire) || worker_cancelled.load(Ordering::Acquire) {
        host.runner.poison();
        return Err(PaidRuleBudgetError::Logical(PortError::Cancelled).into());
    }

    let mut post_rules_ledger = scope.into_ledger();
    if host.completed_groups.len() != plan.plan().groups.len() || host.pending_group.is_some() {
        host.runner.poison();
        return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
    }

    let call_receipts = host.runner.into_receipts();
    let mut actual_work = 0u64;
    let mut actual_orig_events = 0u64;
    for ((g_ev, proj_g), raw_g) in host
        .completed_groups
        .iter()
        .zip(plan.verified_groups())
        .zip(&plan.plan().groups)
    {
        actual_work = actual_work
            .checked_add(proj_g.other_work)
            .ok_or_else(|| bad(PortError::Limit))?;
        let emitted = g_ev
            .original_events_end
            .checked_sub(g_ev.original_events_start)
            .ok_or_else(|| bad(PortError::InvalidData))? as u64;
        if emitted > proj_g.original_events {
            return Err(bad(PortError::Limit));
        }
        actual_orig_events = actual_orig_events
            .checked_add(emitted)
            .ok_or_else(|| bad(PortError::Limit))?;
        for r in &call_receipts {
            if r.group_id == raw_g.group_id
                && let Some(pos) = raw_g.nodes.iter().position(|n| n.node_id == r.node_id)
                && let Some(proj_n) = proj_g.nodes.get(pos)
            {
                actual_work = actual_work
                    .checked_add(proj_n.work_per_call)
                    .ok_or_else(|| bad(PortError::Limit))?;
            }
        }
    }
    backing.charge_work(COUNTER_WORK, 0)?;
    post_rules_ledger
        .settle(
            plan_work_events_upper,
            LogicalUsage {
                work: actual_work,
                original_events: actual_orig_events,
                ..LogicalUsage::default()
            },
        )
        .map_err(|e| PaidRuleAdapterError::from(PaidRuleBudgetError::Logical(e)))?;

    if post_rules_ledger.outstanding() != tail_outstanding {
        return Err(PaidRuleBudgetError::Logical(PortError::Refused).into());
    }
    backing.verify_floor_intact()?;

    let used = post_rules_ledger.used();
    let reserved_live_peak = post_rules_ledger.reserved_live_peak();
    let evidence = VerifiedRulePlanExecutionEvidence {
        execution_version: plan.execution_version(),
        activation_id: plan.activation_id(),
        governing_manifest_hash: plan.governing_manifest_hash(),
        metering_schedule_hash: plan.metering_schedule_hash(),
        plan_hash: plan.plan_hash(),
        execution_id,
        time,
        initial_journal_height,
        groups: host.completed_groups,
        call_receipts,
        used,
        reserved_live_peak,
        _evidence_fee: evidence_fee,
    };
    Ok((evidence, post_rules_ledger, held_ordinary))
}
