use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::BTreeMap;

const DEFAULT_WEIGHT_COMPUTE: f64 = 0.45;
const DEFAULT_WEIGHT_STORAGE: f64 = 0.35;
const DEFAULT_WEIGHT_UPTIME: f64 = 0.10;
const DEFAULT_WEIGHT_RELIABILITY: f64 = 0.10;
const DEFAULT_MIN_UPTIME_CHALLENGE_PASS_RATIO: f64 = 0.85;
const DEFAULT_MIN_STORAGE_CHALLENGE_PASS_RATIO: f64 = 0.85;
const DEFAULT_MIN_STORAGE_CHALLENGE_CHECKS: u64 = 1;
const BYTES_PER_GIB: f64 = 1024.0 * 1024.0 * 1024.0;

/// Node points settlement configuration.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodePointsConfig {
    pub epoch_duration_seconds: u64,
    pub epoch_pool_points: u64,
    pub storage_pool_points: u64,
    pub min_self_sim_compute_units: u64,
    pub min_uptime_challenge_pass_ratio: f64,
    pub min_storage_challenge_pass_ratio: f64,
    pub min_storage_challenge_checks: u64,
    pub max_rewardable_storage_to_staked_ratio: f64,
    pub delegated_compute_multiplier: f64,
    pub maintenance_compute_multiplier: f64,
    pub weight_compute: f64,
    pub weight_storage: f64,
    pub weight_uptime: f64,
    pub weight_reliability: f64,
    pub obligation_penalty_points: f64,
}

impl Default for NodePointsConfig {
    fn default() -> Self {
        Self {
            epoch_duration_seconds: 3600,
            epoch_pool_points: 1000,
            storage_pool_points: 0,
            min_self_sim_compute_units: 1,
            min_uptime_challenge_pass_ratio: DEFAULT_MIN_UPTIME_CHALLENGE_PASS_RATIO,
            min_storage_challenge_pass_ratio: DEFAULT_MIN_STORAGE_CHALLENGE_PASS_RATIO,
            min_storage_challenge_checks: DEFAULT_MIN_STORAGE_CHALLENGE_CHECKS,
            max_rewardable_storage_to_staked_ratio: 0.0,
            delegated_compute_multiplier: 1.0,
            maintenance_compute_multiplier: 1.2,
            weight_compute: DEFAULT_WEIGHT_COMPUTE,
            weight_storage: DEFAULT_WEIGHT_STORAGE,
            weight_uptime: DEFAULT_WEIGHT_UPTIME,
            weight_reliability: DEFAULT_WEIGHT_RELIABILITY,
            obligation_penalty_points: 5.0,
        }
    }
}

fn sanitize_non_negative(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

fn ensure_finite_scalar(name: &str, value: f64) -> Result<f64, NodePointsError> {
    if !value.is_finite() {
        return Err(NodePointsError {
            reason: format!("non-finite {name}: {value}"),
        });
    }
    Ok(value)
}

impl NodePointsConfig {
    fn validate_finite_parameters(&self) -> Result<(), NodePointsError> {
        ensure_finite_scalar("weight_compute", self.weight_compute)?;
        ensure_finite_scalar("weight_storage", self.weight_storage)?;
        ensure_finite_scalar("weight_uptime", self.weight_uptime)?;
        ensure_finite_scalar("weight_reliability", self.weight_reliability)?;
        ensure_finite_scalar(
            "delegated_compute_multiplier",
            self.delegated_compute_multiplier,
        )?;
        ensure_finite_scalar(
            "maintenance_compute_multiplier",
            self.maintenance_compute_multiplier,
        )?;
        ensure_finite_scalar("obligation_penalty_points", self.obligation_penalty_points)?;
        Ok(())
    }

    fn normalized_weights(&self) -> (f64, f64, f64, f64) {
        let wc = sanitize_non_negative(self.weight_compute);
        let ws = if self.storage_pool_points > 0 {
            0.0
        } else {
            sanitize_non_negative(self.weight_storage)
        };
        let wu = sanitize_non_negative(self.weight_uptime);
        let wr = sanitize_non_negative(self.weight_reliability);
        let sum = wc + ws + wu + wr;
        if !sum.is_finite() || sum <= f64::EPSILON {
            return (
                DEFAULT_WEIGHT_COMPUTE,
                DEFAULT_WEIGHT_STORAGE,
                DEFAULT_WEIGHT_UPTIME,
                DEFAULT_WEIGHT_RELIABILITY,
            );
        }
        (wc / sum, ws / sum, wu / sum, wr / sum)
    }
}

/// A node contribution sample collected within one epoch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeContributionSample {
    pub node_id: String,
    pub self_sim_compute_units: u64,
    pub delegated_sim_compute_units: u64,
    pub world_maintenance_compute_units: u64,
    pub effective_storage_bytes: u64,
    pub uptime_seconds: u64,
    pub uptime_valid_checks: u64,
    pub uptime_total_checks: u64,
    pub storage_valid_checks: u64,
    pub storage_total_checks: u64,
    pub staked_storage_bytes: u64,
    pub verify_pass_ratio: f64,
    pub availability_ratio: f64,
    pub explicit_penalty_points: f64,
}

pub use oasis7_agent_api::world_action::NodeSettlement;

pub use oasis7_agent_api::world_action::EpochSettlementReport;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodePointsError {
    pub reason: String,
}

impl std::fmt::Display for NodePointsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.reason.as_str())
    }
}

impl std::error::Error for NodePointsError {}

/// Serializable snapshot for restoring a node points ledger.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodePointsLedgerSnapshot {
    pub config: NodePointsConfig,
    pub epoch_index: u64,
    pub cumulative_points: BTreeMap<String, u64>,
}

#[derive(Debug, Clone)]
struct RemainderEntry {
    settlement_index: usize,
    node_id: String,
    fractional: f64,
}

/// In-memory node points ledger.
#[derive(Debug, Clone)]
pub struct NodePointsLedger {
    config: NodePointsConfig,
    epoch_index: u64,
    cumulative_points: BTreeMap<String, u64>,
}

impl NodePointsLedger {
    pub fn new(config: NodePointsConfig) -> Self {
        Self {
            config,
            epoch_index: 0,
            cumulative_points: BTreeMap::new(),
        }
    }

    pub fn from_snapshot(snapshot: NodePointsLedgerSnapshot) -> Self {
        Self {
            config: snapshot.config,
            epoch_index: snapshot.epoch_index,
            cumulative_points: snapshot.cumulative_points,
        }
    }

    pub fn config(&self) -> &NodePointsConfig {
        &self.config
    }

    pub fn epoch_index(&self) -> u64 {
        self.epoch_index
    }

    pub fn cumulative_points(&self, node_id: &str) -> u64 {
        *self.cumulative_points.get(node_id).unwrap_or(&0)
    }

    pub fn snapshot(&self) -> NodePointsLedgerSnapshot {
        NodePointsLedgerSnapshot {
            config: self.config.clone(),
            epoch_index: self.epoch_index,
            cumulative_points: self.cumulative_points.clone(),
        }
    }

    pub fn settle_epoch(
        &mut self,
        samples: &[NodeContributionSample],
    ) -> Result<EpochSettlementReport, NodePointsError> {
        self.config.validate_finite_parameters()?;
        for sample in samples {
            ensure_finite_scalar("explicit_penalty_points", sample.explicit_penalty_points)?;
        }
        let mut settlements = samples
            .iter()
            .map(|sample| self.build_settlement(sample))
            .collect::<Vec<_>>();
        let distributed_points = allocate_awards_for_score(
            self.config.epoch_pool_points,
            &mut settlements,
            settlement_total_score,
            settlement_main_award_mut,
        )?;
        let storage_distributed_points = allocate_awards_for_score(
            self.config.storage_pool_points,
            &mut settlements,
            settlement_storage_reward_score,
            settlement_storage_award_mut,
        )?;

        let mut cumulative_updates = Vec::with_capacity(settlements.len());

        for settlement in &mut settlements {
            settlement.awarded_points = settlement
                .main_awarded_points
                .checked_add(settlement.storage_awarded_points)
                .ok_or_else(|| NodePointsError {
                    reason: format!(
                        "awarded points overflow for {}: main={} storage={}",
                        settlement.node_id,
                        settlement.main_awarded_points,
                        settlement.storage_awarded_points
                    ),
                })?;
            let current = self.cumulative_points(settlement.node_id.as_str());
            let next = current
                .checked_add(settlement.awarded_points)
                .ok_or_else(|| NodePointsError {
                    reason: format!(
                        "cumulative points overflow for {}: current={} delta={}",
                        settlement.node_id, current, settlement.awarded_points
                    ),
                })?;
            settlement.cumulative_points = next;
            cumulative_updates.push((settlement.node_id.clone(), next));
        }

        let total_distributed_points = distributed_points
            .checked_add(storage_distributed_points)
            .ok_or_else(|| NodePointsError {
            reason: format!(
                "total distributed points overflow: main={} storage={}",
                distributed_points, storage_distributed_points
            ),
        })?;
        let next_epoch_index = self
            .epoch_index
            .checked_add(1)
            .ok_or_else(|| NodePointsError {
                reason: format!("epoch index overflow at {}", self.epoch_index),
            })?;

        let report = EpochSettlementReport {
            epoch_index: self.epoch_index,
            pool_points: self.config.epoch_pool_points,
            storage_pool_points: self.config.storage_pool_points,
            distributed_points,
            storage_distributed_points,
            total_distributed_points,
            settlements,
        };

        for (node_id, next) in cumulative_updates {
            self.cumulative_points.insert(node_id, next);
        }
        self.epoch_index = next_epoch_index;

        Ok(report)
    }

    fn build_settlement(&self, sample: &NodeContributionSample) -> NodeSettlement {
        let verify_pass_ratio = clamp_ratio(sample.verify_pass_ratio);
        let availability_ratio = clamp_ratio(sample.availability_ratio);
        let compute_units = sample.delegated_sim_compute_units as f64
            * self.config.delegated_compute_multiplier.max(0.0)
            + sample.world_maintenance_compute_units as f64
                * self.config.maintenance_compute_multiplier.max(0.0);
        let compute_score = compute_units.max(0.0) * verify_pass_ratio;

        let storage_gib = sample.effective_storage_bytes as f64 / BYTES_PER_GIB;
        let storage_score = storage_gib.max(0.0).sqrt() * availability_ratio;
        let (rewardable_storage_bytes, storage_reward_score) =
            self.storage_reward_score(sample, availability_ratio);

        let raw_uptime_ratio = self.raw_uptime_ratio(sample);
        let uptime_score = normalize_ratio_with_threshold(
            raw_uptime_ratio,
            clamp_ratio(self.config.min_uptime_challenge_pass_ratio),
        );

        let reliability_score = (verify_pass_ratio + availability_ratio) / 2.0;
        let obligation_met =
            sample.self_sim_compute_units >= self.config.min_self_sim_compute_units;
        let mut penalty_score = sample.explicit_penalty_points.max(0.0);
        if !obligation_met {
            penalty_score += self.config.obligation_penalty_points.max(0.0);
        }

        let (weight_compute, weight_storage, weight_uptime, weight_reliability) =
            self.config.normalized_weights();
        let total_score = (weight_compute * compute_score
            + weight_storage * storage_score
            + weight_uptime * uptime_score
            + weight_reliability * reliability_score
            - penalty_score)
            .max(0.0);

        NodeSettlement {
            node_id: sample.node_id.clone(),
            obligation_met,
            compute_score,
            storage_score,
            uptime_score,
            reliability_score,
            storage_reward_score,
            rewardable_storage_bytes,
            penalty_score,
            total_score,
            main_awarded_points: 0,
            storage_awarded_points: 0,
            awarded_points: 0,
            cumulative_points: 0,
        }
    }

    fn raw_uptime_ratio(&self, sample: &NodeContributionSample) -> f64 {
        if sample.uptime_total_checks > 0 {
            return (sample.uptime_valid_checks as f64 / sample.uptime_total_checks as f64)
                .clamp(0.0, 1.0);
        }
        if self.config.epoch_duration_seconds == 0 {
            return 0.0;
        }
        (sample.uptime_seconds as f64 / self.config.epoch_duration_seconds as f64).clamp(0.0, 1.0)
    }

    fn storage_reward_score(
        &self,
        sample: &NodeContributionSample,
        availability_ratio: f64,
    ) -> (u64, f64) {
        let rewardable_storage_bytes = self.rewardable_storage_bytes(sample);
        if rewardable_storage_bytes == 0 {
            return (0, 0.0);
        }
        if sample.storage_total_checks < self.config.min_storage_challenge_checks {
            return (rewardable_storage_bytes, 0.0);
        }

        let raw_storage_pass_ratio = self.raw_storage_challenge_pass_ratio(sample);
        let normalized_pass_ratio = normalize_ratio_with_threshold(
            raw_storage_pass_ratio,
            clamp_ratio(self.config.min_storage_challenge_pass_ratio),
        );
        if normalized_pass_ratio <= 0.0 {
            return (rewardable_storage_bytes, 0.0);
        }

        let rewardable_storage_gib = rewardable_storage_bytes as f64 / BYTES_PER_GIB;
        let storage_reward_score =
            rewardable_storage_gib.sqrt() * normalized_pass_ratio * availability_ratio;
        (rewardable_storage_bytes, storage_reward_score.max(0.0))
    }

    fn raw_storage_challenge_pass_ratio(&self, sample: &NodeContributionSample) -> f64 {
        if sample.storage_total_checks == 0 {
            return 0.0;
        }
        (sample.storage_valid_checks as f64 / sample.storage_total_checks as f64).clamp(0.0, 1.0)
    }

    fn rewardable_storage_bytes(&self, sample: &NodeContributionSample) -> u64 {
        let mut rewardable_storage_bytes = sample.effective_storage_bytes;
        let ratio = self.config.max_rewardable_storage_to_staked_ratio;
        if !ratio.is_finite() || ratio <= 0.0 {
            return rewardable_storage_bytes;
        }
        if sample.staked_storage_bytes == 0 {
            return 0;
        }

        let staked_cap = (sample.staked_storage_bytes as f64 * ratio).floor();
        if !staked_cap.is_finite() || staked_cap <= 0.0 {
            return 0;
        }
        let staked_cap = staked_cap.min(u64::MAX as f64) as u64;
        rewardable_storage_bytes = rewardable_storage_bytes.min(staked_cap);
        rewardable_storage_bytes
    }
}

impl Default for NodePointsLedger {
    fn default() -> Self {
        Self::new(NodePointsConfig::default())
    }
}

fn settlement_total_score(settlement: &NodeSettlement) -> f64 {
    settlement.total_score
}

fn settlement_storage_reward_score(settlement: &NodeSettlement) -> f64 {
    settlement.storage_reward_score
}

fn settlement_main_award_mut(settlement: &mut NodeSettlement) -> &mut u64 {
    &mut settlement.main_awarded_points
}

fn settlement_storage_award_mut(settlement: &mut NodeSettlement) -> &mut u64 {
    &mut settlement.storage_awarded_points
}

fn allocate_awards_for_score(
    pool_points: u64,
    settlements: &mut [NodeSettlement],
    score_of: fn(&NodeSettlement) -> f64,
    award_mut: for<'a> fn(&'a mut NodeSettlement) -> &'a mut u64,
) -> Result<u64, NodePointsError> {
    for settlement in settlements.iter_mut() {
        *award_mut(settlement) = 0;
    }
    if pool_points == 0 || settlements.is_empty() {
        return Ok(0);
    }

    let mut max_score = 0.0_f64;
    let mut total_score = 0.0_f64;
    for settlement in settlements.iter() {
        let raw_score = score_of(settlement);
        ensure_finite_scalar("settlement_score", raw_score)?;
        let score = raw_score.max(0.0);
        max_score = max_score.max(score);
        total_score += score;
    }
    if max_score <= f64::EPSILON || (total_score.is_finite() && total_score <= f64::EPSILON) {
        return Ok(0);
    }
    let norm_total_score = (!total_score.is_finite()).then(|| {
        settlements
            .iter()
            .map(|s| score_of(s).max(0.0) / max_score)
            .sum::<f64>()
    });

    let mut distributed = 0u64;
    let mut remainders = Vec::with_capacity(settlements.len());

    for (index, settlement) in settlements.iter_mut().enumerate() {
        let score = score_of(settlement).max(0.0);
        if score <= 0.0 {
            remainders.push(RemainderEntry {
                settlement_index: index,
                node_id: settlement.node_id.clone(),
                fractional: 0.0,
            });
            continue;
        }

        let exact_points = if let Some(norm_total) = norm_total_score {
            if !norm_total.is_finite() || norm_total <= f64::EPSILON {
                return Err(NodePointsError {
                    reason: format!(
                        "non-finite or zero normalized score total for {}: {norm_total}",
                        settlement.node_id
                    ),
                });
            }
            (pool_points as f64) * ((score / max_score) / norm_total)
        } else {
            let product = (pool_points as f64) * score;
            if product.is_finite() {
                product / total_score
            } else {
                (pool_points as f64) * (score / total_score)
            }
        };
        if !exact_points.is_finite() || exact_points < 0.0 {
            return Err(NodePointsError {
                reason: format!(
                    "non-finite or negative exact_points for {}: {exact_points}",
                    settlement.node_id
                ),
            });
        }
        let raw_floor = if exact_points >= (u64::MAX as f64) {
            u64::MAX
        } else {
            exact_points.floor() as u64
        };
        let floor_points = raw_floor.min(pool_points.saturating_sub(distributed));
        *award_mut(settlement) = floor_points;
        distributed = distributed
            .checked_add(floor_points)
            .ok_or_else(|| NodePointsError {
                reason: format!(
                    "award distribution overflow for {}: distributed={} floor_points={}",
                    settlement.node_id, distributed, floor_points
                ),
            })?;
        remainders.push(RemainderEntry {
            settlement_index: index,
            node_id: settlement.node_id.clone(),
            fractional: (exact_points - floor_points as f64).max(0.0),
        });
    }

    let mut remaining = pool_points
        .checked_sub(distributed)
        .ok_or_else(|| NodePointsError {
            reason: format!(
                "distributed points exceed pool: pool={} distributed={}",
                pool_points, distributed
            ),
        })?;
    remainders.sort_by(|left, right| {
        right
            .fractional
            .partial_cmp(&left.fractional)
            .unwrap_or(Ordering::Equal)
            .then_with(|| left.node_id.cmp(&right.node_id))
    });

    for entry in remainders {
        if remaining == 0 {
            break;
        }
        if score_of(&settlements[entry.settlement_index]) <= 0.0 {
            continue;
        }
        let node_id = entry.node_id;
        let award = award_mut(&mut settlements[entry.settlement_index]);
        *award = award.checked_add(1).ok_or_else(|| NodePointsError {
            reason: format!("award overflow for {}", node_id),
        })?;
        distributed = distributed.checked_add(1).ok_or_else(|| NodePointsError {
            reason: format!(
                "distributed points overflow while assigning remainder to {}",
                node_id
            ),
        })?;
        remaining -= 1;
    }

    Ok(distributed)
}

fn clamp_ratio(value: f64) -> f64 {
    if !value.is_finite() {
        return 0.0;
    }
    value.clamp(0.0, 1.0)
}

fn normalize_ratio_with_threshold(raw_ratio: f64, min_ratio: f64) -> f64 {
    let raw = clamp_ratio(raw_ratio);
    if min_ratio >= 1.0 {
        if raw >= 1.0 {
            return 1.0;
        }
        return 0.0;
    }
    if raw <= min_ratio {
        return 0.0;
    }
    ((raw - min_ratio) / (1.0 - min_ratio)).clamp(0.0, 1.0)
}

#[cfg(test)]
#[path = "node_points_tests.rs"]
mod tests;
