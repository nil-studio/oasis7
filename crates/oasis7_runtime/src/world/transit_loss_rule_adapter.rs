//! Governed `RulePlan` domain source/sink adapter and canonical single-node group
//! builder for `transit_loss_v1` (`#10362` M4 Wave 2, dark slice: `Active-Path-Impact: None`).
//!
//! Ownership split per `doc/world-runtime/design.md#runtime-rule-stage-contract`:
//! - The pure WASM guest (`module.rule_plan.transit_loss_v1`) receives only the 3 scalar
//!   columns `[amount, distance_km, loss_bps]` and returns `[loss_amount]`.
//! - The host owns post-FIFO due-job read-point enumeration (`job.ready_at <= tick_time`),
//!   deterministic `(ready_at, priority, job_id)` ascending ordering, strict input domain
//!   validation (`amount >= 0`, `distance_km >= 0`, `0 <= loss_bps <= 10_000`), all-or-nothing
//!   terminal validation (including exact V1 loss for every frozen row), exact
//!   `MaterialTransitCompleted` event construction, `LogisticsSlaMetrics` updates, and
//!   private candidate application before module subscription routing.

use oasis7_proto::memory_budget::ReservedValue;
use oasis7_wasm_abi::{
    ModuleSandbox,
    rule_plan::{
        RuleBatchLimitsV1, RuleDescriptorRefV1, RuleGroupV1, RuleHashV1, RuleInputRefV1,
        RuleNodeV1, RulePlanLimitsV1, RulePlanV1, RuleSinkV1,
    },
};
use oasis7_wasm_orchestrator::{ExecutionBinding, FrozenRows, PortError, SinkPort, SourcePort};
use oasis7_world_state::state::MaterialTransitJobState;
use sha2::{Digest, Sha256};

use crate::{
    DomainEvent, World, WorldError, WorldEvent, WorldEventBody, WorldTime,
    world::LogisticsSlaMetrics,
};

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

pub(crate) const TRANSIT_LOSS_V1_NODE_ID: &str = "transit_loss_v1";
pub(crate) const TRANSIT_LOSS_V1_INTERFACE_VERSION: &str = "wasm-1";
pub(crate) const TRANSIT_LOSS_SOURCE_COLUMNS: usize = 3;
pub(crate) const TRANSIT_LOSS_SINK_COLUMNS: usize = 1;
pub(crate) const TRANSIT_LOSS_BPS_MAX_U64: u64 = 10_000;

/// Source column inclusive `(min, max)` bounds for `[amount, distance_km, loss_bps]`.
pub(crate) const fn transit_loss_source_column_ranges_v1()
-> [(u64, u64); TRANSIT_LOSS_SOURCE_COLUMNS] {
    [
        (0, i64::MAX as u64),
        (0, i64::MAX as u64),
        (0, TRANSIT_LOSS_BPS_MAX_U64),
    ]
}

/// Node output column inclusive `(min, max)` bounds for `[loss_amount]`.
pub(crate) const fn transit_loss_output_column_ranges_v1() -> [(u64, u64); TRANSIT_LOSS_SINK_COLUMNS]
{
    [(0, i64::MAX as u64)]
}

/// Reference integer arithmetic matching `transit_loss_v1_template.rs` and native
/// `material_transit_loss_amount` bit-for-bit.
pub(crate) fn compute_transit_loss_v1_amount(
    amount: u64,
    distance_km: u64,
    loss_bps: u64,
) -> Result<u64, PortError> {
    if amount > i64::MAX as u64
        || distance_km > i64::MAX as u64
        || loss_bps > TRANSIT_LOSS_BPS_MAX_U64
    {
        return Err(PortError::InvalidData);
    }
    let loss = ((i128::from(amount)
        .saturating_mul(i128::from(distance_km))
        .saturating_mul(i128::from(loss_bps)))
        / 10_000)
        .clamp(0, i128::from(amount)) as u64;
    Ok(loss)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TransitLossPlanNodeConfig {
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

/// Construct the canonical 1-node, 1-sink `RuleGroupV1` for `transit_loss_v1`.
pub(crate) fn build_transit_loss_v1_group(cfg: &TransitLossPlanNodeConfig) -> RuleGroupV1 {
    RuleGroupV1 {
        group_id: TRANSIT_LOSS_V1_GROUP_ID.to_owned(),
        source: transit_loss_source_descriptor_v1(),
        max_rows: cfg.max_rows,
        nodes: vec![RuleNodeV1 {
            node_id: TRANSIT_LOSS_V1_NODE_ID.to_owned(),
            system_id: cfg.system_id.clone(),
            instance_id: cfg.instance_id.clone(),
            module_id: TRANSIT_LOSS_V1_MODULE_ID.to_owned(),
            module_version: cfg.module_version.clone(),
            module_manifest_hash: cfg.module_manifest_hash,
            wasm_hash: cfg.wasm_hash,
            interface_version: TRANSIT_LOSS_V1_INTERFACE_VERSION.to_owned(),
            metering_schedule_hash: cfg.metering_schedule_hash,
            schema: transit_loss_node_schema_descriptor_v1(),
            inputs: vec![
                RuleInputRefV1::Source(0),
                RuleInputRefV1::Source(1),
                RuleInputRefV1::Source(2),
            ],
            batch_limits: cfg.batch_limits.clone(),
        }],
        sinks: vec![RuleSinkV1 {
            adapter: transit_loss_sink_descriptor_v1(),
            inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
        }],
    }
}

/// Construct a standalone 1-group `RulePlanV1` for `transit_loss_v1`.
pub(crate) fn build_transit_loss_v1_rule_plan(cfg: TransitLossPlanNodeConfig) -> RulePlanV1 {
    let group = build_transit_loss_v1_group(&cfg);
    RulePlanV1 {
        limits: cfg.plan_limits,
        groups: vec![group],
    }
}

/// Staged post-FIFO transit-loss completion events and updated SLA metrics ready
/// for atomic candidate application.
#[derive(Debug, Clone)]
pub(crate) struct StagedTransitLossPostFifo {
    staged_event_bodies: Vec<WorldEventBody>,
    logistics_sla_metrics: LogisticsSlaMetrics,
}

impl StagedTransitLossPostFifo {
    pub(crate) fn staged_event_bodies(&self) -> &[WorldEventBody] {
        &self.staged_event_bodies
    }

    pub(crate) fn logistics_sla_metrics(&self) -> &LogisticsSlaMetrics {
        &self.logistics_sla_metrics
    }

    /// Apply all staged `MaterialTransitCompleted` events to `world` and route
    /// them to subscribers when `sandbox` is provided.
    pub(crate) fn apply_to_world_candidate(
        self,
        world: &mut World,
        sandbox: Option<&mut dyn ModuleSandbox>,
    ) -> Result<Vec<WorldEvent>, WorldError> {
        let mut original_events = Vec::with_capacity(self.staged_event_bodies.len());
        for body in self.staged_event_bodies {
            world.append_event(body, None)?;
            if let Some(ev) = world.journal.events.last() {
                original_events.push(ev.clone());
            }
        }
        world.set_logistics_sla_metrics(self.logistics_sla_metrics);
        if let Some(sb) = sandbox {
            for event in &original_events {
                let _ = world.route_event_to_modules(event, sb)?;
            }
        }
        Ok(original_events)
    }
}

/// Ordinary execution can borrow from the immutable World. The paged
/// candidate is mutable between calls, so its paid snapshot owns each row.
type PaidTransitJobs = ReservedValue<Vec<MaterialTransitJobState>>;

enum FrozenTransitJobs<'a> {
    Borrowed(Vec<&'a MaterialTransitJobState>),
    Paid(PaidTransitJobs),
}

impl FrozenTransitJobs<'_> {
    fn len(&self) -> usize {
        match self {
            Self::Borrowed(jobs) => jobs.len(),
            Self::Paid(jobs) => jobs.len(),
        }
    }

    fn iter(&self) -> impl Iterator<Item = &MaterialTransitJobState> {
        (0..self.len()).map(move |i| match self {
            Self::Borrowed(jobs) => jobs[i],
            Self::Paid(jobs) => &jobs[i],
        })
    }
}

/// Host-owned `SourcePort` + `SinkPort` domain adapter for `transit_loss_v1`.
pub(crate) struct TransitLossDomainAdapter<'a> {
    world: &'a World,
    tick_time: WorldTime,
    frozen_binding: Option<ExecutionBinding>,
    frozen_jobs: FrozenTransitJobs<'a>,
    staged: bool,
    staged_event_bodies: Vec<WorldEventBody>,
    staged_sla_metrics: Option<LogisticsSlaMetrics>,
}

impl<'a> TransitLossDomainAdapter<'a> {
    pub(crate) fn new(world: &'a World, tick_time: WorldTime) -> Self {
        Self {
            world,
            tick_time,
            frozen_binding: None,
            frozen_jobs: FrozenTransitJobs::Borrowed(Vec::new()),
            staged: false,
            staged_event_bodies: Vec::new(),
            staged_sla_metrics: None,
        }
    }

    pub(crate) fn frozen_job_count(&self) -> usize {
        self.frozen_jobs.len()
    }

    pub(crate) fn is_staged(&self) -> bool {
        self.staged
    }

    fn is_ready_to_apply(&self) -> bool {
        self.staged || (self.frozen_binding.is_some() && self.frozen_jobs.len() == 0)
    }

    pub(crate) fn staged_event_bodies(&self) -> &[WorldEventBody] {
        &self.staged_event_bodies
    }

    pub(crate) fn into_staged(self) -> Result<StagedTransitLossPostFifo, PortError> {
        if !self.is_ready_to_apply() {
            return Err(PortError::Refused);
        }
        let metrics = self
            .staged_sla_metrics
            .unwrap_or_else(|| self.world.logistics_sla_metrics.clone());
        Ok(StagedTransitLossPostFifo {
            staged_event_bodies: self.staged_event_bodies,
            logistics_sla_metrics: metrics,
        })
    }
}

impl<'a> SourcePort for TransitLossDomainAdapter<'a> {
    fn freeze(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        self.check_source(source, max_columns)?;

        // Keep only references into this immutable read point. Bound the
        // collection before each allocation, even for a huge pending set.
        let mut due_jobs: Vec<&'a MaterialTransitJobState> = Vec::new();
        for job in self.world.state.pending_material_transits.values() {
            if job.ready_at > self.tick_time {
                continue;
            }
            let n = due_jobs.len();
            if n == max_rows {
                return Err(PortError::Limit);
            }
            if n == due_jobs.capacity() {
                let growth = n.max(4).min(max_rows - n);
                due_jobs
                    .try_reserve_exact(growth)
                    .map_err(|_| PortError::Limit)?;
            }
            due_jobs.push(job);
        }
        // Job IDs break ties within an admitted read point. No sort scratch.
        due_jobs.sort_unstable_by_key(|job| (job.ready_at, job.priority, job.job_id));
        self.freeze_ordered(
            binding,
            FrozenTransitJobs::Borrowed(due_jobs),
            max_rows,
            max_columns,
        )
    }
}

impl<'a> TransitLossDomainAdapter<'a> {
    fn check_source(
        &self,
        source: &RuleDescriptorRefV1,
        max_columns: usize,
    ) -> Result<(), PortError> {
        if self.frozen_binding.is_some() || *source != transit_loss_source_descriptor_v1() {
            return Err(PortError::Refused);
        }
        if max_columns < TRANSIT_LOSS_SOURCE_COLUMNS {
            return Err(PortError::Limit);
        }
        Ok(())
    }

    pub(in crate::world) fn freeze_paged(
        &mut self,
        binding: &ExecutionBinding,
        source: &RuleDescriptorRefV1,
        max_rows: usize,
        max_columns: usize,
        load: impl FnOnce() -> Result<PaidTransitJobs, PortError>,
    ) -> Result<FrozenRows, PortError> {
        self.check_source(source, max_columns)?;
        self.freeze_ordered(
            binding,
            FrozenTransitJobs::Paid(load()?),
            max_rows,
            max_columns,
        )
    }

    fn freeze_ordered(
        &mut self,
        binding: &ExecutionBinding,
        due_jobs: FrozenTransitJobs<'a>,
        max_rows: usize,
        max_columns: usize,
    ) -> Result<FrozenRows, PortError> {
        let row_count = due_jobs.len();

        let mut col_amount = Vec::new();
        let mut col_distance_km = Vec::new();
        let mut col_loss_bps = Vec::new();
        col_amount
            .try_reserve_exact(row_count)
            .map_err(|_| PortError::Limit)?;
        col_distance_km
            .try_reserve_exact(row_count)
            .map_err(|_| PortError::Limit)?;
        col_loss_bps
            .try_reserve_exact(row_count)
            .map_err(|_| PortError::Limit)?;

        for job in due_jobs.iter() {
            if job.amount < 0
                || job.distance_km < 0
                || !(0..=TRANSIT_LOSS_BPS_MAX_U64 as i64).contains(&job.loss_bps)
            {
                return Err(PortError::InvalidData);
            }
            col_amount.push(job.amount as u64);
            col_distance_km.push(job.distance_km as u64);
            col_loss_bps.push(job.loss_bps as u64);
        }

        let frozen = FrozenRows::try_new(
            row_count,
            vec![col_amount, col_distance_km, col_loss_bps],
            max_rows,
            max_columns,
        )?;
        self.frozen_binding = Some(*binding);
        self.frozen_jobs = due_jobs;
        Ok(frozen)
    }
}

impl SinkPort for TransitLossDomainAdapter<'_> {
    fn stage(
        &mut self,
        binding: &ExecutionBinding,
        sink: &RuleDescriptorRefV1,
        rows: &FrozenRows,
    ) -> Result<(), PortError> {
        if self.staged || self.frozen_binding.as_ref() != Some(binding) {
            return Err(PortError::Refused);
        }
        if *sink != transit_loss_sink_descriptor_v1() {
            return Err(PortError::Refused);
        }
        if rows.column_count() != TRANSIT_LOSS_SINK_COLUMNS
            || rows.row_count() != self.frozen_jobs.len()
        {
            return Err(PortError::InvalidData);
        }
        let loss_col = rows.column(0).ok_or(PortError::InvalidData)?;

        // Pass 1: validate every row without silent clamping, guaranteeing zero
        // partial staged events or SLA updates on any invalid guest output.
        for (job, &loss_u64) in self.frozen_jobs.iter().zip(loss_col.iter()) {
            let max_loss = u64::try_from(job.amount).map_err(|_| PortError::InvalidData)?;
            // A value can be in range yet belong to another row or use
            // aggregate rounding. Reject it before constructing any event.
            let expected = compute_transit_loss_v1_amount(
                max_loss,
                job.distance_km as u64,
                job.loss_bps as u64,
            )?;
            if loss_u64 != expected {
                return Err(PortError::InvalidData);
            }
        }

        // Pass 2: construct exact `MaterialTransitCompleted` bodies and updated SLA metrics.
        let mut bodies = Vec::new();
        bodies
            .try_reserve_exact(self.frozen_jobs.len())
            .map_err(|_| PortError::Limit)?;
        let mut metrics = self.world.logistics_sla_metrics.clone();

        for (job, &loss_u64) in self.frozen_jobs.iter().zip(loss_col.iter()) {
            let loss_amount = i64::try_from(loss_u64).map_err(|_| PortError::InvalidData)?;
            let received_amount = job
                .amount
                .checked_sub(loss_amount)
                .ok_or(PortError::InvalidData)?;
            metrics.record_completion(job.ready_at, self.tick_time, job.priority);
            bodies.push(WorldEventBody::Domain(
                DomainEvent::MaterialTransitCompleted {
                    job_id: job.job_id,
                    requester_agent_id: job.requester_agent_id.clone(),
                    from_ledger: job.from_ledger.clone(),
                    to_ledger: job.to_ledger.clone(),
                    kind: job.kind.clone(),
                    sent_amount: job.amount,
                    received_amount,
                    loss_amount,
                    distance_km: job.distance_km,
                    priority: job.priority,
                    route_id: job.route_id.clone(),
                    path_id: job.path_id.clone(),
                    route_ids: job.route_ids.clone(),
                    tariff_electricity_total: job.tariff_electricity_total,
                    reroute_count: job.reroute_count,
                },
            ));
        }

        self.staged_event_bodies = bodies;
        self.staged_sla_metrics = Some(metrics);
        self.staged = true;
        Ok(())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/transit_loss_rule_adapter_tests.rs"]
pub(in crate::world) mod tests;
