//! Closed multi-stage `RulePlan` authority validator and reusable ordinary-World
//! single-group serial executor (`#10362` M3 Wave 1, dark slice: `Active-Path-Impact: None`).
//!
//! Implements the cross-stage contract in `doc/world-runtime/design.md#runtime-rule-stage-contract`:
//! - Each execution stage (`PreFifo`, `PostFifoTransit`) has at most one authoritative
//!   source (`Native` vs a single governed `RuleGroupV1`).
//! - Existing `oasis7.execution.rule_plan.v1` (`phase == "pre_fifo"`) keeps strict
//!   single-group `factory_wear_v1` exclusivity without weakening.
//! - Multi-stage plans validate group shape, descriptor identity, stage uniqueness,
//!   and monotonic stage ordering, failing closed on any unknown, duplicated,
//!   misplaced, or empty group.
//! - Reusable ordinary-World group execution shares live artifact verification,
//!   CBOR wire-envelope metering, per-instance call rate caps, cumulative
//!   [`LogicalBudgetArithmetic`], and `original_events` accounting across rule domains.

#![allow(dead_code)] // dark: #10362 Wave 1 multi-stage RulePlan primitives wired in Wave 2/3

use std::cell::RefCell;

use oasis7_formal_protocol::incremental_value::ValueIoBudget;
use oasis7_proto::memory_budget::{MemoryBudget, MemoryClass, MemoryReservation};
use oasis7_wasm_abi::{
    CanonicalCborAllocator, CanonicalCborStreamContextV1, CanonicalCborStreamError,
    ModuleCallFailure, ModuleSandbox, encode_canonical_cbor,
    rule_plan::{
        ExecutionVersionSpecV1, RULE_PLAN_PHASE_PRE_FIFO_V1, RuleDescriptorRefV1, RuleHashV1,
        RuleInputRefV1, RulePlanV1, rule_hash_hex_v1,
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
        factory_wear_cutover::{
            default_cutover_cbor_work, manifest_has_governed_rule_plan_carrier,
        },
        paged_actions::commands::authorization::tick::{
            manifest_hash::ManifestHashSource, module_read_view::ModuleReadView,
        },
        rule_plan_candidate::{matches_manifest, prepare_effective_rule_node_call_templates},
        rules::factory_wear_rule_adapter::{
            FACTORY_WEAR_V1_GROUP_ID, FACTORY_WEAR_V1_MODULE_ID, factory_wear_sink_descriptor_v1,
            factory_wear_source_descriptor_v1, validate_factory_wear_plan_exclusivity,
        },
    },
};

pub(crate) const RULE_PLAN_PHASE_MULTI_STAGE_V2: &str = "multi_stage_v2";
pub(crate) const TRANSIT_LOSS_V1_GROUP_ID: &str = "group.industrial.transit_loss_v1";
pub(crate) const TRANSIT_LOSS_V1_MODULE_ID: &str = "module.rule_plan.transit_loss_v1";
pub(crate) const TRANSIT_LOSS_V1_SOURCE_ID: &str = "domain.industrial.transit_loss_source";
pub(crate) const TRANSIT_LOSS_V1_SINK_ID: &str = "domain.industrial.transit_loss_sink";
pub(crate) const TRANSIT_LOSS_V1_NODE_SCHEMA_ID: &str = "schema.industrial.transit_loss_amount";
pub(crate) const TRANSIT_LOSS_V1_DESCRIPTOR_VERSION: &str = "v1";

fn rule_descriptor_hash_v1(domain_tag: &str, id: &str, version: &str) -> RuleHashV1 {
    let mut hasher = Sha256::new();
    hasher.update(b"oasis7/rule-descriptor/v1\0");
    hasher.update(domain_tag.as_bytes());
    hasher.update(b"\0");
    hasher.update(id.as_bytes());
    hasher.update(b"\0");
    hasher.update(version.as_bytes());
    hasher.finalize().into()
}

pub(crate) fn transit_loss_source_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: TRANSIT_LOSS_V1_SOURCE_ID.to_owned(),
        version: TRANSIT_LOSS_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: rule_descriptor_hash_v1(
            "source:[amount:0..=i64::MAX,distance_km:0..=i64::MAX,loss_bps:0..=10000]",
            TRANSIT_LOSS_V1_SOURCE_ID,
            TRANSIT_LOSS_V1_DESCRIPTOR_VERSION,
        ),
    }
}

pub(crate) fn transit_loss_sink_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: TRANSIT_LOSS_V1_SINK_ID.to_owned(),
        version: TRANSIT_LOSS_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: rule_descriptor_hash_v1(
            "sink:[loss_amount:0..=i64::MAX]",
            TRANSIT_LOSS_V1_SINK_ID,
            TRANSIT_LOSS_V1_DESCRIPTOR_VERSION,
        ),
    }
}

pub(crate) fn transit_loss_node_schema_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: TRANSIT_LOSS_V1_NODE_SCHEMA_ID.to_owned(),
        version: TRANSIT_LOSS_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: rule_descriptor_hash_v1(
            "node:[amount,distance_km,loss_bps]->[loss_amount]",
            TRANSIT_LOSS_V1_NODE_SCHEMA_ID,
            TRANSIT_LOSS_V1_DESCRIPTOR_VERSION,
        ),
    }
}

const STAGE_EXEC_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.stage_exec.v1";
const STAGE_READ_POINT_DOMAIN: &[u8] = b"oasis7.runtime.world.rule_plan.stage_read_point.v1";

/// Closed set of tick execution stages that may host a governed `RulePlan` group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum RuleStageId {
    PreFifo = 0,
    PostFifoTransit = 1,
}

impl RuleStageId {
    pub(crate) const fn domain_tag(self) -> &'static [u8] {
        match self {
            Self::PreFifo => b"pre_fifo",
            Self::PostFifoTransit => b"post_fifo_transit",
        }
    }
}

/// Closed registry of recognized governed business rule groups and their fixed stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum KnownRuleGroupKind {
    FactoryWearV1,
    TransitLossV1,
}

impl KnownRuleGroupKind {
    pub(crate) const fn stage(self) -> RuleStageId {
        match self {
            Self::FactoryWearV1 => RuleStageId::PreFifo,
            Self::TransitLossV1 => RuleStageId::PostFifoTransit,
        }
    }
}

/// Execution-version stage policy governing which stages a `RulePlan` may occupy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RuleStagePolicy {
    PreFifoFactoryWearOnly,
    MultiStagePreFifoAndPostFifoTransit,
}

impl RuleStagePolicy {
    pub(crate) fn for_execution_spec(
        spec: &ExecutionVersionSpecV1,
    ) -> Result<Self, RuleStagePlanError> {
        match spec.phase {
            RULE_PLAN_PHASE_PRE_FIFO_V1 => Ok(Self::PreFifoFactoryWearOnly),
            RULE_PLAN_PHASE_MULTI_STAGE_V2 => Ok(Self::MultiStagePreFifoAndPostFifoTransit),
            _ => Err(RuleStagePlanError::UnsupportedExecutionPhase),
        }
    }
}

/// Authoritative source resolved for a single execution stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StageRuleAuthority {
    Native,
    GovernedGroup {
        group_index: usize,
        rule_kind: KnownRuleGroupKind,
    },
}

/// Resolved per-stage authority map for one tick / world binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ResolvedRuleStagePlan {
    pre_fifo: StageRuleAuthority,
    post_fifo_transit: StageRuleAuthority,
}

impl ResolvedRuleStagePlan {
    pub(crate) const fn all_native() -> Self {
        Self {
            pre_fifo: StageRuleAuthority::Native,
            post_fifo_transit: StageRuleAuthority::Native,
        }
    }

    pub(crate) const fn authority_for(self, stage: RuleStageId) -> StageRuleAuthority {
        match stage {
            RuleStageId::PreFifo => self.pre_fifo,
            RuleStageId::PostFifoTransit => self.post_fifo_transit,
        }
    }

    fn require_target(self, target: OrdinaryRuleGroupTarget) -> Result<(), WorldError> {
        match self.authority_for(target.stage) {
            StageRuleAuthority::GovernedGroup { group_index, .. }
                if group_index == target.group_index =>
            {
                Ok(())
            }
            _ => Err(WorldError::GovernancePolicyInvalid {
                reason: format!(
                    "governed RulePlan group {} is not authoritative for {:?}",
                    target.group_index, target.stage
                ),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RuleStagePlanError {
    UnsupportedExecutionPhase,
    EmptyPlan,
    SingleGroupRequiredForV1,
    FactoryWearExclusivityRejected(String),
    InvalidGroupShape {
        group_index: usize,
    },
    UnknownOrMismatchedGroup {
        group_index: usize,
    },
    DuplicateStageAuthority {
        stage: RuleStageId,
        first_group_index: usize,
        duplicate_group_index: usize,
    },
    OutOfOrderStageGroups {
        previous_stage: RuleStageId,
        current_stage: RuleStageId,
        group_index: usize,
    },
}

fn classify_multi_stage_group(
    plan: &RulePlanV1,
    group_index: usize,
) -> Result<KnownRuleGroupKind, RuleStagePlanError> {
    let group = &plan.groups[group_index];
    if group.nodes.len() != 1 || group.sinks.len() != 1 {
        return Err(RuleStagePlanError::InvalidGroupShape { group_index });
    }
    let node = &group.nodes[0];
    let sink = &group.sinks[0];

    if group.group_id == FACTORY_WEAR_V1_GROUP_ID {
        let expected_inputs = [
            RuleInputRefV1::Source(0),
            RuleInputRefV1::Source(1),
            RuleInputRefV1::Source(2),
            RuleInputRefV1::Source(3),
            RuleInputRefV1::Source(4),
        ];
        if group.source != factory_wear_source_descriptor_v1()
            || sink.adapter != factory_wear_sink_descriptor_v1()
            || node.module_id != FACTORY_WEAR_V1_MODULE_ID
            || node.schema
                != crate::world::rules::factory_wear_rule_adapter::factory_wear_node_schema_descriptor_v1()
            || node.inputs.as_slice() != expected_inputs
            || sink.inputs.as_slice() != [RuleInputRefV1::EarlierNode { node: 0, column: 0 }]
        {
            return Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index });
        }
        return Ok(KnownRuleGroupKind::FactoryWearV1);
    }

    if group.group_id == TRANSIT_LOSS_V1_GROUP_ID {
        let expected_inputs = [
            RuleInputRefV1::Source(0),
            RuleInputRefV1::Source(1),
            RuleInputRefV1::Source(2),
        ];
        if group.source != transit_loss_source_descriptor_v1()
            || sink.adapter != transit_loss_sink_descriptor_v1()
            || node.module_id != TRANSIT_LOSS_V1_MODULE_ID
            || node.schema != transit_loss_node_schema_descriptor_v1()
            || node.inputs.as_slice() != expected_inputs
            || sink.inputs.as_slice() != [RuleInputRefV1::EarlierNode { node: 0, column: 0 }]
        {
            return Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index });
        }
        return Ok(KnownRuleGroupKind::TransitLossV1);
    }

    Err(RuleStagePlanError::UnknownOrMismatchedGroup { group_index })
}

/// Validate a governed `RulePlanV1` under `policy` and resolve the unique
/// authoritative source for each stage.
pub(crate) fn resolve_rule_stage_plan(
    plan: &RulePlanV1,
    policy: RuleStagePolicy,
) -> Result<ResolvedRuleStagePlan, RuleStagePlanError> {
    if plan.groups.is_empty() {
        return Err(RuleStagePlanError::EmptyPlan);
    }

    match policy {
        RuleStagePolicy::PreFifoFactoryWearOnly => {
            if plan.groups.len() != 1 {
                return Err(RuleStagePlanError::SingleGroupRequiredForV1);
            }
            let group_idx =
                validate_factory_wear_plan_exclusivity(plan, |_| true).map_err(|err| {
                    RuleStagePlanError::FactoryWearExclusivityRejected(format!("{err:?}"))
                })?;
            if group_idx != 0 {
                return Err(RuleStagePlanError::SingleGroupRequiredForV1);
            }
            Ok(ResolvedRuleStagePlan {
                pre_fifo: StageRuleAuthority::GovernedGroup {
                    group_index: 0,
                    rule_kind: KnownRuleGroupKind::FactoryWearV1,
                },
                post_fifo_transit: StageRuleAuthority::Native,
            })
        }
        RuleStagePolicy::MultiStagePreFifoAndPostFifoTransit => {
            let mut pre_fifo = StageRuleAuthority::Native;
            let mut post_fifo_transit = StageRuleAuthority::Native;
            let mut last_stage: Option<RuleStageId> = None;

            for group_index in 0..plan.groups.len() {
                let rule_kind = classify_multi_stage_group(plan, group_index)?;
                let stage = rule_kind.stage();
                if let Some(prev) = last_stage
                    && stage < prev
                {
                    return Err(RuleStagePlanError::OutOfOrderStageGroups {
                        previous_stage: prev,
                        current_stage: stage,
                        group_index,
                    });
                }
                let slot = match stage {
                    RuleStageId::PreFifo => &mut pre_fifo,
                    RuleStageId::PostFifoTransit => &mut post_fifo_transit,
                };
                if let StageRuleAuthority::GovernedGroup {
                    group_index: first_group_index,
                    ..
                } = *slot
                {
                    return Err(RuleStagePlanError::DuplicateStageAuthority {
                        stage,
                        first_group_index,
                        duplicate_group_index: group_index,
                    });
                }
                *slot = StageRuleAuthority::GovernedGroup {
                    group_index,
                    rule_kind,
                };
                last_stage = Some(stage);
            }

            Ok(ResolvedRuleStagePlan {
                pre_fifo,
                post_fifo_transit,
            })
        }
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

/// Keep the resolved stages tied to the exact activation token. An isolated
/// candidate can reuse this across groups without installing it on a live World.
/// Each read point still authenticates its manifest and live node before use.
pub(crate) struct PreparedRuleStagePlan<'a> {
    plan: &'a VerifiedActiveRulePlan,
    stages: ResolvedRuleStagePlan,
}

impl<'a> PreparedRuleStagePlan<'a> {
    pub(crate) fn new(plan: &'a VerifiedActiveRulePlan) -> Result<Self, WorldError> {
        let policy = RuleStagePolicy::for_execution_spec(plan.spec()).map_err(|err| {
            WorldError::GovernancePolicyInvalid {
                reason: format!("governed RulePlan execution phase rejected: {err:?}"),
            }
        })?;
        let stages = resolve_rule_stage_plan(plan.plan(), policy).map_err(|err| {
            WorldError::GovernancePolicyInvalid {
                reason: format!("governed RulePlan stage resolution rejected: {err:?}"),
            }
        })?;
        Ok(Self { plan, stages })
    }

    pub(crate) fn stages(&self) -> ResolvedRuleStagePlan {
        self.stages
    }
}

/// Resolve the per-stage authority map from a world's active manifest and optional
/// verified `ActiveRuleBinding`, failing closed on any carrier/binding mismatch.
pub(crate) fn resolve_binding_stage_authority(
    manifest: &Manifest,
    binding: Option<&ActiveRuleBinding>,
) -> Result<ResolvedRuleStagePlan, WorldError> {
    let has_carrier = manifest_has_governed_rule_plan_carrier(manifest);
    match (has_carrier, binding) {
        (false, None) => Ok(ResolvedRuleStagePlan::all_native()),
        (
            false,
            Some(ActiveRuleBinding::NativeV0 {
                governing_manifest_hash,
                ..
            }),
        ) => {
            if !manifest_matches_expected_hash(manifest, governing_manifest_hash)? {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: "NativeV0 ActiveRuleBinding does not match active world manifest"
                        .to_owned(),
                });
            }
            Ok(ResolvedRuleStagePlan::all_native())
        }
        (true, Some(ActiveRuleBinding::GovernedPlan(plan))) => {
            let has_spec_field = manifest
                .content
                .as_object()
                .is_some_and(|obj| obj.contains_key(plan.spec().manifest_field));
            if !has_spec_field
                || !manifest_matches_expected_hash(manifest, &plan.governing_manifest_hash())?
            {
                return Err(WorldError::GovernancePolicyInvalid {
                    reason: "GovernedPlan ActiveRuleBinding does not match active world manifest"
                        .to_owned(),
                });
            }
            Ok(PreparedRuleStagePlan::new(plan)?.stages())
        }
        _ => Err(WorldError::GovernancePolicyInvalid {
            reason: "ActiveRuleBinding carrier presence mismatch (fail-closed)".to_owned(),
        }),
    }
}

struct NeverCancel;
impl CancellationPort for NeverCancel {
    fn check(&mut self) -> Result<(), PortError> {
        Ok(())
    }
}

struct StageCborAllocator<'a, 'ctx, C> {
    ctx: RefCell<&'a mut ControlPageContext<'ctx, C>>,
}

impl<C: FnMut() -> bool> CanonicalCborAllocator for StageCborAllocator<'_, '_, C> {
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

#[cfg_attr(test, derive(Debug, PartialEq, Eq))]
pub(crate) struct StageLogicalLedger {
    inner: LogicalBudgetArithmetic,
}

impl StageLogicalLedger {
    pub(crate) fn new(limit: LogicalUsage) -> Self {
        Self {
            inner: LogicalBudgetArithmetic::new(limit),
        }
    }

    #[cfg(test)]
    pub(crate) fn accounting(&self) -> LogicalBudgetArithmetic {
        self.inner
    }
}

impl LogicalBudgetPort for StageLogicalLedger {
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

struct SharedDomainPort<'a, A>(&'a RefCell<A>);

impl<A: SourcePort> SourcePort for SharedDomainPort<'_, A> {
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

impl<A: SinkPort> SinkPort for SharedDomainPort<'_, A> {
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

struct StageSandboxNodeRunner<'sb, 'ctx, 'c, C> {
    sandbox: &'sb mut dyn ModuleSandbox,
    ctx: &'c mut ControlPageContext<'ctx, C>,
    max_instance_calls: u64,
    fuel_per_call: u64,
    calls_made: u64,
    call_failure: Option<(String, String, ModuleCallFailure)>,
}

impl<C: FnMut() -> bool> SerialNodeRunner<StageLogicalLedger>
    for StageSandboxNodeRunner<'_, '_, '_, C>
{
    fn run_node(
        &mut self,
        budget: &mut StageLogicalLedger,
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
                let alloc = StageCborAllocator {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OrdinaryRuleGroupTarget {
    pub stage: RuleStageId,
    pub group_index: usize,
    pub read_point_cardinality: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct OrdinaryRuleGroupExecutionReceipt {
    pub stage: RuleStageId,
    pub group_index: usize,
    pub execution_id: RuleHashV1,
    pub candidate_read_point: RuleHashV1,
    pub calls_made: u64,
    pub emitted_events: u64,
}

/// Derive stage-separated `(execution_id, candidate_read_point)` so multiple
/// stages within the same tick never collide on execution or read-point digests.
pub(crate) fn derive_ordinary_stage_binding(
    world_id: &str,
    plan: &VerifiedActiveRulePlan,
    target: OrdinaryRuleGroupTarget,
    time: u64,
    journal_height: u64,
) -> ExecutionBinding {
    let mut exec_h = Sha256::new();
    exec_h.update(STAGE_EXEC_DOMAIN);
    exec_h.update(target.stage.domain_tag());
    exec_h.update((target.group_index as u64).to_be_bytes());
    exec_h.update((world_id.len() as u64).to_be_bytes());
    exec_h.update(world_id.as_bytes());
    exec_h.update(plan.activation_id());
    exec_h.update(plan.plan_hash());
    exec_h.update(time.to_be_bytes());
    exec_h.update(journal_height.to_be_bytes());
    let execution_id: RuleHashV1 = exec_h.finalize().into();

    let mut rp_h = Sha256::new();
    rp_h.update(STAGE_READ_POINT_DOMAIN);
    rp_h.update(target.stage.domain_tag());
    rp_h.update((target.group_index as u64).to_be_bytes());
    rp_h.update(plan.governing_manifest_hash());
    rp_h.update(time.to_be_bytes());
    rp_h.update(journal_height.to_be_bytes());
    rp_h.update(target.read_point_cardinality.to_be_bytes());
    let read_point: RuleHashV1 = rp_h.finalize().into();

    ExecutionBinding {
        execution: execution_id,
        plan: plan.plan_hash(),
        candidate_read_point: read_point,
    }
}

/// Execute one single-node, single-sink governed `RulePlan` group on an ordinary
/// [`World`] under unified live artifact authentication, logical budgeting, and
/// `original_events` accounting. Keep the sink private through the last check:
/// a staged group is only available together with its accepted receipt. Earlier
/// charges remain on the caller's ledger even when the candidate must be dropped.
pub(crate) fn execute_ordinary_rule_plan_group<A, F>(
    world: &World,
    prepared: &PreparedRuleStagePlan<'_>,
    target: OrdinaryRuleGroupTarget,
    make_adapter: impl FnOnce() -> A,
    ledger: &mut StageLogicalLedger,
    sandbox: &mut dyn ModuleSandbox,
    count_emitted_events: F,
) -> Result<(OrdinaryRuleGroupExecutionReceipt, A), WorldError>
where
    A: SourcePort + SinkPort,
    F: FnOnce(&A) -> Result<u64, WorldError>,
{
    let reject = |reason: &str| WorldError::DistributedValidationFailed {
        reason: reason.to_owned(),
    };
    let plan = prepared.plan;
    let group_index = target.group_index;
    let stage = target.stage;
    let group = plan
        .plan()
        .groups
        .get(group_index)
        .filter(|g| g.nodes.len() == 1 && g.sinks.len() == 1)
        .ok_or_else(|| reject("governed RulePlan group missing or requires 1 node and 1 sink"))?;
    let schedule = plan
        .compiled()
        .schedules()
        .get(group_index)
        .ok_or_else(|| reject("governed RulePlan compiled schedule missing"))?;
    let proj_group = plan
        .verified_groups()
        .get(group_index)
        .filter(|g| g.nodes.len() == 1 && g.sinks.len() == 1)
        .ok_or_else(|| reject("governed RulePlan verified projection mismatch"))?;
    let node = &group.nodes[0];
    let proj_node = &proj_group.nodes[0];

    let memory = MemoryBudget::new(64 * 1024 * 1024, 0)
        .map_err(|_| reject("governed RulePlan host memory budget init failed"))?;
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
    .map_err(|_| reject("governed RulePlan control context init failed"))?;

    if !matches_manifest(
        ManifestHashSource::World(&world.manifest),
        &plan.governing_manifest_hash(),
        &mut ctx,
    )
    .map_err(|_| reject("governed RulePlan manifest verification failed"))?
    {
        return Err(reject("governed RulePlan manifest hash mismatch"));
    }
    prepared.stages.require_target(target)?;

    let resolved = world
        .verify_live_rule_node_candidate(
            ModuleReadView::base(world),
            node,
            &proj_node.artifact_identity,
            &plan.metering_schedule_hash(),
            plan.node_limits().artifact_bytes,
            &mut ctx,
        )
        .map_err(|err| reject(&format!("live RulePlan node verification failed: {err:?}")))?;

    let time = world.state.time;
    let journal_limit = world.runtime_memory_limits.max_journal_events.max(1);
    let journal_height = world.journal.events.len().min(journal_limit) as u64;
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
    } = prepare_effective_rule_node_call_templates(
        node,
        proj_node,
        &resolved,
        time,
        journal_height,
        &world_config_hex,
        &dummy_trace,
        serde_json::json!([1, dummy_trace, []]),
    )
    .ok_or_else(|| reject("governed RulePlan effective batch limits exhausted"))?;

    let mut input_columns = Vec::with_capacity(node.inputs.len());
    for input_ref in &node.inputs {
        let RuleInputRefV1::Source(col) = *input_ref else {
            return Err(reject(
                "governed RulePlan single-node group expects source inputs",
            ));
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
        let alloc = StageCborAllocator {
            ctx: RefCell::new(&mut ctx),
        };
        let mut stream =
            CanonicalCborStreamContextV1::new(&alloc, default_cutover_cbor_work(), || false);
        measure_wire_envelope(&tpl_input, &tpl_request, &tpl_output, &mut stream)
            .map_err(|e| reject(&format!("RulePlan wire envelope measure failed: {e:?}")))?
    };

    let binding = derive_ordinary_stage_binding(
        &world.chain_resource_manifest.world_id,
        plan,
        target,
        time,
        journal_height,
    );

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

    let adapter = RefCell::new(make_adapter());
    let mut src_port = SharedDomainPort(&adapter);
    let mut sink_port = SharedDomainPort(&adapter);
    let mut runner = StageSandboxNodeRunner {
        sandbox,
        ctx: &mut ctx,
        max_instance_calls: u64::from(eff_rate),
        fuel_per_call: eff_gas,
        calls_made: 0,
        call_failure: None,
    };
    let mut cancel = NeverCancel;

    let stage_res = plan.compiled().stage_serial_group(
        group_index,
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
        ledger,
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
            "governed RulePlan serial group execution failed: {err:?}"
        )));
    }

    let adapter = adapter.into_inner();
    let emitted_events = count_emitted_events(&adapter)?;
    if emitted_events > proj_group.original_events {
        return Err(reject(
            "governed RulePlan original_events group bound exceeded",
        ));
    }
    let ev_usage = LogicalUsage {
        original_events: emitted_events,
        ..LogicalUsage::default()
    };
    let ev_res = ledger.reserve(ev_usage).map_err(|e| {
        reject(&format!(
            "governed RulePlan original_events budget exceeded: {e:?}"
        ))
    })?;
    ledger.settle(ev_res, ev_usage).map_err(|e| {
        reject(&format!(
            "governed RulePlan original_events settle failed: {e:?}"
        ))
    })?;

    let receipt = OrdinaryRuleGroupExecutionReceipt {
        stage,
        group_index,
        execution_id: binding.execution,
        candidate_read_point: binding.candidate_read_point,
        calls_made: runner.calls_made,
        emitted_events,
    };
    Ok((receipt, adapter))
}

#[cfg(test)]
#[path = "rule_plan_stage_dispatch_tests.rs"]
mod tests;
