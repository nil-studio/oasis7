//! Authoritative Runtime capability binding for governed rule plans (#9171, #9415).
//!
//! Mints a non-forgeable [`VerifiedActiveRulePlan`] (or [`ActiveRuleBinding::NativeV0`])
//! only after joining:
//! 1. Cryptographically verified governed `VersionActivationV1` transitions
//!    ([`activation_evidence::inspect_governed_transition`]),
//! 2. Inclusive canonical history cut selection ([`History::select_paid`]), and
//! 3. Paid compilation, immutable module/artifact/modsig verification, active
//!    registry & freeze validation, and per-module resource ceiling checks
//!    against this immutable target [`World`].
//!
//! No guest invocation, Stage S1 cutover, or production activation occurs here.

use super::{
    World,
    activation_evidence::{
        EXECUTION_VERSION_NATIVE_V0, Evidence, GovernedCandidate, GovernedTransition,
        Limits as EvidenceLimits,
        core::{Hash32, Scope as ActivationScope},
        ensure_no_governed_plan_carrier, inspect_governed_transition,
    },
    effect_event_stage::StageError,
    governance::FinalityAdmission,
    paged_actions::{
        PagedActionError,
        commands::authorization::tick::{
            manifest_hash::{ManifestHashOutcome, ManifestHashSource, hash_manifest},
            module_read_view::{ModuleReadView, paid_module_record_key},
        },
    },
    rule_plan_activation_history::{
        Cut, History, HistoryError, Scope as HistoryScope, Selection, Transition,
    },
    rule_plan_candidate::{
        CandidateNodeBinding, CandidatePlanLimits, NodeManifestError, matches_manifest,
        read_manifest,
    },
    rule_plan_compile_candidate::PlanCandidateError,
};
use oasis7_proto::memory_budget::{MemoryClass, MemoryLimitExceeded, ReservedValue};
use oasis7_wasm_abi::rule_plan::{
    ExecutionVersionSpecV1, RuleDescriptorRefV1, RuleHashV1, RulePlanLimitsV1, RulePlanV1,
    RuleWireBoundsV1, rule_plan_hash_v1,
};
use oasis7_wasm_orchestrator::{
    CompileContracts, CompileError, CompiledCandidate, LogicalUsage, PortError, SettlementLimits,
    compile_candidate, compile_reserved_borrowed_candidate,
};
use oasis7_world_state::control_page_cbor::{ControlPageContext, ControlPageError};
use std::io::Write;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernedRuleScope<'a> {
    pub world_id: &'a str,
    pub branch_id: &'a str,
    pub profile_id: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernedRuleCut<'a> {
    pub scope: GovernedRuleScope<'a>,
    pub height: u64,
    pub block_hash: RuleHashV1,
}

impl<'a> GovernedRuleCut<'a> {
    fn to_history_cut(self) -> Cut<'a> {
        Cut {
            scope: HistoryScope {
                world: self.scope.world_id,
                branch: self.scope.branch_id,
                profile: self.scope.profile_id,
            },
            height: self.height,
            block: self.block_hash,
        }
    }
}

#[derive(Clone, Copy)]
pub struct GovernedActivationInput<'a> {
    pub inclusion_height: u64,
    pub inclusion_block_hash: RuleHashV1,
    pub core_bytes: &'a [u8],
    pub activation_id: RuleHashV1,
    pub before: &'a World,
    pub governance_receipt: &'a [u8],
    pub after: &'a World,
    pub plan_bytes: Option<&'a [u8]>,
}

#[derive(Clone, Copy)]
pub enum GovernedAnchorOrigin<'a> {
    GenesisNativeV0 {
        activation_id: RuleHashV1,
        governing_manifest_hash: RuleHashV1,
        metering_schedule_hash: RuleHashV1,
    },
    GovernedActivation(GovernedActivationInput<'a>),
}

#[derive(Clone, Copy, Debug)]
pub struct GovernedActivationLimits {
    pub core_bytes: usize,
    pub receipt_bytes: usize,
    pub total_manifest_bytes: u64,
    pub total_wasm_bytes: usize,
    pub wire_bounds: RuleWireBoundsV1,
    pub max_transitions: usize,
}

pub struct GovernedNodeContract<'a> {
    pub group_id: &'a str,
    pub node_id: &'a str,
    pub system_id: &'a str,
    pub instance_id: &'a str,
    pub descriptor: &'a RuleDescriptorRefV1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernedNodeLimits {
    pub groups: usize,
    pub nodes: usize,
    pub artifact_bytes: usize,
    pub total_artifact_bytes: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GovernedNodeSummary {
    pub nodes: usize,
    pub artifact_bytes: usize,
}

pub struct GovernedCompileContracts<'a> {
    pub host_limits: &'a RulePlanLimitsV1,
    pub host_usage: LogicalUsage,
    pub contracts: CompileContracts<'a>,
    pub node_contracts: &'a [GovernedNodeContract<'a>],
    pub node_limits: GovernedNodeLimits,
}

/// Host-authenticated governed activation history resolution request.
///
/// Trust boundary (`doc/world-runtime/module/module-lifecycle.md#activation-carrier-compatibility`):
/// callers MUST only supply `anchor`/`target`/`covered_through` canonical block cuts,
/// `origin` activation basis, and `transitions` whose `VersionActivationV1` `core_bytes`
/// and canonical inclusion heights/block hashes have been independently authenticated
/// against a protocol-approved carrier commitment (never formal archive record
/// positions or uncommitted caller-supplied `core_bytes`).
pub struct GovernedRuleResolutionRequest<'a> {
    pub anchor: GovernedRuleCut<'a>,
    pub origin: GovernedAnchorOrigin<'a>,
    pub target: GovernedRuleCut<'a>,
    pub covered_through: GovernedRuleCut<'a>,
    pub transitions: &'a [GovernedActivationInput<'a>],
    pub limits: GovernedActivationLimits,
    pub compile: Option<GovernedCompileContracts<'a>>,
}

#[path = "governed_rule_plan_candidate_series.rs"]
mod candidate_series;
pub use candidate_series::{CandidatePublicationInput, CandidateRulePublicationReport};
#[path = "governed_rule_plan_projection.rs"]
mod projection;
#[allow(unused_imports)]
pub(in crate::world) use projection::{
    VerifiedGroupProjection, VerifiedNodeProjection, VerifiedSinkProjection,
};

#[derive(Debug)]
struct VerifiedActiveRulePlanInner {
    spec: &'static ExecutionVersionSpecV1,
    activation_id: RuleHashV1,
    governing_manifest_hash: RuleHashV1,
    metering_schedule_hash: RuleHashV1,
    plan_hash: RuleHashV1,
    wire_bounds: RuleWireBoundsV1,
    host_limits: RulePlanLimitsV1,
    host_usage: LogicalUsage,
    max_columns: usize,
    node_limits: GovernedNodeLimits,
    verified_groups: Vec<VerifiedGroupProjection>,
    compiled: CompiledCandidate,
    node_summary: GovernedNodeSummary,
}

/// Non-forgeable capability token proving that the enclosed [`CompiledCandidate`]
/// was selected by an unbroken governed activation history at the target cut and
/// verified against the immutable target [`World`] under a paid [`MemoryBudget`].
#[derive(Debug)]
pub struct VerifiedActiveRulePlan {
    inner: ReservedValue<Box<VerifiedActiveRulePlanInner>>,
}

impl VerifiedActiveRulePlan {
    pub fn spec(&self) -> &'static ExecutionVersionSpecV1 {
        self.inner.spec
    }

    pub fn execution_version(&self) -> &'static str {
        self.inner.spec.version_id
    }

    pub fn activation_id(&self) -> RuleHashV1 {
        self.inner.activation_id
    }

    pub fn governing_manifest_hash(&self) -> RuleHashV1 {
        self.inner.governing_manifest_hash
    }

    pub fn metering_schedule_hash(&self) -> RuleHashV1 {
        self.inner.metering_schedule_hash
    }

    pub fn plan_hash(&self) -> RuleHashV1 {
        self.inner.plan_hash
    }

    pub fn compiled(&self) -> &CompiledCandidate {
        &self.inner.compiled
    }

    pub fn plan(&self) -> &RulePlanV1 {
        self.inner.compiled.plan()
    }

    pub fn node_summary(&self) -> GovernedNodeSummary {
        self.inner.node_summary
    }

    pub fn reserved_bytes(&self) -> usize {
        self.inner.reserved_bytes()
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn uses_budget(
        &self,
        memory: &oasis7_proto::memory_budget::MemoryBudget,
    ) -> bool {
        self.inner.uses_budget(memory)
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn wire_bounds(&self) -> RuleWireBoundsV1 {
        self.inner.wire_bounds
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn host_limits(&self) -> &RulePlanLimitsV1 {
        &self.inner.host_limits
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn host_usage(&self) -> LogicalUsage {
        self.inner.host_usage
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn max_columns(&self) -> usize {
        self.inner.max_columns
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn node_limits(&self) -> GovernedNodeLimits {
        self.inner.node_limits
    }

    #[allow(dead_code)] // dark: #9173, #9175
    pub(in crate::world) fn verified_groups(&self) -> &[VerifiedGroupProjection] {
        &self.inner.verified_groups
    }
}

#[derive(Debug)]
pub enum ActiveRuleBinding {
    NativeV0 {
        activation_id: RuleHashV1,
        governing_manifest_hash: RuleHashV1,
        metering_schedule_hash: RuleHashV1,
    },
    GovernedPlan(VerifiedActiveRulePlan),
}

#[derive(Debug)]
pub enum GovernedRuleBindingError {
    ActivationEvidence(&'static str),
    ActivationHistory,
    WorldManifestMismatch,
    CarrierPresence,
    MissingPlanContracts,
    UncommittedNode,
    InactiveOrFrozenModule,
    PlanIdentity,
    Compile(CompileError),
    Nodes(&'static str),
    ModuleResourceLimit,
    Control(ControlPageError),
    Read(String),
}

impl From<ControlPageError> for GovernedRuleBindingError {
    fn from(error: ControlPageError) -> Self {
        Self::Control(error)
    }
}

impl From<MemoryLimitExceeded> for GovernedRuleBindingError {
    fn from(error: MemoryLimitExceeded) -> Self {
        Self::Control(ControlPageError::from(error))
    }
}

impl From<StageError> for GovernedRuleBindingError {
    fn from(error: StageError) -> Self {
        match error {
            StageError::Control(c) => Self::Control(c),
            StageError::Memory(m) => Self::Control(ControlPageError::from(m)),
            StageError::Invalid(reason) => Self::ActivationEvidence(reason),
            StageError::PaidWorld { .. }
            | StageError::World(_)
            | StageError::Signer(_)
            | StageError::Worker(_) => Self::ActivationEvidence("governance stage failure"),
        }
    }
}

impl From<PagedActionError> for GovernedRuleBindingError {
    fn from(error: PagedActionError) -> Self {
        match error {
            PagedActionError::Page(c) => Self::Control(c),
            other => Self::Read(format!("{other:?}")),
        }
    }
}

fn map_node_error(error: NodeManifestError) -> &'static str {
    match error {
        NodeManifestError::Identity => "node identity mismatch",
        NodeManifestError::ManifestHash => "node module manifest hash mismatch",
        NodeManifestError::UnsupportedContract => "unsupported rule module contract",
        NodeManifestError::Limits => "invalid rule module limits",
        NodeManifestError::MissingInstance => "missing explicit rule module instance",
        NodeManifestError::MissingManifest => "missing rule module manifest",
        NodeManifestError::MissingArtifact => "missing rule module artifact",
        NodeManifestError::ArtifactLimit => "rule module artifact exceeds byte limit",
        NodeManifestError::ArtifactHash => "rule module artifact hash mismatch",
        NodeManifestError::ArtifactIdentity => "rule module signed artifact identity mismatch",
        NodeManifestError::DescriptorMismatch => "rule node schema descriptor mismatch",
        NodeManifestError::MeteringMismatch => "rule node metering schedule mismatch",
        NodeManifestError::SystemMismatch => "rule node system or instance mismatch",
        NodeManifestError::PlanShape => "rule plan shape mismatch",
        NodeManifestError::PlanLimit => "rule plan node or group limit exceeded",
    }
}

impl From<PlanCandidateError> for GovernedRuleBindingError {
    fn from(error: PlanCandidateError) -> Self {
        match error {
            PlanCandidateError::Compile(e) => Self::Compile(e),
            PlanCandidateError::Nodes(e) => Self::Nodes(map_node_error(e)),
            PlanCandidateError::PlanIdentity => Self::PlanIdentity,
            PlanCandidateError::WorldManifestMismatch => Self::WorldManifestMismatch,
            PlanCandidateError::ModuleResourceLimit => Self::ModuleResourceLimit,
            PlanCandidateError::ActivationHistory => Self::ActivationHistory,
            PlanCandidateError::Control(e) => Self::Control(e),
            PlanCandidateError::Read(e) => Self::from(e),
        }
    }
}

struct VerifiedStep<'a> {
    inclusion_height: u64,
    inclusion_block_hash: RuleHashV1,
    after: &'a World,
    plan_bytes: Option<&'a [u8]>,
    transition: GovernedTransition,
}

fn valid_id(value: &str) -> bool {
    (1..=256).contains(&value.len())
}

fn copy_compile_contracts<'a>(c: &CompileContracts<'a>) -> CompileContracts<'a> {
    CompileContracts {
        columns: c.columns,
        max_columns: c.max_columns,
        required: c.required,
        settlements: c.settlements,
        ordered_writes: c.ordered_writes,
        settlement_limits: SettlementLimits {
            terminals: c.settlement_limits.terminals,
            scope_atoms: c.settlement_limits.scope_atoms,
            ordered_permissions: c.settlement_limits.ordered_permissions,
            comparisons: c.settlement_limits.comparisons,
        },
        resources: c.resources,
        persistent_live_bytes: c.persistent_live_bytes,
    }
}

struct StackWriter<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl Write for StackWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let end = self
            .len
            .checked_add(data.len())
            .filter(|end| *end <= self.buf.len())
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::WriteZero, "stack buffer full")
            })?;
        self.buf[self.len..end].copy_from_slice(data);
        self.len = end;
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn historical_lookup<C: FnMut() -> bool>(
    ctx: &mut ControlPageContext<'_, C>,
    entries: usize,
    key_bytes: usize,
) -> Result<(), GovernedRuleBindingError> {
    let mut work = FinalityAdmission::paid(ctx)?;
    let result = work.lookup(entries, key_bytes);
    work.finish(result)?;
    Ok(())
}

impl World {
    /// Compute this immutable [`World`]'s canonical 32-byte manifest digest
    /// using the caller's paid [`ControlPageContext`].
    pub fn paid_manifest_hash32<C: FnMut() -> bool>(
        &self,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<RuleHashV1, GovernedRuleBindingError> {
        ctx.contribute(
            |ctx| match hash_manifest(ManifestHashSource::World(&self.manifest), ctx)? {
                ManifestHashOutcome::Hash(hex_digest) => {
                    let mut out = [0u8; 32];
                    hex::decode_to_slice(hex_digest.as_bytes(), &mut out)
                        .map_err(|_| GovernedRuleBindingError::WorldManifestMismatch)?;
                    Ok(out)
                }
                ManifestHashOutcome::Codec(_) => {
                    Err(GovernedRuleBindingError::WorldManifestMismatch)
                }
            },
        )
    }

    /// Verify this immutable [`World`]'s canonical manifest digest against
    /// `expected` using the caller's paid [`ControlPageContext`].
    pub fn matches_paid_world_manifest<C: FnMut() -> bool>(
        &self,
        expected: &RuleHashV1,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<bool, GovernedRuleBindingError> {
        ctx.contribute(|ctx| {
            matches_manifest(ManifestHashSource::World(&self.manifest), expected, ctx)
                .map_err(GovernedRuleBindingError::from)
        })
    }

    /// Authenticate a bounded governed activation history at `request.target`
    /// and mint either [`ActiveRuleBinding::NativeV0`] or a non-forgeable
    /// [`ActiveRuleBinding::GovernedPlan`] bound to this immutable [`World`].
    pub fn resolve_active_rule_binding<C: FnMut() -> bool>(
        &self,
        request: GovernedRuleResolutionRequest<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ActiveRuleBinding, GovernedRuleBindingError> {
        ctx.contribute(|ctx| self.resolve_active_rule_binding_inner(request, ctx))
    }

    fn resolve_active_rule_binding_inner<C: FnMut() -> bool>(
        &self,
        request: GovernedRuleResolutionRequest<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<ActiveRuleBinding, GovernedRuleBindingError> {
        ctx.charge_work(16, 1024)?;
        let scope = request.target.scope;
        if !valid_id(scope.world_id)
            || !valid_id(scope.branch_id)
            || !valid_id(scope.profile_id)
            || scope.world_id == "unbound"
            || scope.branch_id == "unbound"
            || request.transitions.len() > request.limits.max_transitions
        {
            return Err(GovernedRuleBindingError::ActivationHistory);
        }
        let check_world_scope = |world: &World,
                                 ctx: &mut ControlPageContext<'_, C>|
         -> Result<(), GovernedRuleBindingError> {
            ctx.charge_work(2, 64)?;
            let crm = &world.chain_resource_manifest;
            if crm.world_id.is_empty()
                || crm.chain_id.is_empty()
                || crm.world_id == "unbound"
                || crm.chain_id == "unbound"
                || crm.world_id != scope.world_id
                || crm.chain_id != scope.branch_id
            {
                return Err(GovernedRuleBindingError::ActivationHistory);
            }
            Ok(())
        };
        check_world_scope(self, ctx)?;

        ctx.qualify_owned_control_allocations()?;
        let scope_alloc =
            scope.world_id.len() + scope.branch_id.len() + size_of::<ActivationScope>();
        let _scope_fee = ctx
            .memory_budget()
            .reserve(scope_alloc, MemoryClass::Ordinary)?;
        let activation_scope = ActivationScope {
            world_id: scope.world_id.to_owned(),
            branch_id: scope.branch_id.to_owned(),
        };
        let mut shared_limits = EvidenceLimits {
            core_bytes: request.limits.core_bytes,
            receipt_bytes: request.limits.receipt_bytes,
            total_manifest_bytes: request.limits.total_manifest_bytes,
            total_wasm_bytes: request.limits.total_wasm_bytes,
            plan: request.limits.wire_bounds,
        };

        let (initial, anchor_step) = match request.origin {
            GovernedAnchorOrigin::GenesisNativeV0 {
                activation_id,
                governing_manifest_hash,
                metering_schedule_hash,
            } => (
                Selection {
                    activation: activation_id,
                    manifest: governing_manifest_hash,
                    version: EXECUTION_VERSION_NATIVE_V0,
                    metering: metering_schedule_hash,
                },
                None,
            ),
            GovernedAnchorOrigin::GovernedActivation(ev) => {
                check_world_scope(ev.before, ctx)?;
                check_world_scope(ev.after, ctx)?;
                if ev.inclusion_height > request.anchor.height
                    || (ev.inclusion_height == request.anchor.height
                        && ev.inclusion_block_hash != request.anchor.block_hash)
                {
                    return Err(GovernedRuleBindingError::ActivationHistory);
                }
                let verified = inspect_governed_transition(
                    Evidence {
                        scope: &activation_scope,
                        core_bytes: ev.core_bytes,
                        activation_id: ev.activation_id,
                        before: ev.before,
                        governance_receipt: ev.governance_receipt,
                        after: ev.after,
                        plan: ev.plan_bytes,
                    },
                    &mut shared_limits,
                    ctx,
                )?;
                let core = verified.core();
                if core.effective_canonical_height < ev.inclusion_height
                    || core.effective_canonical_height > request.anchor.height
                {
                    return Err(GovernedRuleBindingError::ActivationHistory);
                }
                let selection = Selection {
                    activation: verified.activation_id(),
                    manifest: core.new_manifest_hash.0,
                    version: verified.version_id(),
                    metering: core.metering_schedule_hash.0,
                };
                (
                    selection,
                    Some(VerifiedStep {
                        inclusion_height: ev.inclusion_height,
                        inclusion_block_hash: ev.inclusion_block_hash,
                        after: ev.after,
                        plan_bytes: ev.plan_bytes,
                        transition: verified,
                    }),
                )
            }
        };

        let count = request.transitions.len();
        let step_bytes = count
            .checked_mul(size_of::<VerifiedStep<'_>>().saturating_add(size_of::<Transition<'_>>()))
            .ok_or(ControlPageError::Invalid("governed history table size"))?;
        ctx.charge_work(1 + count as u64, step_bytes as u64)?;
        let steps_fee = ctx
            .memory_budget()
            .reserve(step_bytes, MemoryClass::Ordinary)?;
        let mut verified_steps = Vec::new();
        verified_steps
            .try_reserve_exact(count)
            .map_err(|_| ControlPageError::Invalid("governed history allocation"))?;
        for ev in request.transitions {
            check_world_scope(ev.before, ctx)?;
            check_world_scope(ev.after, ctx)?;
            let verified = inspect_governed_transition(
                Evidence {
                    scope: &activation_scope,
                    core_bytes: ev.core_bytes,
                    activation_id: ev.activation_id,
                    before: ev.before,
                    governance_receipt: ev.governance_receipt,
                    after: ev.after,
                    plan: ev.plan_bytes,
                },
                &mut shared_limits,
                ctx,
            )?;
            if verified.core().prior_activation_id.is_none() {
                return Err(GovernedRuleBindingError::ActivationEvidence(
                    "missing prior_activation_id on post-anchor transition",
                ));
            }
            verified_steps.push(VerifiedStep {
                inclusion_height: ev.inclusion_height,
                inclusion_block_hash: ev.inclusion_block_hash,
                after: ev.after,
                plan_bytes: ev.plan_bytes,
                transition: verified,
            });
        }

        let history_scope = HistoryScope {
            world: scope.world_id,
            branch: scope.branch_id,
            profile: scope.profile_id,
        };
        let mut history_transitions = Vec::new();
        history_transitions
            .try_reserve_exact(count)
            .map_err(|_| ControlPageError::Invalid("governed transition slice allocation"))?;
        for step in &verified_steps {
            let core = step.transition.core();
            let prior = core
                .prior_activation_id
                .ok_or(GovernedRuleBindingError::ActivationHistory)?
                .0;
            let from_static = if core.from_execution_version == EXECUTION_VERSION_NATIVE_V0 {
                EXECUTION_VERSION_NATIVE_V0
            } else {
                oasis7_wasm_abi::rule_plan::resolve_execution_version_spec_v1(
                    &core.from_execution_version,
                )
                .ok_or(GovernedRuleBindingError::ActivationHistory)?
                .version_id
            };
            history_transitions.push(Transition {
                inclusion: Cut {
                    scope: history_scope,
                    height: step.inclusion_height,
                    block: step.inclusion_block_hash,
                },
                effective: core.effective_canonical_height,
                prior_activation: prior,
                base_manifest: core.base_manifest_hash.0,
                from_version: from_static,
                next: Selection {
                    activation: step.transition.activation_id(),
                    manifest: core.new_manifest_hash.0,
                    version: step.transition.version_id(),
                    metering: core.metering_schedule_hash.0,
                },
            });
        }

        let selected: Selection<'static> = {
            let raw = History {
                anchor: request.anchor.to_history_cut(),
                initial,
                covered_through: request.covered_through.to_history_cut(),
                transitions: &history_transitions,
            }
            .select_paid(
                request.target.to_history_cut(),
                request.limits.max_transitions,
                ctx,
            )
            .map_err(|error| match error {
                HistoryError::Invalid => GovernedRuleBindingError::ActivationHistory,
                HistoryError::Control(c) => GovernedRuleBindingError::Control(c),
            })?;
            let version_static = if raw.version == EXECUTION_VERSION_NATIVE_V0 {
                EXECUTION_VERSION_NATIVE_V0
            } else {
                oasis7_wasm_abi::rule_plan::resolve_execution_version_spec_v1(raw.version)
                    .ok_or(GovernedRuleBindingError::ActivationHistory)?
                    .version_id
            };
            Selection {
                activation: raw.activation,
                manifest: raw.manifest,
                version: version_static,
                metering: raw.metering,
            }
        };
        drop(history_transitions);

        if !matches_manifest(
            ManifestHashSource::World(&self.manifest),
            &selected.manifest,
            ctx,
        )? {
            return Err(GovernedRuleBindingError::WorldManifestMismatch);
        }

        // Locate the unique verified transition (or genesis native origin) selected at target.
        let chosen = if let Some(idx) = verified_steps
            .iter()
            .position(|s| s.transition.activation_id() == selected.activation)
        {
            Some(verified_steps.swap_remove(idx))
        } else if anchor_step
            .as_ref()
            .is_some_and(|s| s.transition.activation_id() == selected.activation)
        {
            anchor_step
        } else {
            None
        };
        drop(verified_steps);
        drop(steps_fee);

        match chosen {
            None => {
                if selected.version != EXECUTION_VERSION_NATIVE_V0 {
                    return Err(GovernedRuleBindingError::ActivationHistory);
                }
                ensure_no_governed_plan_carrier(&self.manifest, ctx)
                    .map_err(|_| GovernedRuleBindingError::CarrierPresence)?;
                Ok(ActiveRuleBinding::NativeV0 {
                    activation_id: selected.activation,
                    governing_manifest_hash: selected.manifest,
                    metering_schedule_hash: selected.metering,
                })
            }
            Some(VerifiedStep {
                transition: GovernedTransition::NativeV0 { .. },
                ..
            }) => {
                ensure_no_governed_plan_carrier(&self.manifest, ctx)
                    .map_err(|_| GovernedRuleBindingError::CarrierPresence)?;
                Ok(ActiveRuleBinding::NativeV0 {
                    activation_id: selected.activation,
                    governing_manifest_hash: selected.manifest,
                    metering_schedule_hash: selected.metering,
                })
            }
            Some(VerifiedStep {
                after,
                plan_bytes,
                transition: GovernedTransition::RulePlan(governed),
                ..
            }) => {
                let body = plan_bytes.ok_or(GovernedRuleBindingError::ActivationEvidence(
                    "missing version-specific rule plan bytes",
                ))?;
                let compile_contracts = request
                    .compile
                    .ok_or(GovernedRuleBindingError::MissingPlanContracts)?;
                let token = self.mint_verified_active_rule_plan(
                    governed,
                    after,
                    body,
                    selected,
                    request.limits.wire_bounds,
                    compile_contracts,
                    ctx,
                )?;
                Ok(ActiveRuleBinding::GovernedPlan(token))
            }
        }
    }
}

struct VerifiedTargetCandidate {
    spec: &'static ExecutionVersionSpecV1,
    plan_hash: RuleHashV1,
    plan_reserved_bytes: usize,
    graph_retained_bytes: usize,
    node_summary: GovernedNodeSummary,
    projection_bytes: usize,
    node_identities: Vec<oasis7_wasm_abi::ModuleArtifactIdentity>,
}

impl World {
    #[allow(clippy::too_many_arguments)]
    fn verify_target_rule_plan_candidate<C: FnMut() -> bool>(
        &self,
        governed: GovernedCandidate,
        historical_after: &World,
        plan_bytes: &[u8],
        selected: Selection<'_>,
        wire_bounds: RuleWireBoundsV1,
        compile_contracts: &GovernedCompileContracts<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<VerifiedTargetCandidate, GovernedRuleBindingError> {
        let node_limits = CandidatePlanLimits {
            groups: compile_contracts.node_limits.groups,
            nodes: compile_contracts.node_limits.nodes,
            artifact_bytes: compile_contracts.node_limits.artifact_bytes,
            total_artifact_bytes: compile_contracts.node_limits.total_artifact_bytes,
        };
        let plan = &governed.candidate.plan;
        if plan.groups.len() > node_limits.groups
            || compile_contracts.node_contracts.len() > node_limits.nodes
        {
            return Err(GovernedRuleBindingError::Nodes(map_node_error(
                NodeManifestError::PlanLimit,
            )));
        }
        let mut node_count = 0usize;
        for group in &plan.groups {
            ctx.charge_work(1, 0)?;
            node_count = node_count
                .checked_add(group.nodes.len())
                .filter(|n| *n <= node_limits.nodes)
                .ok_or(GovernedRuleBindingError::Nodes(map_node_error(
                    NodeManifestError::PlanLimit,
                )))?;
        }
        if node_count != compile_contracts.node_contracts.len() {
            return Err(GovernedRuleBindingError::Nodes(map_node_error(
                NodeManifestError::PlanShape,
            )));
        }

        let binding_scratch = node_count
            .checked_mul(size_of::<RuleHashV1>() + size_of::<CandidateNodeBinding<'_>>())
            .ok_or(ControlPageError::Invalid("governed node binding scratch"))?;
        ctx.charge_work(1 + node_count as u64, binding_scratch as u64)?;
        let binding_fee = ctx
            .memory_budget()
            .reserve(binding_scratch, MemoryClass::Ordinary)?;
        let mut manifest_hashes = Vec::new();
        manifest_hashes
            .try_reserve_exact(node_count)
            .map_err(|_| ControlPageError::Invalid("governed manifest hash scratch"))?;

        let core = &governed.candidate.core;
        let view = ModuleReadView::base(self);
        let mut resolved_records = Vec::new();
        let records_fee = ctx.memory_budget().reserve(
            node_count
                .checked_mul(size_of::<(&oasis7_wasm_abi::ModuleRecord, usize)>())
                .ok_or(ControlPageError::Invalid("governed record scratch"))?,
            MemoryClass::Ordinary,
        )?;
        resolved_records
            .try_reserve_exact(node_count)
            .map_err(|_| ControlPageError::Invalid("governed record allocation"))?;

        for group in &plan.groups {
            for node in &group.nodes {
                let probes = 1 + u64::from(
                    usize::BITS
                        - core
                            .artifact_identities
                            .len()
                            .saturating_sub(1)
                            .leading_zeros(),
                );
                ctx.charge_work(2 + probes, 256)?;
                let search_key = (
                    node.module_id.as_str(),
                    node.module_version.as_str(),
                    Hash32(node.wasm_hash),
                );
                let idx = core
                    .artifact_identities
                    .binary_search_by(|b| b.key().cmp(&search_key))
                    .map_err(|_| GovernedRuleBindingError::UncommittedNode)?;
                let committed = &core.artifact_identities[idx];

                let max_key = size_of::<String>() + 256 * 2 + 1;
                let record_key = paid_module_record_key(
                    &committed.module_id,
                    &committed.module_version,
                    max_key,
                    ctx,
                )?;
                historical_lookup(
                    ctx,
                    historical_after.module_registry.records.len(),
                    record_key.len(),
                )?;
                let historical_record = historical_after
                    .module_registry
                    .records
                    .get(record_key.as_str())
                    .ok_or(GovernedRuleBindingError::UncommittedNode)?;
                let ManifestHashOutcome::Hash(hex_hash) =
                    hash_manifest(ManifestHashSource::Module(&historical_record.manifest), ctx)?
                else {
                    return Err(GovernedRuleBindingError::Nodes(map_node_error(
                        NodeManifestError::ManifestHash,
                    )));
                };
                let mut hash_bytes = [0u8; 32];
                hex::decode_to_slice(hex_hash.as_str(), &mut hash_bytes).map_err(|_| {
                    GovernedRuleBindingError::Nodes(map_node_error(NodeManifestError::ManifestHash))
                })?;

                if view.active_version(&committed.module_id, ctx)?
                    != Some(committed.module_version.as_str())
                {
                    return Err(GovernedRuleBindingError::InactiveOrFrozenModule);
                }
                let mut raw_freeze = [0u8; 4096];
                let mut writer = StackWriter {
                    buf: &mut raw_freeze,
                    len: 0,
                };
                serde_json::to_writer(
                    &mut writer,
                    &(
                        committed.module_id.as_str(),
                        committed.module_version.as_str(),
                        historical_record.manifest.wasm_hash.as_str(),
                    ),
                )
                .map_err(|_| GovernedRuleBindingError::InactiveOrFrozenModule)?;
                let freeze_len = writer.len;
                let freeze_key = std::str::from_utf8(&raw_freeze[..freeze_len])
                    .map_err(|_| GovernedRuleBindingError::InactiveOrFrozenModule)?;
                if view.admission_freeze(freeze_key, ctx)?.is_some() {
                    return Err(GovernedRuleBindingError::InactiveOrFrozenModule);
                }

                manifest_hashes.push(hash_bytes);
                resolved_records.push((historical_record, idx));
            }
        }

        let mut candidate_bindings = Vec::new();
        candidate_bindings
            .try_reserve_exact(node_count)
            .map_err(|_| ControlPageError::Invalid("governed binding vector allocation"))?;
        for (i, contract) in compile_contracts.node_contracts.iter().enumerate() {
            let (historical_record, idx) = resolved_records[i];
            let committed = &core.artifact_identities[idx];
            let artifact_identity = historical_record
                .manifest
                .artifact_identity
                .as_ref()
                .ok_or(GovernedRuleBindingError::Nodes(map_node_error(
                    NodeManifestError::ArtifactIdentity,
                )))?;
            candidate_bindings.push(CandidateNodeBinding {
                group_id: contract.group_id,
                node_id: contract.node_id,
                system_id: contract.system_id,
                instance_id: contract.instance_id,
                module_id: &committed.module_id,
                module_version: &committed.module_version,
                module_manifest_hash: &manifest_hashes[i],
                wasm_hash: &committed.wasm_hash.0,
                artifact_identity,
                descriptor: contract.descriptor,
                metering_schedule_hash: &core.metering_schedule_hash.0,
            });
        }

        let mut graph_retained_bytes = 0usize;
        let mut reserve_failure: Option<ControlPageError> = None;
        let borrowed_compiled = compile_reserved_borrowed_candidate(
            plan,
            plan_bytes,
            wire_bounds,
            compile_contracts.host_limits,
            compile_contracts.host_usage,
            copy_compile_contracts(&compile_contracts.contracts),
            |requested| {
                graph_retained_bytes = requested;
                if let Err(err) =
                    ctx.charge_work(1 + (requested as u64).div_ceil(64), requested as u64)
                {
                    reserve_failure = Some(err);
                    return Err(PortError::Limit);
                }
                match ctx
                    .memory_budget()
                    .reserve(requested, MemoryClass::Ordinary)
                {
                    Ok(lease) => Ok(lease),
                    Err(err) => {
                        reserve_failure = Some(ControlPageError::from(err));
                        Err(PortError::Limit)
                    }
                }
            },
        );
        let borrowed_compiled = match borrowed_compiled {
            Ok(compiled) => compiled,
            Err(_) if reserve_failure.is_some() => {
                return Err(GovernedRuleBindingError::Control(
                    reserve_failure.expect("captured control reservation failure"),
                ));
            }
            Err(compile_err) => return Err(GovernedRuleBindingError::Compile(compile_err)),
        };

        let computed_plan_hash = rule_plan_hash_v1(
            governed.spec.version_id,
            selected.manifest,
            selected.activation,
            borrowed_compiled.candidate().plan(),
            wire_bounds,
        )
        .map_err(|_| GovernedRuleBindingError::PlanIdentity)?;
        if computed_plan_hash != governed.candidate.plan_hash
            || selected.version != governed.spec.version_id
            || selected.metering != core.metering_schedule_hash.0
        {
            return Err(GovernedRuleBindingError::PlanIdentity);
        }

        let summary =
            self.check_rule_plan_node_candidates(plan, &candidate_bindings, node_limits, ctx)?;

        for (group, resource_group) in plan
            .groups
            .iter()
            .zip(compile_contracts.contracts.resources)
        {
            for (node, resource) in group.nodes.iter().zip(resource_group.nodes) {
                let manifest = read_manifest(ModuleReadView::base(self), node, ctx)?;
                ctx.charge_work(3, 48)?;
                if resource.fuel_per_call > manifest.limits.max_gas
                    || resource.output_per_call > manifest.limits.max_output_bytes
                    || resource.instance_call_limit > u64::from(manifest.limits.max_call_rate)
                {
                    return Err(GovernedRuleBindingError::ModuleResourceLimit);
                }
            }
        }

        let (projection_bytes, node_identities) = projection::measure_projection_bytes(
            compile_contracts.contracts.columns,
            compile_contracts.contracts.resources,
            &candidate_bindings,
            ctx,
        )?;

        let spec = governed.spec;
        let plan_hash = governed.candidate.plan_hash;
        let plan_reserved_bytes = governed.candidate.plan.reserved_bytes();
        let node_summary = GovernedNodeSummary {
            nodes: summary.nodes,
            artifact_bytes: summary.artifact_bytes,
        };
        // Release temporary verification leases before retaining the final capability token
        // so steady-state memory equals exact plan + compiled graph + projection + token header bytes.
        drop(candidate_bindings);
        drop(borrowed_compiled);
        drop((
            resolved_records,
            records_fee,
            manifest_hashes,
            binding_fee,
            governed,
        ));
        Ok(VerifiedTargetCandidate {
            spec,
            plan_hash,
            plan_reserved_bytes,
            graph_retained_bytes,
            node_summary,
            projection_bytes,
            node_identities,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn mint_verified_active_rule_plan<C: FnMut() -> bool>(
        &self,
        governed: GovernedCandidate,
        historical_after: &World,
        plan_bytes: &[u8],
        selected: Selection<'_>,
        wire_bounds: RuleWireBoundsV1,
        compile_contracts: GovernedCompileContracts<'_>,
        ctx: &mut ControlPageContext<'_, C>,
    ) -> Result<VerifiedActiveRulePlan, GovernedRuleBindingError> {
        let VerifiedTargetCandidate {
            spec,
            plan_hash,
            plan_reserved_bytes,
            graph_retained_bytes,
            node_summary,
            projection_bytes,
            node_identities,
        } = self.verify_target_rule_plan_candidate(
            governed,
            historical_after,
            plan_bytes,
            selected,
            wire_bounds,
            &compile_contracts,
            ctx,
        )?;

        let token_bytes = plan_reserved_bytes
            .checked_add(graph_retained_bytes)
            .and_then(|n| n.checked_add(projection_bytes))
            .and_then(|n| {
                n.checked_add(
                    size_of::<Box<VerifiedActiveRulePlanInner>>()
                        + size_of::<VerifiedActiveRulePlanInner>(),
                )
            })
            .ok_or(ControlPageError::Invalid("verified rule plan token size"))?;
        ctx.charge_work(1 + (token_bytes as u64).div_ceil(64), token_bytes as u64)?;
        let token_fee = ctx
            .memory_budget()
            .reserve(token_bytes, MemoryClass::Ordinary)?;

        let verified_groups = projection::build_verified_groups(
            compile_contracts.contracts.columns,
            compile_contracts.contracts.resources,
            node_identities,
        )?;
        let max_columns = compile_contracts.contracts.max_columns;
        let host_limits = compile_contracts.host_limits.clone();
        let host_usage = compile_contracts.host_usage;
        let node_limits_owned = compile_contracts.node_limits;
        let compiled = compile_candidate(
            plan_bytes,
            wire_bounds,
            compile_contracts.host_limits,
            compile_contracts.host_usage,
            compile_contracts.contracts,
        )
        .map_err(GovernedRuleBindingError::Compile)?;

        Ok(VerifiedActiveRulePlan {
            inner: token_fee.retain(Box::new(VerifiedActiveRulePlanInner {
                spec,
                activation_id: selected.activation,
                governing_manifest_hash: selected.manifest,
                metering_schedule_hash: selected.metering,
                plan_hash,
                wire_bounds,
                host_limits,
                host_usage,
                max_columns,
                node_limits: node_limits_owned,
                verified_groups,
                compiled,
                node_summary,
            })),
        })
    }
}

#[cfg(test)]
#[path = "governed_rule_plan_binding_tests.rs"]
mod tests;
