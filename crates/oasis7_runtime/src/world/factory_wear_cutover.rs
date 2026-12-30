//! Governed `ActiveRuleBinding` active-path cutover on ordinary/committed [`World`]
//! ticks for `factory-wear` v1 (`#9175`).
//!
//! Preserves `"v0"` (`NativeV0`) behavior untouched for all unactivated worlds and
//! historical `"v0"` replays while dispatching governed manifests carrying
//! `rule_plan_v1` through [`CompiledCandidate::stage_serial_group`] under identical
//! preparation, per-instance `max_call_rate`, cumulative [`LogicalBudgetArithmetic`],
//! and `original_events` bounds to `TickFrame` / Stage S1, failing closed without
//! silent `"v0"` fallback on any missing, mismatched, or non-exclusive binding or
//! guest failure.

use std::{cell::RefCell, sync::Arc};

use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    CanonicalCborWorkV1, ModuleCallFailure, ModuleSandbox, encode_canonical_cbor,
    rule_plan::{
        GOVERNED_EXECUTION_VERSION_SPECS_V1, RuleDescriptorRefV1, RuleHashV1, RuleInputRefV1,
        RulePlanCarrierKindV1, rule_hash_hex_v1,
    },
};
use oasis7_wasm_orchestrator::{
    BatchRange, CancellationPort, ColumnSpec, ColumnWidth, ExecutionBinding, FrozenRows,
    GroupPreparationLimits, LogicalBudgetArithmetic, LogicalBudgetPort, LogicalUsage, PortError,
    SerialCallSite, SerialGroupInputs, SerialNodeRunner, SerialStage, SinkPort, SourcePort,
    TerminalGroupLimits, TerminalSpec, WireNode, canonical_head_len, measure_wire_envelope,
};
use oasis7_world_state::control_page_cbor::ControlPageContext;
use sha2::{Digest, Sha256};

use crate::{
    Manifest, World, WorldError,
    world::{
        ActiveRuleBinding, VerifiedActiveRulePlan,
        paged_actions::commands::authorization::tick::{
            manifest_hash::ManifestHashSource, module_read_view::ModuleReadView,
        },
        rule_plan_candidate::matches_manifest,
        rule_plan_stage_dispatch::{
            KnownRuleGroupKind, OrdinaryRuleGroupTarget, PreparedRuleStagePlan,
            ResolvedRuleStagePlan, RuleStageId, StageLogicalLedger, StageRuleAuthority,
            execute_ordinary_rule_plan_group, resolve_binding_stage_authority,
        },
        rules::{
            factory_wear_rule_adapter::{FactoryWearDomainAdapter, StagedFactoryWearPrologue},
            transit_loss_rule_adapter::TransitLossDomainAdapter,
        },
    },
};

const ORDINARY_EXEC_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.exec.v1";
const ORDINARY_READ_POINT_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.read_point.v1";

pub(in crate::world) fn manifest_has_governed_rule_plan_carrier(manifest: &Manifest) -> bool {
    let Some(obj) = manifest.content.as_object() else {
        return false;
    };
    GOVERNED_EXECUTION_VERSION_SPECS_V1
        .iter()
        .chain(&[oasis7_wasm_abi::rule_plan::RULE_PLAN_V2_EXECUTION_SPEC])
        .any(|spec| {
            let RulePlanCarrierKindV1::ContentAddressedRefV1 = spec.carrier;
            obj.contains_key(spec.manifest_field)
        })
}

pub(in crate::world) fn default_cutover_cbor_work() -> CanonicalCborWorkV1 {
    CanonicalCborWorkV1 {
        visits_remaining: 64_000_000,
        bytes_remaining: 64 * 1024 * 1024,
        max_depth: 32,
        max_map_keys: 256,
        max_key_bytes: 256,
    }
}

fn validate_binding_against_manifest(
    manifest: &Manifest,
    binding: &ActiveRuleBinding,
) -> Result<(), WorldError> {
    let _ = resolve_binding_stage_authority(manifest, Some(binding))?;
    Ok(())
}

struct NeverCancel;
impl CancellationPort for NeverCancel {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

struct WorldCborAllocator<'a, 'ctx, C> {
    ctx: RefCell<&'a mut ControlPageContext<'ctx, C>>,
}

impl<C: FnMut() -> bool> CanonicalCborAllocator for WorldCborAllocator<'_, '_, C> {
    type Charge = MemoryReservation;

    fn reserve(&self, bytes: usize) -> Result<Self::Charge, CanonicalCborStreamError> {
        self.ctx
            .borrow_mut()
            .memory_budget()
            .reserve(bytes, MemoryClass::Ordinary)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("ordinary RulePlan CBOR"))
    }

    fn charge_work(&self, visits: u64, bytes: u64) -> Result<(), CanonicalCborStreamError> {
        self.ctx
            .borrow_mut()
            .charge_work(visits, bytes)
            .map_err(|_| CanonicalCborStreamError::ResourceLimited("ordinary RulePlan CBOR work"))
    }
}

struct WorldLogicalLedger {
    inner: LogicalBudgetArithmetic,
}

impl WorldLogicalLedger {
    fn new(limit: LogicalUsage) -> Self {
        Self {
            inner: LogicalBudgetArithmetic::new(limit),
        }
    }
}

impl LogicalBudgetPort for WorldLogicalLedger {
    type Reservation = LogicalUsage;

    fn reserve(&mut self, upper: LogicalUsage) -> Result<Self::Reservation, PortError> {
        self.inner.reserve(upper)?;
        Ok(upper)
    }

    fn settle(
        &mut self,
        reservation: Self::Reservation,
        actual: LogicalUsage,
    ) -> Result<(), PortError> {
        self.inner.settle(reservation, actual)
    }

    fn release(&mut self, reservation: Self::Reservation) {
        let _ = self.inner.settle(reservation, LogicalUsage::default());
    }
}

struct SharedWorldAdapter<'a, 'w>(&'a RefCell<FactoryWearDomainAdapter<'w>>);

impl SourcePort for SharedWorldAdapter<'_, '_> {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        self.0
            .try_borrow_mut()
            .map_err(|_| PortError::Refused)?
            .freeze(binding, source, max_rows, max_columns)
    }
}

impl SinkPort for SharedWorldAdapter<'_, '_> {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        self.0
            .try_borrow_mut()
            .map_err(|_| PortError::Refused)?
            .stage(binding, sink, rows)
    }
}

struct WorldSandboxNodeRunner<'sb, 'ctx, 'c, C> {
    sandbox: &'sb mut dyn ModuleSandbox,
    ctx: &'c mut ControlPageContext<'ctx, C>,
    max_instance_calls: u64,
    fuel_per_call: u64,
    calls_made: u64,
    call_failure: Option<(String, String, ModuleCallFailure)>,
}

impl<C: FnMut() -> bool> SerialNodeRunner<WorldLogicalLedger>
    for WorldSandboxNodeRunner<'_, '_, '_, C>
{
    fn run_node(
        &mut self,
        budget: &mut WorldLogicalLedger,
        site: &SerialCallSite<'_>,
        batch: BatchRange,
        inputs: &[&[u64]],
        cancellation: &mut dyn CancellationPort,
    ) -> Result<FrozenRows, PortError> {
        let next_calls = self.calls_made.checked_add(1).ok_or(PortError::Limit)?;
        if next_calls > self.max_instance_calls {
            return Err(PortError::Limit);
        }
        let upper = LogicalUsage {
            calls: 1,
            fuel: self.fuel_per_call,
            work: batch.rows.saturating_add(16),
            input_bytes: site.effective.input_bytes,
            request_bytes: site.effective.request_bytes,
            output_bytes: site.effective.output_bytes,
            live_bytes: site
                .effective
                .input_bytes
                .saturating_add(site.effective.output_bytes),
            original_events: 0,
        };
        let reservation = budget.reserve(upper)?;
        let result = (|| -> Result<(FrozenRows, LogicalUsage), PortError> {
            let prepared = {
                let alloc = WorldCborAllocator {
                    ctx: RefCell::new(self.ctx),
                };
                let mut stream =
                    CanonicalCborStreamContextV1::new(&alloc, default_cutover_cbor_work(), || {
                        false
                    });
                site.prepare(batch, inputs, &mut stream, cancellation)?
            };
            let req = prepared.request();
            let req_bytes = prepared.request_bytes();
            let in_bytes = req.input.len() as u64;
            let output = match self.sandbox.call(req) {
                Ok(out) => out,
                Err(failure) => {
                    self.call_failure =
                        Some((req.module_id.clone(), req.trace_id.clone(), failure));
                    return Err(PortError::Refused);
                }
            };
            let raw = encode_canonical_cbor(&output).map_err(|_| PortError::InvalidData)?;
            let out_bytes = raw.len() as u64;
            let rows = prepared.into_columns(&raw, cancellation)?;
            let actual = LogicalUsage {
                calls: 1,
                fuel: self.fuel_per_call,
                work: batch.rows.saturating_add(16),
                input_bytes: in_bytes,
                request_bytes: req_bytes,
                output_bytes: out_bytes,
                live_bytes: in_bytes.saturating_add(out_bytes),
                original_events: 0,
            };
            Ok((rows, actual))
        })();
        match result {
            Ok((rows, actual)) => {
                budget.settle(reservation, actual)?;
                self.calls_made = next_calls;
                Ok(rows)
            }
            Err(err) => {
                budget.release(reservation);
                Err(err)
            }
        }
    }
}

// A product validation intent proves the prefix ran but carries no settled
// RulePlan usage. A first budget is safe only when the prefix was native.
fn resumed_post_fifo_ledger(
    stages: ResolvedRuleStagePlan,
    limit: Option<LogicalUsage>,
) -> Result<Option<StageLogicalLedger>, WorldError> {
    if stages.authority_for(RuleStageId::PostFifoTransit) == StageRuleAuthority::Native {
        return Ok(None);
    }
    if stages.authority_for(RuleStageId::PreFifo) != StageRuleAuthority::Native {
        return Err(missing_tick_ledger());
    }
    Ok(Some(StageLogicalLedger::new(
        limit.ok_or_else(missing_tick_ledger)?,
    )))
}

fn missing_tick_ledger() -> WorldError {
    WorldError::GovernancePolicyInvalid {
        reason: "governed post-FIFO execution requires settled tick accounting".to_owned(),
    }
}

impl World {
    pub(super) fn resume_rule_tick_ledger(&self) -> Result<Option<StageLogicalLedger>, WorldError> {
        // Keep the native and v1 validation order unchanged. The post-FIFO
        // dispatch still resolves its authority after the economy callbacks.
        let binding = self.active_rule_binding.as_deref();
        let Some(ActiveRuleBinding::GovernedPlan(plan)) = binding else {
            return Ok(None);
        };
        if plan.spec().phase != oasis7_wasm_abi::rule_plan::RULE_PLAN_PHASE_MULTI_STAGE_V2 {
            return Ok(None);
        }
        let stages = resolve_binding_stage_authority(&self.manifest, binding)?;
        resumed_post_fifo_ledger(stages, Some(plan.host_usage()))
    }

    pub fn active_rule_binding(&self) -> Option<&ActiveRuleBinding> {
        self.active_rule_binding.as_deref()
    }

    pub fn clear_active_rule_binding(&mut self) {
        self.active_rule_binding = None;
    }

    pub fn set_active_rule_binding(
        &mut self,
        binding: ActiveRuleBinding,
    ) -> Result<(), WorldError> {
        validate_binding_against_manifest(&self.manifest, &binding)?;
        self.active_rule_binding = Some(Arc::new(binding));
        Ok(())
    }

    pub fn set_shared_active_rule_binding(
        &mut self,
        binding: Arc<ActiveRuleBinding>,
    ) -> Result<(), WorldError> {
        validate_binding_against_manifest(&self.manifest, &binding)?;
        self.active_rule_binding = Some(binding);
        Ok(())
    }

    pub(super) fn process_pre_fifo_factory_depreciation_without_modules(
        &mut self,
    ) -> Result<(), WorldError> {
        if manifest_has_governed_rule_plan_carrier(&self.manifest)
            || matches!(
                self.active_rule_binding.as_deref(),
                Some(ActiveRuleBinding::GovernedPlan(_))
            )
        {
            return Err(WorldError::GovernancePolicyInvalid {
                reason:
                    "governed RulePlan manifest cannot execute without module sandbox (fail-closed)"
                        .to_owned(),
            });
        }
        if let Some(binding) = self.active_rule_binding.as_deref() {
            validate_binding_against_manifest(&self.manifest, binding)?;
        }
        let _ = self.process_factory_depreciation()?;
        Ok(())
    }

    pub(super) fn process_pre_fifo_factory_depreciation_with_modules(
        &mut self,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<(Option<StageLogicalLedger>, bool), WorldError> {
        let stage_plan =
            resolve_binding_stage_authority(&self.manifest, self.active_rule_binding.as_deref())?;
        let post_native =
            stage_plan.authority_for(RuleStageId::PostFifoTransit) == StageRuleAuthority::Native;
        match stage_plan.authority_for(RuleStageId::PreFifo) {
            StageRuleAuthority::Native => {
                for event in self.process_factory_depreciation()? {
                    self.route_event_to_modules(&event, sandbox)?;
                }
                let ledger = match self.active_rule_binding.as_deref() {
                    Some(ActiveRuleBinding::GovernedPlan(plan)) => {
                        Some(StageLogicalLedger::new(plan.host_usage()))
                    }
                    _ => None,
                };
                Ok((ledger, post_native))
            }
            StageRuleAuthority::GovernedGroup {
                group_index,
                rule_kind: KnownRuleGroupKind::FactoryWearV1,
            } => {
                let binding_arc = self.active_rule_binding.clone().ok_or_else(|| {
                    WorldError::GovernancePolicyInvalid {
                        reason:
                            "governed RulePlan manifest requires verified ActiveRuleBinding (fail-closed)"
                                .to_owned(),
                    }
                })?;
                let ActiveRuleBinding::GovernedPlan(plan) = binding_arc.as_ref() else {
                    return Err(WorldError::GovernancePolicyInvalid {
                        reason: "governed RulePlan manifest rejected NativeV0 ActiveRuleBinding"
                            .to_owned(),
                    });
                };
                if plan.spec().phase == oasis7_wasm_abi::rule_plan::RULE_PLAN_PHASE_MULTI_STAGE_V2 {
                    let prepared = PreparedRuleStagePlan::new(plan)?;
                    let mut ledger = StageLogicalLedger::new(plan.host_usage());
                    let (_, adapter) = execute_ordinary_rule_plan_group(
                        self,
                        &prepared,
                        OrdinaryRuleGroupTarget {
                            stage: RuleStageId::PreFifo,
                            group_index,
                            read_point_cardinality: self.state.factories.len() as u64,
                        },
                        || FactoryWearDomainAdapter::new(self, self.state.time),
                        &mut ledger,
                        sandbox,
                        |a| Ok(a.staged_event_bodies().len() as u64),
                    )?;
                    let staged = adapter.into_staged().map_err(|e| {
                        WorldError::DistributedValidationFailed {
                            reason: format!("factory-wear v2 staging finalize rejected: {e:?}"),
                        }
                    })?;
                    let _ = staged.apply_to_world_candidate(self, Some(sandbox))?;
                    Ok((Some(ledger), post_native))
                } else {
                    let staged = self.execute_governed_factory_wear_plan_on_world(plan, sandbox)?;
                    let _ = staged.apply_to_world_candidate(self, Some(sandbox))?;
                    Ok((None, post_native))
                }
            }
            StageRuleAuthority::GovernedGroup { .. } => Err(WorldError::GovernancePolicyInvalid {
                reason: "unexpected rule kind assigned to PreFifo stage (fail-closed)".to_owned(),
            }),
        }
    }

    pub(super) fn process_post_fifo_material_transits_with_optional_modules(
        &mut self,
        sandbox: &mut Option<&mut dyn ModuleSandbox>,
        tick_ledger: Option<&mut StageLogicalLedger>,
        pre_fifo_post_native: bool,
    ) -> Result<(), WorldError> {
        let authority = if pre_fifo_post_native {
            StageRuleAuthority::Native
        } else {
            resolve_binding_stage_authority(&self.manifest, self.active_rule_binding.as_deref())?
                .authority_for(RuleStageId::PostFifoTransit)
        };
        match authority {
            StageRuleAuthority::Native => {
                let transit_events = self.process_due_material_transits()?;
                self.route_events_to_optional_sandbox(transit_events, sandbox)?;
                Ok(())
            }
            StageRuleAuthority::GovernedGroup {
                group_index,
                rule_kind: KnownRuleGroupKind::TransitLossV1,
            } => {
                let sb: &mut dyn ModuleSandbox = match sandbox.as_mut() {
                    Some(sb) => *sb,
                    None => {
                        return Err(WorldError::GovernancePolicyInvalid {
                            reason:
                                "governed PostFifoTransit RulePlan cannot execute without module sandbox (fail-closed)"
                                    .to_owned(),
                        });
                    }
                };
                let binding_arc = self.active_rule_binding.clone().ok_or_else(|| {
                    WorldError::GovernancePolicyInvalid {
                        reason:
                            "governed RulePlan manifest requires verified ActiveRuleBinding (fail-closed)"
                                .to_owned(),
                    }
                })?;
                let ActiveRuleBinding::GovernedPlan(plan) = binding_arc.as_ref() else {
                    return Err(WorldError::GovernancePolicyInvalid {
                        reason: "governed RulePlan manifest rejected NativeV0 ActiveRuleBinding"
                            .to_owned(),
                    });
                };
                let ledger = tick_ledger.ok_or_else(missing_tick_ledger)?;
                let prepared = PreparedRuleStagePlan::new(plan)?;
                let now = self.state.time;
                let due_jobs_for_wear = self.collect_due_material_transits_for_wear(now);
                let due_count = self
                    .state
                    .pending_material_transits
                    .values()
                    .filter(|job| job.ready_at <= now)
                    .count() as u64;
                let (_, adapter) = execute_ordinary_rule_plan_group(
                    self,
                    &prepared,
                    OrdinaryRuleGroupTarget {
                        stage: RuleStageId::PostFifoTransit,
                        group_index,
                        read_point_cardinality: due_count,
                    },
                    || TransitLossDomainAdapter::new(self, now),
                    ledger,
                    sb,
                    |a| Ok(a.staged_event_bodies().len() as u64),
                )?;
                let staged =
                    adapter
                        .into_staged()
                        .map_err(|e| WorldError::DistributedValidationFailed {
                            reason: format!("transit-loss v1 staging finalize rejected: {e:?}"),
                        })?;
                let mut transit_events = staged.apply_to_world_candidate(self, None)?;
                if let Some(wear_event) =
                    self.apply_mounted_drone_wear_for_settled_transits(now, &due_jobs_for_wear)?
                {
                    transit_events.push(wear_event);
                }
                for event in &transit_events {
                    let _ = self.route_event_to_modules(event, sb)?;
                }
                Ok(())
            }
            StageRuleAuthority::GovernedGroup { .. } => Err(WorldError::GovernancePolicyInvalid {
                reason: "unexpected rule kind assigned to PostFifoTransit stage (fail-closed)"
                    .to_owned(),
            }),
        }
    }

    fn execute_governed_factory_wear_plan_on_world(
        &self,
        plan: &VerifiedActiveRulePlan,
        sandbox: &mut dyn ModuleSandbox,
    ) -> Result<StagedFactoryWearPrologue, WorldError> {
        let reject = |reason: &str| WorldError::DistributedValidationFailed {
            reason: reason.to_owned(),
        };
        let group = plan
            .plan()
            .groups
            .first()
            .filter(|g| g.nodes.len() == 1 && g.sinks.len() == 1)
            .ok_or_else(|| reject("governed factory-wear group requires 1 node and 1 sink"))?;
        let schedule = plan
            .compiled()
            .schedules()
            .first()
            .ok_or_else(|| reject("governed factory-wear compiled schedule missing"))?;
        let proj_group = plan
            .verified_groups()
            .first()
            .filter(|g| g.nodes.len() == 1 && g.sinks.len() == 1)
            .ok_or_else(|| reject("governed factory-wear verified projection mismatch"))?;
        let node = &group.nodes[0];
        let proj_node = &proj_group.nodes[0];

        let memory = MemoryBudget::new(64 * 1024 * 1024, 0)
            .map_err(|_| reject("governed factory-wear host memory budget init failed"))?;
        let mut io = ValueIoBudget {
            nodes_remaining: 0,
            read_bytes_remaining: 0,
            write_bytes_remaining: 0,
        };
        let mut ctx = ControlPageContext::new(
            &memory,
            &mut io,
            default_cutover_cbor_work(),
            8_000_000,
            || false,
        )
        .map_err(|_| reject("governed factory-wear control context init failed"))?;

        if !matches_manifest(
            ManifestHashSource::World(&self.manifest),
            &plan.governing_manifest_hash(),
            &mut ctx,
        )
        .map_err(|_| reject("governed factory-wear manifest verification failed"))?
        {
            return Err(reject("governed factory-wear manifest hash mismatch"));
        }

        let resolved = self
            .verify_live_rule_node_candidate(
                ModuleReadView::base(self),
                node,
                &proj_node.artifact_identity,
                &plan.metering_schedule_hash(),
                plan.node_limits().artifact_bytes,
                &mut ctx,
            )
            .map_err(|err| {
                reject(&format!(
                    "live factory-wear node verification failed: {err:?}"
                ))
            })?;

        let time = self.state.time;
        let journal_limit = self.runtime_memory_limits.max_journal_events.max(1);
        let journal_height = self.journal.events.len().min(journal_limit) as u64;
        let world_config_hex = rule_hash_hex_v1(&plan.governing_manifest_hash());
        let dummy_trace = "0".repeat(64);
        let crate::world::rule_plan_candidate::PreparedRuleNodeCallTemplates {
            module_limits,
            effective_limits,
            eff_batches,
            eff_gas,
            eff_rate,
            wasm,
            tpl_input,
            tpl_request,
            tpl_output,
        } = crate::world::rule_plan_candidate::prepare_effective_rule_node_call_templates(
            node,
            proj_node,
            &resolved,
            time,
            journal_height,
            &world_config_hex,
            &dummy_trace,
            serde_json::json!([1, dummy_trace, []]),
        )
        .ok_or_else(|| reject("governed factory-wear effective batch limits exhausted"))?;

        let mut input_columns = Vec::with_capacity(node.inputs.len());
        for input_ref in &node.inputs {
            let RuleInputRefV1::Source(col) = *input_ref else {
                return Err(reject("governed factory-wear node expects source inputs"));
            };
            let idx = usize::try_from(col).map_err(|_| reject("source column index overflow"))?;
            if idx >= proj_group.source_ranges.len() {
                return Err(reject("source column index out of bounds"));
            }
            input_columns.push(ColumnWidth::Source(idx));
        }
        let mut output_values_bytes = canonical_head_len(proj_node.outputs.len() as u64);
        for &(_, max_val) in &proj_node.outputs {
            output_values_bytes = output_values_bytes
                .checked_add(canonical_head_len(max_val))
                .ok_or_else(|| reject("output values byte bound overflow"))?;
        }

        let fixed = {
            let alloc = WorldCborAllocator {
                ctx: RefCell::new(&mut ctx),
            };
            let mut stream =
                CanonicalCborStreamContextV1::new(&alloc, default_cutover_cbor_work(), || false);
            measure_wire_envelope(&tpl_input, &tpl_request, &tpl_output, &mut stream)
                .map_err(|e| reject(&format!("factory-wear wire envelope measure failed: {e:?}")))?
        };

        let mut exec_h = Sha256::new();
        exec_h.update(ORDINARY_EXEC_DOMAIN);
        exec_h.update((self.chain_resource_manifest.world_id.len() as u64).to_be_bytes());
        exec_h.update(self.chain_resource_manifest.world_id.as_bytes());
        exec_h.update(plan.activation_id());
        exec_h.update(plan.plan_hash());
        exec_h.update(time.to_be_bytes());
        exec_h.update(journal_height.to_be_bytes());
        let execution_id: RuleHashV1 = exec_h.finalize().into();

        let mut rp_h = Sha256::new();
        rp_h.update(ORDINARY_READ_POINT_DOMAIN);
        rp_h.update(plan.governing_manifest_hash());
        rp_h.update(time.to_be_bytes());
        rp_h.update((self.state.factories.len() as u64).to_be_bytes());
        let read_point: RuleHashV1 = rp_h.finalize().into();

        let binding = ExecutionBinding {
            execution: execution_id,
            plan: plan.plan_hash(),
            candidate_read_point: read_point,
        };

        let total_cols = proj_group.source_ranges.len() + proj_node.outputs.len();
        let mut specs = Vec::with_capacity(total_cols);
        for (src_idx, &(min, max)) in proj_group.source_ranges.iter().enumerate() {
            let consumers = schedule
                .source(src_idx)
                .ok_or_else(|| reject("missing source consumer schedule"))?;
            specs.push(ColumnSpec {
                consumers,
                min,
                max,
            });
        }
        for (out_idx, &(min, max)) in proj_node.outputs.iter().enumerate() {
            let consumers = schedule
                .output(0, out_idx)
                .ok_or_else(|| reject("missing node output consumer schedule"))?;
            specs.push(ColumnSpec {
                consumers,
                min,
                max,
            });
        }

        let wire_nodes = [WireNode {
            node_id: &node.node_id,
            limits: &effective_limits,
            fixed,
            input_columns: &input_columns,
            output_values_bytes,
        }];
        let sites = [SerialCallSite {
            binding,
            group_id: &group.group_id,
            node,
            time,
            journal_height,
            world_config_hash: plan.governing_manifest_hash(),
            wasm,
            module_limits: &module_limits,
            effective: &effective_limits,
            outputs: &proj_node.outputs,
            bounds: plan.wire_bounds(),
        }];
        let terminals = [TerminalSpec {
            descriptor: &group.sinks[0].adapter,
            columns: &proj_group.sinks[0].columns,
        }];

        let max_rows = usize::try_from(group.max_rows).map_err(|_| reject("max_rows overflow"))?;
        let max_nodes =
            usize::try_from(plan.host_limits().nodes).map_err(|_| reject("max_nodes overflow"))?;
        let max_columns = plan.max_columns().max(total_cols);
        let total_positions = node.inputs.len() + group.sinks[0].inputs.len();
        let max_positions = usize::try_from(plan.host_limits().edges)
            .unwrap_or(usize::MAX)
            .max(total_positions);

        let inputs = SerialGroupInputs {
            nodes: &wire_nodes,
            specs: &specs,
            preparation: GroupPreparationLimits {
                max_rows,
                columns: proj_group.source_ranges.len(),
                live_bytes: proj_group.live_bytes,
                planning_work: proj_group.other_work.max(1),
                max_batches: eff_batches,
            },
            max_nodes,
            max_columns,
            max_positions,
            arena_bytes: proj_group.live_bytes,
        };
        let term_limits = TerminalGroupLimits {
            max_rows,
            max_terminals: 1,
            max_columns: proj_group.sinks[0].columns.len(),
            live_bytes: proj_group.live_bytes,
        };

        let shared_adapter = RefCell::new(FactoryWearDomainAdapter::new(self, time));
        let mut src_port = SharedWorldAdapter(&shared_adapter);
        let mut sink_port = SharedWorldAdapter(&shared_adapter);
        let mut ledger = WorldLogicalLedger::new(plan.host_usage());
        let mut runner = WorldSandboxNodeRunner {
            sandbox,
            ctx: &mut ctx,
            max_instance_calls: u64::from(eff_rate),
            fuel_per_call: eff_gas,
            calls_made: 0,
            call_failure: None,
        };
        let mut cancel = NeverCancel;

        let stage_res = plan.compiled().stage_serial_group(
            0,
            inputs,
            SerialStage {
                binding,
                sites: &sites,
                source: &mut src_port,
                runner: &mut runner,
                terminals: &terminals,
                limits: term_limits,
                sink: &mut sink_port,
            },
            &mut ledger,
            &mut cancel,
        );
        if let Err(err) = stage_res {
            if let Some((module_id, trace_id, failure)) = runner.call_failure.take() {
                return Err(WorldError::ModuleCallFailed {
                    module_id,
                    trace_id,
                    code: failure.code,
                    detail: failure.detail,
                });
            }
            return Err(reject(&format!(
                "factory-wear serial group execution failed: {err:?}"
            )));
        }

        let staged = shared_adapter
            .into_inner()
            .into_staged()
            .map_err(|e| reject(&format!("factory-wear staging finalize rejected: {e:?}")))?;
        let emitted = staged.staged_event_bodies().len() as u64;
        if emitted > proj_group.original_events {
            return Err(reject("factory-wear original_events group bound exceeded"));
        }
        let ev_usage = LogicalUsage {
            original_events: emitted,
            ..LogicalUsage::default()
        };
        let ev_res = ledger.reserve(ev_usage).map_err(|e| {
            reject(&format!(
                "factory-wear original_events budget exceeded: {e:?}"
            ))
        })?;
        ledger.settle(ev_res, ev_usage).map_err(|e| {
            reject(&format!(
                "factory-wear original_events settle failed: {e:?}"
            ))
        })?;
        Ok(staged)
    }
}

#[cfg(test)]
#[path = "rule_plan_v2_cutover_tests.rs"]
mod v2_cutover_tests;
