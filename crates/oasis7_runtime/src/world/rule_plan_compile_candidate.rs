//! Read-only adapter joining the existing compiler and Runtime node checks.
//! Inputs must be resolved independently by an authoritative caller. This
//! candidate is not a governance receipt and does not activate a plan.
use super::{
    World,
    rule_plan_activation_history::{Cut, History, HistoryError},
    rule_plan_candidate::{
        CandidateNodeBinding, CandidateNodeSummary, CandidatePlanLimits, NodeManifestError,
    },
};
use crate::modules::ModuleRegistry;
use oasis7_wasm_abi::rule_plan::{
    RuleHashV1, RulePlanLimitsV1, RuleWireBoundsV1, rule_hash_hex_v1, rule_plan_hash_v1,
};
use oasis7_wasm_orchestrator::{
    CompileContracts, CompileError, CompiledCandidate, LogicalUsage, compile_candidate,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};

pub(super) struct PlanIdentityInput<'a> {
    pub(super) execution_version: &'a str,
    pub(super) governing_manifest_hash: RuleHashV1,
    pub(super) activation_id: RuleHashV1,
    pub(super) expected_plan_hash: RuleHashV1,
}

pub(super) struct PlanCompileInput<'a> {
    pub(super) wire_bounds: RuleWireBoundsV1,
    pub(super) host_limits: &'a RulePlanLimitsV1,
    pub(super) host_usage: LogicalUsage,
    pub(super) contracts: CompileContracts<'a>,
    pub(super) bindings: &'a [CandidateNodeBinding<'a>],
    pub(super) node_limits: CandidatePlanLimits,
    pub(super) identity: PlanIdentityInput<'a>,
    pub(super) target: Cut<'a>,
    pub(super) history: History<'a>,
    pub(super) max_transitions: usize,
}

#[derive(Debug)]
pub(super) enum PlanCandidateError {
    Compile(CompileError),
    Nodes(NodeManifestError),
    PlanIdentity,
    WorldManifestMismatch,
    ModuleResourceLimit,
    ActivationHistory,
    Control(ControlPageError),
}

impl From<ControlPageError> for PlanCandidateError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

#[derive(Debug)]
pub(super) struct RuntimeCompiledRuleCandidate {
    pub(super) compiled: CompiledCandidate,
    pub(super) nodes: CandidateNodeSummary,
    pub(super) plan_hash: RuleHashV1,
}

impl World {
    /// Compile a bounded candidate against resolved contracts, compare the
    /// canonical identity and re-check every node against this immutable
    /// World view. No cache entry, invocation, event or activation is created.
    /// The continuing context pays for history selection and guards entry,
    /// failure and final cancellation. World reads, compiler scratch and
    /// artifact work still need separate admission before Stage S1 wiring.
    pub(super) fn compile_rule_plan_candidate<C: FnMut() -> bool>(
        &self,
        bytes: &[u8],
        input: PlanCompileInput<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuntimeCompiledRuleCandidate, PlanCandidateError> {
        ctx.contribute(|ctx| self.compile_rule_plan_inner(bytes, input, ctx))
    }

    fn compile_rule_plan_inner<C: FnMut() -> bool>(
        &self,
        bytes: &[u8],
        input: PlanCompileInput<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuntimeCompiledRuleCandidate, PlanCandidateError> {
        // The ordinary World view must be the view named by the candidate.
        // This is a consistency check only; it does not prove activation.
        let world_manifest_hash = self
            .current_manifest_hash()
            .map_err(|_| PlanCandidateError::WorldManifestMismatch)?;
        if world_manifest_hash != rule_hash_hex_v1(&input.identity.governing_manifest_hash) {
            return Err(PlanCandidateError::WorldManifestMismatch);
        }
        let selected = input
            .history
            .select_paid(input.target, input.max_transitions, ctx)
            .map_err(|error| match error {
                HistoryError::Invalid => PlanCandidateError::ActivationHistory,
                HistoryError::Control(error) => PlanCandidateError::Control(error),
            })?;
        if selected.activation != input.identity.activation_id
            || selected.manifest != input.identity.governing_manifest_hash
            || selected.version != input.identity.execution_version
        {
            return Err(PlanCandidateError::PlanIdentity);
        }
        let resources = input.contracts.resources;
        let compiled = compile_candidate(
            bytes,
            input.wire_bounds,
            input.host_limits,
            input.host_usage,
            input.contracts,
        )
        .map_err(PlanCandidateError::Compile)?;
        let plan_hash = rule_plan_hash_v1(
            input.identity.execution_version,
            input.identity.governing_manifest_hash,
            input.identity.activation_id,
            compiled.plan(),
            input.wire_bounds,
        )
        .map_err(|_| PlanCandidateError::PlanIdentity)?;
        if plan_hash != input.identity.expected_plan_hash {
            return Err(PlanCandidateError::PlanIdentity);
        }
        if input.bindings.len() > input.node_limits.nodes {
            return Err(PlanCandidateError::Nodes(NodeManifestError::PlanLimit));
        }
        if input
            .bindings
            .iter()
            .any(|binding| *binding.metering_schedule_hash != selected.metering)
        {
            return Err(PlanCandidateError::ActivationHistory);
        }
        let nodes = self
            .check_rule_plan_node_candidates(compiled.plan(), input.bindings, input.node_limits)
            .map_err(PlanCandidateError::Nodes)?;
        // The compiler checked the resource table's exact plan shape and
        // cumulative call counts. Reconcile its declared per-module limits
        // with the same immutable registry checked by the node resolver.
        for (group, resource_group) in compiled.plan().groups.iter().zip(resources) {
            for (node, resource) in group.nodes.iter().zip(resource_group.nodes) {
                let key = ModuleRegistry::record_key(&node.module_id, &node.module_version);
                let manifest = &self
                    .module_registry
                    .records
                    .get(&key)
                    .ok_or(PlanCandidateError::Nodes(NodeManifestError::MissingManifest))?
                    .manifest;
                if resource.fuel_per_call > manifest.limits.max_gas
                    || resource.output_per_call > manifest.limits.max_output_bytes
                    || resource.instance_call_limit > u64::from(manifest.limits.max_call_rate)
                {
                    return Err(PlanCandidateError::ModuleResourceLimit);
                }
            }
        }
        Ok(RuntimeCompiledRuleCandidate {
            compiled,
            nodes,
            plan_hash,
        })
    }
}
