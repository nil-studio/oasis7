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
    CanonicalCborWorkV1, ModuleCallCaller, ModuleCallFailure, ModuleCallInput, ModuleCallOrigin,
    ModuleCallRequest, ModuleContext, ModuleEmit, ModuleLimits, ModuleOutput, ModuleSandbox,
    encode_canonical_cbor,
    rule_plan::{
        GOVERNED_EXECUTION_VERSION_SPECS_V1, RuleBatchLimitsV1, RuleDescriptorRefV1, RuleHashV1,
        RuleInputRefV1, RulePlanCarrierKindV1, rule_hash_hex_v1,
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
        rules::factory_wear_rule_adapter::{
            FactoryWearDomainAdapter, StagedFactoryWearPrologue,
            validate_factory_wear_plan_exclusivity,
        },
    },
};

const ORDINARY_EXEC_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.exec.v1";
const ORDINARY_READ_POINT_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.read_point.v1";

pub(in crate::world) fn manifest_has_governed_rule_plan_carrier(manifest: &Manifest) -> bool {
    let Some(obj) = manifest.content.as_object() else {
        return false;
    };
    GOVERNED_EXECUTION_VERSION_SPECS_V1.iter().any(|spec| {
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

fn manifest_matches_expected_hash(
    manifest: &Manifest,
    expected_hash: &RuleHashV1,
) -> Result<bool, WorldError> {
    let memory = MemoryBudget::new(16 * 1024 * 1024, 0).map_err(|_| {
        WorldError::GovernancePolicyInvalid {
            reason: "failed to allocate manifest hash verification budget".to_owned(),
        }
    })?;
    let mut io = ValueIoBudget {
        nodes_remaining: 0,
        read_bytes_remaining: 0,
        write_bytes_remaining: 0,
    };
    let mut ctx = ControlPageContext::new(
        &memory,
        &mut io,
        default_cutover_cbor_work(),
        2_000_000,
        || false,
    )
    .map_err(|_| WorldError::GovernancePolicyInvalid {
        reason: "failed to initialize manifest hash verification context".to_owned(),
    })?;
    matches_manifest(ManifestHashSource::World(manifest), expected_hash, &mut ctx).map_err(|_| {
        WorldError::GovernancePolicyInvalid {
            reason: "failed to hash world manifest for ActiveRuleBinding verification".to_owned(),
        }
    })
}

fn validate_binding_against_manifest(
    manifest: &Manifest,
    binding: &ActiveRuleBinding,
) -> Result<(), WorldError> {
    let has_carrier = manifest_has_governed_rule_plan_carrier(manifest);
    match binding {
        ActiveRuleBinding::NativeV0 {
            governing_manifest_hash,
            ..
        } => {
            if has_carrier || !manifest_matches_expected_hash(manifest, governing_manifest_hash)? {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: "NativeV0 ActiveRuleBinding does not match active world manifest"
                        .to_owned(),
                });
            }
            Ok(())
        }
        ActiveRuleBinding::GovernedPlan(plan) => {
            let has_spec_field = manifest
                .content
                .as_object()
                .is_some_and(|obj| obj.contains_key(plan.spec().manifest_field));
            if !has_carrier
                || !has_spec_field
                || !manifest_matches_expected_hash(manifest, &plan.governing_manifest_hash())?
            {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: "GovernedPlan ActiveRuleBinding does not match active world manifest"
                        .to_owned(),
                });
            }
            let group_idx =
                validate_factory_wear_plan_exclusivity(plan.plan(), |_| true).map_err(|err| {
                    WorldError::GovernancePolicyInvalid {
                        reason: format!("factory-wear RulePlan exclusivity rejected: {err:?}"),
                    }
                })?;
            if group_idx != 0 || plan.plan().groups.len() != 1 {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: "governed factory-wear cutover requires exclusive single-group plan"
                        .to_owned(),
                });
            }
            Ok(())
        }
    }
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

impl World {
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
    ) -> Result<(), WorldError> {
        let has_carrier = manifest_has_governed_rule_plan_carrier(&self.manifest);
        if !has_carrier {
            if let Some(binding) = self.active_rule_binding.as_deref() {
                validate_binding_against_manifest(&self.manifest, binding)?;
            }
            for event in self.process_factory_depreciation()? {
                self.route_event_to_modules(&event, sandbox)?;
            }
            return Ok(());
        }

        let binding_arc = self.active_rule_binding.clone().ok_or_else(|| {
            WorldError::GovernancePolicyInvalid {
                reason:
                    "governed RulePlan manifest requires verified ActiveRuleBinding (fail-closed)"
                        .to_owned(),
            }
        })?;
        validate_binding_against_manifest(&self.manifest, &binding_arc)?;
        let ActiveRuleBinding::GovernedPlan(plan) = binding_arc.as_ref() else {
            return Err(WorldError::GovernancePolicyInvalid {
                reason: "governed RulePlan manifest rejected NativeV0 ActiveRuleBinding".to_owned(),
            });
        };
        let staged = self.execute_governed_factory_wear_plan_on_world(plan, sandbox)?;
        let _ = staged.apply_to_world_candidate(self, Some(sandbox))?;
        Ok(())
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
            return Err(reject(
                "governed factory-wear effective batch limits exhausted",
            ));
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

        let time = self.state.time;
        let journal_limit = self.runtime_memory_limits.max_journal_events.max(1);
        let journal_height = self.journal.events.len().min(journal_limit) as u64;
        let world_config_hex = rule_hash_hex_v1(&plan.governing_manifest_hash());
        let dummy_trace = "0".repeat(64);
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
                world_config_hash: Some(world_config_hex),
                manifest_hash: Some(rule_hash_hex_v1(&node.module_manifest_hash)),
                journal_height: Some(journal_height),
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
                payload: serde_json::json!([1, dummy_trace, []]),
            }],
            tick_lifecycle: None,
            output_bytes: u64::MAX,
        };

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
