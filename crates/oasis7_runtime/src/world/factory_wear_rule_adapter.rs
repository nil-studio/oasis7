//! Governed `RulePlan` domain source/sink adapter and canonical single-node plan
//! builder for `factory-wear` v1 (`#9175`, dark slice: `Active-Path-Impact: None`).
//!
//! Ownership split per `doc/world-runtime/runtime/runtime-integration.md#factory-wear-integration`:
//! - The pure WASM guest (`module.rule_plan.factory_wear_v1`) receives only the 5 scalar
//!   columns `[built_at, current_ppm, maintenance, slots, jobs]` and returns `[loss_ppm]`.
//! - The host owns deterministic `(embedded factory_id, outer map key)` ordering, scalar
//!   clamping/normalization, native exemption short-circuiting (`built_at >= tick_time`,
//!   `current_ppm == 0`, `maintenance == 0` -> `jobs = 0` without workload lookup),
//!   active workload aggregation (`pending_recipe_jobs` + eligible `Producing`
//!   manufacturing orders), strict terminal validation (`loss_ppm <= current_ppm` and
//!   `exempt => loss_ppm == 0` without silent clamping), zero-loss event suppression,
//!   private candidate application before module subscription routing, and plan
//!   exclusivity validation.

use std::collections::BTreeMap;

use oasis7_wasm_abi::{
    ModuleSandbox,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleHashV1, RuleInputRefV1,
        RuleNodeV1, RulePlanLimitsV1, RulePlanV1, RuleSinkV1,
    },
};
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError, SinkPort, SourcePort};
use sha2::{Digest, Sha256};

use crate::{DomainEvent, World, WorldError, WorldEvent, WorldEventBody, WorldTime};

pub(crate) const FACTORY_WEAR_V1_MODULE_ID: &str = "module.rule_plan.factory_wear_v1";
pub(crate) const FACTORY_WEAR_V1_GROUP_ID: &str = "group.industrial.factory_wear_v1";
pub(crate) const FACTORY_WEAR_V1_NODE_ID: &str = "factory_wear_v1";
pub(crate) const FACTORY_WEAR_V1_SOURCE_ID: &str = "domain.industrial.factory_wear_source";
pub(crate) const FACTORY_WEAR_V1_SINK_ID: &str = "domain.industrial.factory_wear_sink";
pub(crate) const FACTORY_WEAR_V1_NODE_SCHEMA_ID: &str = "schema.industrial.factory_wear_loss";
pub(crate) const FACTORY_WEAR_V1_DESCRIPTOR_VERSION: &str = "v1";
pub(crate) const FACTORY_WEAR_V1_INTERFACE_VERSION: &str = "wasm-1";

pub(crate) const FACTORY_WEAR_SOURCE_COLUMNS: usize = 5;
pub(crate) const FACTORY_WEAR_SINK_COLUMNS: usize = 1;
pub(crate) const FACTORY_DURABILITY_PPM_MAX_U64: u64 = 1_000_000;
pub(crate) const FACTORY_SLOTS_MIN_U64: u64 = 1;
pub(crate) const FACTORY_SLOTS_MAX_U64: u64 = 65_535;
const FACTORY_DURABILITY_PPM_BASE_I64: i64 = 1_000_000;
const FACTORY_DEPRECIATION_REASON: &str = "depreciation_tick";

fn descriptor_hash_v1(domain_tag: &str, id: &str, version: &str) -> RuleHashV1 {
    let mut hasher = Sha256::new();
    hasher.update(b"oasis7/rule-descriptor/v1\0");
    hasher.update(domain_tag.as_bytes());
    hasher.update(b"\0");
    hasher.update(id.as_bytes());
    hasher.update(b"\0");
    hasher.update(version.as_bytes());
    hasher.finalize().into()
}

pub(crate) fn factory_wear_source_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: FACTORY_WEAR_V1_SOURCE_ID.to_owned(),
        version: FACTORY_WEAR_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: descriptor_hash_v1(
            "source:[built_at:u64,current_ppm:0..=1000000,maintenance:0..=i64::MAX,slots:1..=65535,jobs:0..=i64::MAX]",
            FACTORY_WEAR_V1_SOURCE_ID,
            FACTORY_WEAR_V1_DESCRIPTOR_VERSION,
        ),
    }
}

pub(crate) fn factory_wear_sink_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: FACTORY_WEAR_V1_SINK_ID.to_owned(),
        version: FACTORY_WEAR_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: descriptor_hash_v1(
            "sink:[loss_ppm:0..=1000000]",
            FACTORY_WEAR_V1_SINK_ID,
            FACTORY_WEAR_V1_DESCRIPTOR_VERSION,
        ),
    }
}

pub(crate) fn factory_wear_node_schema_descriptor_v1() -> RuleDescriptorRefV1 {
    RuleDescriptorRefV1 {
        id: FACTORY_WEAR_V1_NODE_SCHEMA_ID.to_owned(),
        version: FACTORY_WEAR_V1_DESCRIPTOR_VERSION.to_owned(),
        hash: descriptor_hash_v1(
            "node:[built_at,current_ppm,maintenance,slots,jobs]->[loss_ppm]",
            FACTORY_WEAR_V1_NODE_SCHEMA_ID,
            FACTORY_WEAR_V1_DESCRIPTOR_VERSION,
        ),
    }
}

/// Source column inclusive `(min, max)` bounds for `[built_at, current_ppm, maintenance, slots, jobs]`.
pub(crate) const fn factory_wear_source_column_ranges_v1()
-> [(u64, u64); FACTORY_WEAR_SOURCE_COLUMNS] {
    [
        (0, u64::MAX),
        (0, FACTORY_DURABILITY_PPM_MAX_U64),
        (0, i64::MAX as u64),
        (FACTORY_SLOTS_MIN_U64, FACTORY_SLOTS_MAX_U64),
        (0, i64::MAX as u64),
    ]
}

/// Node output column inclusive `(min, max)` bounds for `[loss_ppm]`.
pub(crate) const fn factory_wear_output_column_ranges_v1() -> [(u64, u64); FACTORY_WEAR_SINK_COLUMNS]
{
    [(0, FACTORY_DURABILITY_PPM_MAX_U64)]
}

/// Reference integer arithmetic matching `factory_wear_v1_template.rs` bit-for-bit.
pub(crate) fn compute_factory_wear_v1_loss_ppm(
    tick_time: u64,
    built_at: u64,
    current_ppm: u64,
    maintenance: u64,
    slots: u64,
    jobs: u64,
) -> Result<u64, PortError> {
    if current_ppm > FACTORY_DURABILITY_PPM_MAX_U64
        || !(FACTORY_SLOTS_MIN_U64..=FACTORY_SLOTS_MAX_U64).contains(&slots)
        || maintenance > i64::MAX as u64
        || jobs > i64::MAX as u64
    {
        return Err(PortError::InvalidData);
    }
    if built_at >= tick_time || current_ppm == 0 || maintenance == 0 {
        return Ok(0);
    }
    let base = (i128::from(maintenance) * 1_000).min(1_000_000);
    let util = ((i128::from(jobs) * 10_000) / i128::from(slots)).min(10_000);
    let raw_loss = (base * (10_000 + util)) / 10_000;
    Ok((raw_loss as u64).min(current_ppm))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FactoryWearPlanNodeConfig {
    pub system_id: String,
    pub instance_id: String,
    pub module_version: String,
    pub module_manifest_hash: RuleHashV1,
    pub wasm_hash: RuleHashV1,
    pub metering_schedule_hash: RuleHashV1,
    pub max_rows: u64,
    pub batch_limits: RuleBatchLimitsV1,
    pub plan_limits: RulePlanLimitsV1,
}

/// Construct the canonical 1-group, 1-node, 1-sink `RulePlanV1` for `factory-wear` v1.
pub(crate) fn build_factory_wear_v1_rule_plan(cfg: FactoryWearPlanNodeConfig) -> RulePlanV1 {
    let source = factory_wear_source_descriptor_v1();
    let sink = factory_wear_sink_descriptor_v1();
    let schema = factory_wear_node_schema_descriptor_v1();
    RulePlanV1 {
        limits: cfg.plan_limits,
        groups: vec![RuleGroupV1 {
            group_id: FACTORY_WEAR_V1_GROUP_ID.to_owned(),
            source,
            max_rows: cfg.max_rows,
            nodes: vec![RuleNodeV1 {
                node_id: FACTORY_WEAR_V1_NODE_ID.to_owned(),
                system_id: cfg.system_id,
                instance_id: cfg.instance_id,
                module_id: FACTORY_WEAR_V1_MODULE_ID.to_owned(),
                module_version: cfg.module_version,
                module_manifest_hash: cfg.module_manifest_hash,
                wasm_hash: cfg.wasm_hash,
                interface_version: FACTORY_WEAR_V1_INTERFACE_VERSION.to_owned(),
                metering_schedule_hash: cfg.metering_schedule_hash,
                schema,
                inputs: (0..FACTORY_WEAR_SOURCE_COLUMNS as u64)
                    .map(RuleInputRefV1::Source)
                    .collect(),
                batch_limits: cfg.batch_limits,
            }],
            sinks: vec![RuleSinkV1 {
                adapter: sink,
                inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
            }],
        }],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FactoryWearPlanExclusivityError {
    MissingFactoryWearGroup,
    MismatchedSourceAndSinkInGroup,
    DuplicateFactoryWearBinding,
    PrecededByFactoryOrWorkloadMutation,
}

/// Enforce `factory-wear` plan exclusivity invariants:
/// 1. Rejects plans that omit `factory-wear` (`MissingFactoryWearGroup`).
/// 2. Rejects partial source-without-sink or sink-without-source groups
///    (`MismatchedSourceAndSinkInGroup`).
/// 3. Rejects duplicate `factory-wear` groups or duplicate `factory-wear` sinks
///    (`DuplicateFactoryWearBinding`).
/// 4. Rejects any earlier group that mutates factories or active workload before
///    `factory-wear` freezes its prologue view (`PrecededByFactoryOrWorkloadMutation`).
pub(crate) fn validate_factory_wear_plan_exclusivity(
    plan: &RulePlanV1,
    earlier_group_mutates_factories_or_workload: impl Fn(&RuleGroupV1) -> bool,
) -> Result<usize, FactoryWearPlanExclusivityError> {
    let expected_source = factory_wear_source_descriptor_v1();
    let expected_sink = factory_wear_sink_descriptor_v1();
    let mut found_group_index: Option<usize> = None;

    for (idx, group) in plan.groups.iter().enumerate() {
        let is_fw_source =
            group.source == expected_source || group.source.id == FACTORY_WEAR_V1_SOURCE_ID;
        let fw_sink_count = group
            .sinks
            .iter()
            .filter(|s| s.adapter == expected_sink || s.adapter.id == FACTORY_WEAR_V1_SINK_ID)
            .count();

        if fw_sink_count > 1 {
            return Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding);
        }
        if is_fw_source != (fw_sink_count == 1) {
            return Err(FactoryWearPlanExclusivityError::MismatchedSourceAndSinkInGroup);
        }
        if is_fw_source {
            if group.source != expected_source
                || group.sinks.len() != 1
                || group.sinks[0].adapter != expected_sink
            {
                return Err(FactoryWearPlanExclusivityError::MismatchedSourceAndSinkInGroup);
            }
            if found_group_index.is_some() {
                return Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding);
            }
            found_group_index = Some(idx);
        } else if found_group_index.is_none() && earlier_group_mutates_factories_or_workload(group)
        {
            return Err(FactoryWearPlanExclusivityError::PrecededByFactoryOrWorkloadMutation);
        }
    }

    found_group_index.ok_or(FactoryWearPlanExclusivityError::MissingFactoryWearGroup)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FrozenFactoryWearRow {
    pub outer_key: String,
    pub factory_id: String,
    pub built_at: u64,
    pub current_ppm: u64,
    pub maintenance: u64,
    pub slots: u64,
    pub jobs: u64,
    pub site_wear_bps: u32,
    pub exempt: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct AppliedFactoryWearPrologue {
    pub original_events: Vec<WorldEvent>,
    pub routed_subscriber_calls: usize,
}

type WorkloadReader<'a> =
    dyn FnMut(&World, WorldTime) -> Result<BTreeMap<String, i64>, PortError> + 'a;

/// Host-owned `SourcePort` + `SinkPort` domain adapter for `factory-wear` v1.
///
/// Freezes a minimal read-only projection of factories + workload + spatial
/// site wear multipliers (without cloning `World`), preserves duplicate embedded
/// `factory_id` rows ordered by `(factory_id, outer_key)`, validates terminal
/// `[loss_ppm]` rows all-or-nothing, applies host-owned `site_wear_bps` scaling,
/// and stages `FactoryDurabilityChanged` bodies only for non-zero losses.
pub(crate) struct FactoryWearDomainAdapter<'a> {
    world: &'a World,
    tick_time: WorldTime,
    workload_reader: Option<Box<WorkloadReader<'a>>>,
    site_wear_overrides: Option<BTreeMap<String, u32>>,
    frozen_binding: Option<ExecutionBinding>,
    frozen_rows: Vec<FrozenFactoryWearRow>,
    staged: bool,
    staged_event_bodies: Vec<WorldEventBody>,
}

impl<'a> FactoryWearDomainAdapter<'a> {
    pub(crate) fn new(world: &'a World, tick_time: WorldTime) -> Self {
        Self {
            world,
            tick_time,
            workload_reader: None,
            site_wear_overrides: None,
            frozen_binding: None,
            frozen_rows: Vec::new(),
            staged: false,
            staged_event_bodies: Vec::new(),
        }
    }

    pub(crate) fn with_site_wear_overrides(
        world: &'a World,
        tick_time: WorldTime,
        overrides: BTreeMap<String, u32>,
    ) -> Self {
        Self {
            world,
            tick_time,
            workload_reader: None,
            site_wear_overrides: Some(overrides),
            frozen_binding: None,
            frozen_rows: Vec::new(),
            staged: false,
            staged_event_bodies: Vec::new(),
        }
    }

    pub(crate) fn with_paid_workload_and_site_wear_overrides(
        world: &'a World,
        tick_time: WorldTime,
        paid_jobs_by_id: BTreeMap<String, i64>,
        overrides: BTreeMap<String, u32>,
    ) -> Self {
        let mut jobs_slot = Some(paid_jobs_by_id);
        Self {
            world,
            tick_time,
            workload_reader: Some(Box::new(move |_, _| {
                jobs_slot.take().ok_or(PortError::Refused)
            })),
            site_wear_overrides: Some(overrides),
            frozen_binding: None,
            frozen_rows: Vec::new(),
            staged: false,
            staged_event_bodies: Vec::new(),
        }
    }

    pub(crate) fn with_workload_reader<F>(world: &'a World, tick_time: WorldTime, reader: F) -> Self
    where
        F: FnMut(&World, WorldTime) -> Result<BTreeMap<String, i64>, PortError> + 'a,
    {
        Self {
            world,
            tick_time,
            workload_reader: Some(Box::new(reader)),
            site_wear_overrides: None,
            frozen_binding: None,
            frozen_rows: Vec::new(),
            staged: false,
            staged_event_bodies: Vec::new(),
        }
    }

    pub(crate) fn frozen_rows(&self) -> &[FrozenFactoryWearRow] {
        &self.frozen_rows
    }

    pub(crate) fn is_staged(&self) -> bool {
        self.staged
    }

    fn is_ready_to_apply(&self) -> bool {
        self.staged || (self.frozen_binding.is_some() && self.frozen_rows.is_empty())
    }

    pub(crate) fn staged_event_bodies(&self) -> &[WorldEventBody] {
        &self.staged_event_bodies
    }

    pub(crate) fn into_staged(self) -> Result<StagedFactoryWearPrologue, PortError> {
        if !self.is_ready_to_apply() {
            return Err(PortError::Refused);
        }
        Ok(StagedFactoryWearPrologue {
            frozen_rows: self.frozen_rows,
            staged_event_bodies: self.staged_event_bodies,
        })
    }

    fn collect_active_jobs(&mut self) -> Result<BTreeMap<String, i64>, PortError> {
        if let Some(reader) = self.workload_reader.as_mut() {
            return reader(self.world, self.tick_time);
        }
        Ok(collect_active_jobs_by_embedded_factory_id(
            self.world,
            self.tick_time,
        ))
    }

    /// Apply all staged `FactoryDurabilityChanged` original events to a private
    /// disposable `World` candidate first (updating `WorldState`, raw-material
    /// ledger normalization when at least one event is emitted, and private
    /// `WorldJournal` entries with `caused_by = None`), and only THEN route the
    /// frozen original event slice `[orig_start..orig_end)` to module subscribers.
    pub(crate) fn apply_to_world_candidate(
        &self,
        candidate: &mut World,
        sandbox: Option<&mut dyn ModuleSandbox>,
    ) -> Result<AppliedFactoryWearPrologue, WorldError> {
        if !self.is_ready_to_apply() {
            return Err(WorldError::DistributedValidationFailed {
                reason: "factory-wear terminal rows have not been staged".to_owned(),
            });
        }
        apply_staged_bodies_to_world_candidate(&self.staged_event_bodies, candidate, sandbox)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StagedFactoryWearPrologue {
    frozen_rows: Vec<FrozenFactoryWearRow>,
    staged_event_bodies: Vec<WorldEventBody>,
}

impl StagedFactoryWearPrologue {
    pub(crate) fn frozen_rows(&self) -> &[FrozenFactoryWearRow] {
        &self.frozen_rows
    }

    pub(crate) fn staged_event_bodies(&self) -> &[WorldEventBody] {
        &self.staged_event_bodies
    }

    pub(crate) fn apply_to_world_candidate(
        &self,
        candidate: &mut World,
        sandbox: Option<&mut dyn ModuleSandbox>,
    ) -> Result<AppliedFactoryWearPrologue, WorldError> {
        apply_staged_bodies_to_world_candidate(&self.staged_event_bodies, candidate, sandbox)
    }
}

fn apply_staged_bodies_to_world_candidate(
    staged_event_bodies: &[WorldEventBody],
    candidate: &mut World,
    sandbox: Option<&mut dyn ModuleSandbox>,
) -> Result<AppliedFactoryWearPrologue, WorldError> {
    let orig_start = candidate.journal.events.len();
    let mut original_events = Vec::with_capacity(staged_event_bodies.len());
    for body in staged_event_bodies {
        candidate.append_event(body.clone(), None)?;
        if let Some(ev) = candidate.journal.events.last() {
            original_events.push(ev.clone());
        }
    }

    let mut routed_subscriber_calls = 0usize;
    if let Some(sb) = sandbox {
        for event in &original_events {
            routed_subscriber_calls = routed_subscriber_calls
                .saturating_add(candidate.route_event_to_modules(event, sb)?);
        }
    }

    debug_assert_eq!(
        orig_start + original_events.len(),
        orig_start + staged_event_bodies.len()
    );
    Ok(AppliedFactoryWearPrologue {
        original_events,
        routed_subscriber_calls,
    })
}

/// Aggregate active workload per embedded `factory_id` at `now`:
/// pending recipe jobs (including jobs maturing later in this tick) + eligible
/// `Producing` manufacturing orders, summed with `i64::saturating_add`.
pub(crate) fn collect_active_jobs_by_embedded_factory_id(
    world: &World,
    now: WorldTime,
) -> BTreeMap<String, i64> {
    let mut active_jobs_by_factory = BTreeMap::<String, i64>::new();
    for job in world.state.pending_recipe_jobs.values() {
        active_jobs_by_factory
            .entry(job.factory_id.clone())
            .and_modify(|count| *count = count.saturating_add(1))
            .or_insert(1);
    }
    world.add_manufacturing_factory_workload(&mut active_jobs_by_factory, now);
    active_jobs_by_factory
}

impl SourcePort for FactoryWearDomainAdapter<'_> {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        if self.frozen_binding.is_some() || self.staged {
            return Err(PortError::Refused);
        }
        if *source != factory_wear_source_descriptor_v1() {
            return Err(PortError::Refused);
        }
        if max_columns < FACTORY_WEAR_SOURCE_COLUMNS {
            return Err(PortError::Limit);
        }

        let factory_count = self.world.state.factories.len();
        if factory_count > max_rows {
            return Err(PortError::Limit);
        }

        let mut ordered: Vec<(&str, &crate::FactoryState)> = Vec::new();
        ordered
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        for (outer_key, factory) in &self.world.state.factories {
            ordered.push((outer_key.as_str(), factory));
        }
        // Deterministic `(embedded factory_id, outer map key)` ascending order;
        // duplicate embedded `factory_id` entries across distinct outer keys are
        // never merged.
        ordered.sort_by(|(lhs_outer, lhs_f), (rhs_outer, rhs_f)| {
            lhs_f
                .factory_id
                .cmp(&rhs_f.factory_id)
                .then_with(|| lhs_outer.cmp(rhs_outer))
        });

        let any_eligible = ordered.iter().any(|(_, factory)| {
            let current_ppm = factory
                .durability_ppm
                .clamp(0, FACTORY_DURABILITY_PPM_BASE_I64);
            let maintenance = factory.spec.maintenance_per_tick.max(0);
            factory.built_at < self.tick_time && current_ppm > 0 && maintenance > 0
        });

        // Native short-circuit rule: only query active workload when at least one
        // factory row passes `built_at < tick_time && current_ppm > 0 && maintenance > 0`.
        // If workload reading/metering fails, propagate the error immediately instead
        // of treating factories as idle.
        let active_jobs_map = if any_eligible {
            Some(self.collect_active_jobs()?)
        } else {
            None
        };

        let mut col_built_at = Vec::new();
        let mut col_current_ppm = Vec::new();
        let mut col_maintenance = Vec::new();
        let mut col_slots = Vec::new();
        let mut col_jobs = Vec::new();
        let mut meta_rows = Vec::new();
        col_built_at
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        col_current_ppm
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        col_maintenance
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        col_slots
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        col_jobs
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;
        meta_rows
            .try_reserve_exact(factory_count)
            .map_err(|_| PortError::Limit)?;

        let mut hot_spatial = if any_eligible && self.site_wear_overrides.is_none() {
            Some(
                crate::world::economy::factory_depreciation::HotSpatialWearSweep::new(
                    &self.world.state,
                ),
            )
        } else {
            None
        };

        for (outer_key, factory) in ordered {
            let built_at = factory.built_at;
            let current_ppm = factory
                .durability_ppm
                .clamp(0, FACTORY_DURABILITY_PPM_BASE_I64) as u64;
            let maintenance = factory.spec.maintenance_per_tick.max(0) as u64;
            let slots = u64::from(factory.spec.recipe_slots.max(1));
            let exempt = built_at >= self.tick_time || current_ppm == 0 || maintenance == 0;
            let (jobs, site_wear_bps) = if exempt {
                (0, 10_000)
            } else {
                let row_jobs = active_jobs_map
                    .as_ref()
                    .and_then(|map| map.get(factory.factory_id.as_str()).copied())
                    .unwrap_or(0)
                    .max(0) as u64;
                let wear = if let Some(overrides) = self.site_wear_overrides.as_ref() {
                    overrides
                        .get(factory.site_id.as_str())
                        .copied()
                        .unwrap_or(10_000)
                        .max(10_000)
                } else if let Some(sw) = hot_spatial.as_mut() {
                    sw.wear_bps(&factory.site_id, self.tick_time).max(10_000)
                } else {
                    10_000
                };
                (row_jobs, wear)
            };

            col_built_at.push(built_at);
            col_current_ppm.push(current_ppm);
            col_maintenance.push(maintenance);
            col_slots.push(slots);
            col_jobs.push(jobs);
            meta_rows.push(FrozenFactoryWearRow {
                outer_key: outer_key.to_owned(),
                factory_id: factory.factory_id.clone(),
                built_at,
                current_ppm,
                maintenance,
                slots,
                jobs,
                site_wear_bps,
                exempt,
            });
        }

        let frozen = FrozenRows::try_new(
            factory_count,
            vec![
                col_built_at,
                col_current_ppm,
                col_maintenance,
                col_slots,
                col_jobs,
            ],
            max_rows,
            max_columns,
        )?;
        self.frozen_binding = Some(*binding);
        self.frozen_rows = meta_rows;
        Ok(frozen)
    }
}

fn apply_host_site_wear_bps(guest_loss_ppm: u64, site_wear_bps: u32, current_ppm: u64) -> u64 {
    if guest_loss_ppm == 0 || site_wear_bps <= 10_000 {
        return guest_loss_ppm.min(current_ppm);
    }
    let scaled = (u128::from(guest_loss_ppm) * u128::from(site_wear_bps)).div_ceil(10_000);
    let clamped = scaled.clamp(
        u128::from(guest_loss_ppm),
        u128::from(FACTORY_DURABILITY_PPM_MAX_U64),
    ) as u64;
    clamped.min(current_ppm)
}

impl SinkPort for FactoryWearDomainAdapter<'_> {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        if self.staged || self.frozen_binding.as_ref() != Some(binding) {
            return Err(PortError::Refused);
        }
        if *sink != factory_wear_sink_descriptor_v1() {
            return Err(PortError::Refused);
        }
        if rows.column_count() != FACTORY_WEAR_SINK_COLUMNS
            || rows.row_count() != self.frozen_rows.len()
        {
            return Err(PortError::InvalidData);
        }
        let loss_col = rows.column(0).ok_or(PortError::InvalidData)?;

        // First pass: validate every row without truncating or clamping illegal
        // outputs, guaranteeing zero partial staged events on any error.
        let mut nonzero_count = 0usize;
        for (meta, &loss_ppm) in self.frozen_rows.iter().zip(loss_col.iter()) {
            if meta.exempt && loss_ppm != 0 {
                return Err(PortError::InvalidData);
            }
            if loss_ppm > meta.current_ppm {
                return Err(PortError::InvalidData);
            }
            if loss_ppm > 0 {
                nonzero_count += 1;
            }
        }

        let mut bodies = Vec::new();
        bodies
            .try_reserve_exact(nonzero_count)
            .map_err(|_| PortError::Limit)?;
        for (meta, &loss_ppm) in self.frozen_rows.iter().zip(loss_col.iter()) {
            let effective_loss_ppm =
                apply_host_site_wear_bps(loss_ppm, meta.site_wear_bps, meta.current_ppm);
            if effective_loss_ppm == 0 {
                continue;
            }
            let next_ppm = meta
                .current_ppm
                .checked_sub(effective_loss_ppm)
                .ok_or(PortError::InvalidData)?;
            bodies.push(WorldEventBody::Domain(
                DomainEvent::FactoryDurabilityChanged {
                    factory_id: meta.factory_id.clone(),
                    previous_durability_ppm: meta.current_ppm as i64,
                    durability_ppm: next_ppm as i64,
                    reason: FACTORY_DEPRECIATION_REASON.to_owned(),
                },
            ));
        }

        self.staged_event_bodies = bodies;
        self.staged = true;
        Ok(())
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "factory_wear_rule_adapter_tests.rs"]
mod tests;
