use std::cmp::Ordering;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

use super::distributed_dht::{DistributedDht, ProviderRecord};
use super::error::WorldError;
use super::provider_selection::ProviderSelectionPolicy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaMaintenancePolicy {
    pub target_replicas_per_blob: usize,
    pub max_repairs_per_round: usize,
    pub max_rebalances_per_round: usize,
    pub rebalance_source_load_min_per_mille: u16,
    pub rebalance_target_load_max_per_mille: u16,
}

impl Default for ReplicaMaintenancePolicy {
    fn default() -> Self {
        Self {
            target_replicas_per_blob: 3,
            max_repairs_per_round: 32,
            max_rebalances_per_round: 32,
            rebalance_source_load_min_per_mille: 850,
            rebalance_target_load_max_per_mille: 450,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplicaTransferKind {
    Repair,
    Rebalance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaTransferTask {
    pub kind: ReplicaTransferKind,
    pub content_hash: String,
    pub source_provider_id: String,
    pub target_provider_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplicaMaintenancePlan {
    pub repair_tasks: Vec<ReplicaTransferTask>,
    pub rebalance_tasks: Vec<ReplicaTransferTask>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaMaintenanceFailedTask {
    pub task: ReplicaTransferTask,
    pub error: WorldError,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplicaMaintenanceReport {
    pub attempted_tasks: usize,
    pub succeeded_tasks: usize,
    pub failed_tasks: Vec<ReplicaMaintenanceFailedTask>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaMaintenancePollingPolicy {
    pub poll_interval_ms: i64,
}

impl Default for ReplicaMaintenancePollingPolicy {
    fn default() -> Self {
        Self {
            poll_interval_ms: 60_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplicaMaintenancePollingState {
    pub last_polled_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaMaintenanceRoundResult {
    pub polled_at_ms: i64,
    pub plan: ReplicaMaintenancePlan,
    pub report: ReplicaMaintenanceReport,
}

pub trait ReplicaTransferExecutor {
    fn execute_transfer(
        &self,
        world_id: &str,
        task: &ReplicaTransferTask,
    ) -> Result<(), WorldError>;
}

pub fn execute_replica_maintenance_plan(
    dht: &impl DistributedDht,
    executor: &impl ReplicaTransferExecutor,
    world_id: &str,
    plan: &ReplicaMaintenancePlan,
) -> ReplicaMaintenanceReport {
    let mut report = ReplicaMaintenanceReport::default();

    for task in plan.repair_tasks.iter().chain(plan.rebalance_tasks.iter()) {
        report.attempted_tasks = report.attempted_tasks.saturating_add(1);
        match execute_replica_task(dht, executor, world_id, task) {
            Ok(()) => {
                report.succeeded_tasks = report.succeeded_tasks.saturating_add(1);
            }
            Err(error) => {
                report.failed_tasks.push(ReplicaMaintenanceFailedTask {
                    task: task.clone(),
                    error,
                });
            }
        }
    }

    report
}

#[expect(
    clippy::too_many_arguments,
    reason = "Public polling API keeps its established parameter list for caller compatibility"
)]
pub fn run_replica_maintenance_poll(
    dht: &impl DistributedDht,
    executor: &impl ReplicaTransferExecutor,
    world_id: &str,
    content_hashes: &[String],
    maintenance_policy: ReplicaMaintenancePolicy,
    polling_policy: ReplicaMaintenancePollingPolicy,
    state: &mut ReplicaMaintenancePollingState,
    now_ms: i64,
) -> Result<Option<ReplicaMaintenanceRoundResult>, WorldError> {
    validate_polling_policy(polling_policy)?;
    if !should_run_poll(
        state.last_polled_at_ms,
        now_ms,
        polling_policy.poll_interval_ms,
    ) {
        return Ok(None);
    }

    let plan = plan_replica_maintenance(dht, world_id, content_hashes, maintenance_policy)?;
    let report = execute_replica_maintenance_plan(dht, executor, world_id, &plan);
    state.last_polled_at_ms = Some(now_ms);
    Ok(Some(ReplicaMaintenanceRoundResult {
        polled_at_ms: now_ms,
        plan,
        report,
    }))
}

pub fn plan_replica_maintenance(
    dht: &impl DistributedDht,
    world_id: &str,
    content_hashes: &[String],
    policy: ReplicaMaintenancePolicy,
) -> Result<ReplicaMaintenancePlan, WorldError> {
    validate_policy(policy)?;

    let required_hashes = normalize_hashes(content_hashes);
    if required_hashes.is_empty() {
        return Err(WorldError::DistributedValidationFailed {
            reason: "replica maintenance requires at least one content hash".to_string(),
        });
    }

    let mut providers_by_hash: BTreeMap<String, Vec<ProviderRecord>> = BTreeMap::new();
    for content_hash in &required_hashes {
        let providers = dedupe_providers(dht.get_providers(world_id, content_hash)?);
        providers_by_hash.insert(content_hash.clone(), providers);
    }

    let mut plan = ReplicaMaintenancePlan::default();
    plan_repair_tasks(&providers_by_hash, policy, &mut plan);
    plan_rebalance_tasks(&providers_by_hash, policy, &mut plan);
    Ok(plan)
}

fn execute_replica_task(
    dht: &impl DistributedDht,
    executor: &impl ReplicaTransferExecutor,
    world_id: &str,
    task: &ReplicaTransferTask,
) -> Result<(), WorldError> {
    executor.execute_transfer(world_id, task)?;
    dht.publish_provider(world_id, &task.content_hash, &task.target_provider_id)?;
    Ok(())
}

fn validate_policy(policy: ReplicaMaintenancePolicy) -> Result<(), WorldError> {
    if policy.target_replicas_per_blob == 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "replica maintenance policy requires target_replicas_per_blob > 0".to_string(),
        });
    }
    Ok(())
}

fn validate_polling_policy(policy: ReplicaMaintenancePollingPolicy) -> Result<(), WorldError> {
    if policy.poll_interval_ms <= 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "replica maintenance polling policy requires poll_interval_ms > 0".to_string(),
        });
    }
    Ok(())
}

fn should_run_poll(last_polled_at_ms: Option<i64>, now_ms: i64, poll_interval_ms: i64) -> bool {
    match last_polled_at_ms {
        Some(last_polled_at_ms) => now_ms.saturating_sub(last_polled_at_ms) >= poll_interval_ms,
        None => true,
    }
}

fn plan_repair_tasks(
    providers_by_hash: &BTreeMap<String, Vec<ProviderRecord>>,
    policy: ReplicaMaintenancePolicy,
    plan: &mut ReplicaMaintenancePlan,
) {
    if policy.max_repairs_per_round == 0 {
        return;
    }

    let all_candidates = collect_global_candidates(providers_by_hash);
    let selector = ProviderSelectionPolicy::default();
    let full_selector = ProviderSelectionPolicy {
        max_candidates: 0,
        ..selector.clone()
    };
    let ranked_global_candidates =
        full_selector.rank_provider_refs(all_candidates.iter(), selection_now_ms(&all_candidates));

    for (content_hash, providers) in providers_by_hash {
        if plan.repair_tasks.len() >= policy.max_repairs_per_round {
            return;
        }

        let current_replica_count = providers.len();
        if current_replica_count >= policy.target_replicas_per_blob {
            continue;
        }

        let Some(source) = selector
            .rank_provider_refs(providers.iter(), selection_now_ms(providers))
            .into_iter()
            .next()
        else {
            plan.warnings.push(format!(
                "repair planning skipped for content_hash={content_hash}: no source provider"
            ));
            continue;
        };

        let mut selected_targets: BTreeSet<String> =
            providers.iter().map(|p| p.provider_id.clone()).collect();
        let needed = policy
            .target_replicas_per_blob
            .saturating_sub(current_replica_count);
        let mut produced = 0usize;
        let mut considered_candidates = 0usize;
        for target in &ranked_global_candidates {
            if produced >= needed || plan.repair_tasks.len() >= policy.max_repairs_per_round {
                break;
            }
            if selected_targets.contains(target.provider_id.as_str()) {
                continue;
            }
            if selector.max_candidates > 0 && considered_candidates >= selector.max_candidates {
                break;
            }
            considered_candidates = considered_candidates.saturating_add(1);
            if !selected_targets.insert(target.provider_id.clone()) {
                continue;
            }
            plan.repair_tasks.push(ReplicaTransferTask {
                kind: ReplicaTransferKind::Repair,
                content_hash: content_hash.clone(),
                source_provider_id: source.provider_id.clone(),
                target_provider_id: target.provider_id.clone(),
            });
            produced = produced.saturating_add(1);
        }

        if produced < needed {
            plan.warnings.push(format!(
                "repair planning insufficient targets for content_hash={content_hash}: needed={needed}, planned={produced}"
            ));
        }
    }
}

fn plan_rebalance_tasks(
    providers_by_hash: &BTreeMap<String, Vec<ProviderRecord>>,
    policy: ReplicaMaintenancePolicy,
    plan: &mut ReplicaMaintenancePlan,
) {
    if policy.max_rebalances_per_round == 0 {
        return;
    }

    let all_candidates = collect_global_candidates(providers_by_hash);
    let underloaded: Vec<&ProviderRecord> = all_candidates
        .iter()
        .filter(|record| {
            record
                .load_ratio_per_mille
                .map(|load| load <= policy.rebalance_target_load_max_per_mille)
                .unwrap_or(false)
        })
        .collect();

    let mut existing_tasks: BTreeSet<(String, String)> = plan
        .repair_tasks
        .iter()
        .map(|task| (task.content_hash.clone(), task.target_provider_id.clone()))
        .collect();

    for (content_hash, providers) in providers_by_hash {
        if plan.rebalance_tasks.len() >= policy.max_rebalances_per_round {
            return;
        }

        let source = providers
            .iter()
            .filter(|record| {
                record
                    .load_ratio_per_mille
                    .map(|load| load >= policy.rebalance_source_load_min_per_mille)
                    .unwrap_or(false)
            })
            .max_by(compare_rebalance_source);
        let Some(source) = source else {
            continue;
        };

        let occupied: BTreeSet<&str> = providers.iter().map(|p| p.provider_id.as_str()).collect();
        let target = underloaded
            .iter()
            .copied()
            .filter(|candidate| !occupied.contains(candidate.provider_id.as_str()))
            .min_by(compare_rebalance_target);
        let Some(target) = target else {
            continue;
        };

        let task_key = (content_hash.clone(), target.provider_id.clone());
        if existing_tasks.contains(&task_key) {
            continue;
        }

        existing_tasks.insert(task_key);
        plan.rebalance_tasks.push(ReplicaTransferTask {
            kind: ReplicaTransferKind::Rebalance,
            content_hash: content_hash.clone(),
            source_provider_id: source.provider_id.clone(),
            target_provider_id: target.provider_id.clone(),
        });
    }
}

fn compare_rebalance_source(left: &&ProviderRecord, right: &&ProviderRecord) -> Ordering {
    left.load_ratio_per_mille
        .unwrap_or(0)
        .cmp(&right.load_ratio_per_mille.unwrap_or(0))
        .then_with(|| left.last_seen_ms.cmp(&right.last_seen_ms))
        .then_with(|| right.provider_id.cmp(&left.provider_id))
}

fn compare_rebalance_target(left: &&ProviderRecord, right: &&ProviderRecord) -> Ordering {
    left.load_ratio_per_mille
        .unwrap_or(u16::MAX)
        .cmp(&right.load_ratio_per_mille.unwrap_or(u16::MAX))
        .then_with(|| right.last_seen_ms.cmp(&left.last_seen_ms))
        .then_with(|| left.provider_id.cmp(&right.provider_id))
}

fn collect_global_candidates(
    providers_by_hash: &BTreeMap<String, Vec<ProviderRecord>>,
) -> Vec<ProviderRecord> {
    let mut by_id: BTreeMap<String, ProviderRecord> = BTreeMap::new();
    for providers in providers_by_hash.values() {
        for record in providers {
            by_id
                .entry(record.provider_id.clone())
                .and_modify(|existing| {
                    if record.last_seen_ms > existing.last_seen_ms {
                        *existing = record.clone();
                    }
                })
                .or_insert_with(|| record.clone());
        }
    }
    by_id.into_values().collect()
}

fn dedupe_providers(providers: Vec<ProviderRecord>) -> Vec<ProviderRecord> {
    let mut by_id: BTreeMap<String, ProviderRecord> = BTreeMap::new();
    for record in providers {
        match by_id.entry(record.provider_id.clone()) {
            Entry::Occupied(mut entry) => {
                if record.last_seen_ms > entry.get().last_seen_ms {
                    *entry.get_mut() = record;
                }
            }
            Entry::Vacant(entry) => {
                entry.insert(record);
            }
        }
    }
    by_id.into_values().collect()
}

fn normalize_hashes(content_hashes: &[String]) -> Vec<String> {
    let mut set = BTreeSet::new();
    for content_hash in content_hashes {
        set.insert(content_hash.clone());
    }
    set.into_iter().collect()
}

fn selection_now_ms(providers: &[ProviderRecord]) -> i64 {
    providers
        .iter()
        .map(|record| record.last_seen_ms)
        .max()
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
