use crate::challenge::{
    classify_receipt_failure_reason, classify_world_error_failure_reason, failure_reason_key,
    increment_failure_reason, validate_storage_challenge_probe_config,
};
use std::collections::BTreeMap;

use oasis7_proto::distributed::StorageChallengeFailureReason;
use oasis7_proto::world_error::WorldError;
use serde::{Deserialize, Serialize};

use super::{
    LocalCasStore, StorageChallengeProbeConfig, StorageChallengeProbeReport,
    StorageChallengeRequest, storage_challenge_receipt_to_proof_semantics,
    verify_storage_challenge_receipt,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct StorageChallengeProbeCursorState {
    pub next_blob_cursor: usize,
    pub rounds_executed: u64,
    pub cumulative_total_checks: u64,
    pub cumulative_passed_checks: u64,
    pub cumulative_failed_checks: u64,
    pub cumulative_failure_reasons: BTreeMap<String, u64>,
    #[serde(default)]
    pub consecutive_failure_rounds: u64,
    #[serde(default)]
    pub backoff_until_unix_ms: i64,
    #[serde(default)]
    pub last_probe_unix_ms: Option<i64>,
    #[serde(default)]
    pub cumulative_backoff_skipped_rounds: u64,
    #[serde(default)]
    pub cumulative_backoff_applied_ms: i64,
    #[serde(default)]
    pub last_backoff_duration_ms: i64,
    #[serde(default)]
    pub last_backoff_reason: Option<String>,
    #[serde(default)]
    pub last_backoff_multiplier: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StorageChallengeAdaptivePolicy {
    pub max_checks_per_round: u32,
    pub failure_backoff_base_ms: i64,
    pub failure_backoff_max_ms: i64,
    pub backoff_multiplier_hash_mismatch: u32,
    pub backoff_multiplier_missing_sample: u32,
    pub backoff_multiplier_timeout: u32,
    pub backoff_multiplier_read_io_error: u32,
    pub backoff_multiplier_signature_invalid: u32,
    pub backoff_multiplier_unknown: u32,
}

impl Default for StorageChallengeAdaptivePolicy {
    fn default() -> Self {
        Self {
            max_checks_per_round: u32::MAX,
            failure_backoff_base_ms: 0,
            failure_backoff_max_ms: 0,
            backoff_multiplier_hash_mismatch: 1,
            backoff_multiplier_missing_sample: 1,
            backoff_multiplier_timeout: 1,
            backoff_multiplier_read_io_error: 1,
            backoff_multiplier_signature_invalid: 1,
            backoff_multiplier_unknown: 1,
        }
    }
}

impl LocalCasStore {
    pub fn probe_storage_challenges_with_cursor(
        &self,
        world_id: &str,
        node_id: &str,
        observed_at_unix_ms: i64,
        config: &StorageChallengeProbeConfig,
        state: &mut StorageChallengeProbeCursorState,
    ) -> Result<StorageChallengeProbeReport, WorldError> {
        self.probe_storage_challenges_with_policy(
            world_id,
            node_id,
            observed_at_unix_ms,
            config,
            state,
            &StorageChallengeAdaptivePolicy::default(),
        )
    }

    pub fn probe_storage_challenges_with_policy(
        &self,
        world_id: &str,
        node_id: &str,
        observed_at_unix_ms: i64,
        config: &StorageChallengeProbeConfig,
        state: &mut StorageChallengeProbeCursorState,
        policy: &StorageChallengeAdaptivePolicy,
    ) -> Result<StorageChallengeProbeReport, WorldError> {
        validate_storage_challenge_probe_config(config)?;
        validate_adaptive_policy(policy)?;
        validate_non_empty(world_id, "world_id")?;
        validate_non_empty(node_id, "node_id")?;

        if observed_at_unix_ms < state.backoff_until_unix_ms {
            state.rounds_executed = state.rounds_executed.saturating_add(1);
            state.last_probe_unix_ms = Some(observed_at_unix_ms);
            state.cumulative_backoff_skipped_rounds =
                state.cumulative_backoff_skipped_rounds.saturating_add(1);
            return Ok(StorageChallengeProbeReport {
                node_id: node_id.to_string(),
                world_id: world_id.to_string(),
                observed_at_unix_ms,
                total_checks: 0,
                passed_checks: 0,
                failed_checks: 0,
                failure_reasons: BTreeMap::new(),
                latest_proof_semantics: None,
            });
        }

        let hashes = self.list_blob_hashes()?;
        let mut report = StorageChallengeProbeReport {
            node_id: node_id.to_string(),
            world_id: world_id.to_string(),
            observed_at_unix_ms,
            total_checks: 0,
            passed_checks: 0,
            failed_checks: 0,
            failure_reasons: BTreeMap::new(),
            latest_proof_semantics: None,
        };

        if hashes.is_empty() {
            advance_probe_cursor_state(state, &report, 0, observed_at_unix_ms, policy);
            return Ok(report);
        }

        let max_checks = config.challenges_per_tick.min(policy.max_checks_per_round);
        let checks = (max_checks as usize).min(hashes.len());
        let start = state.next_blob_cursor % hashes.len();
        for index in 0..checks {
            let hash = hashes[(start + index) % hashes.len()].clone();
            report.total_checks = report.total_checks.saturating_add(1);
            let request = StorageChallengeRequest {
                challenge_id: build_scheduled_challenge_id(
                    node_id,
                    observed_at_unix_ms,
                    state.next_blob_cursor,
                    index as u32,
                    hash.as_str(),
                ),
                world_id: world_id.to_string(),
                node_id: node_id.to_string(),
                content_hash: hash,
                max_sample_bytes: config.max_sample_bytes,
                issued_at_unix_ms: observed_at_unix_ms,
                challenge_ttl_ms: config.challenge_ttl_ms,
                vrf_seed: build_scheduled_challenge_seed(
                    world_id,
                    node_id,
                    observed_at_unix_ms,
                    state.next_blob_cursor,
                    index as u32,
                ),
            };

            let challenge = match self.issue_storage_challenge(&request) {
                Ok(challenge) => challenge,
                Err(err) => {
                    report.failed_checks = report.failed_checks.saturating_add(1);
                    increment_failure_reason(
                        &mut report.failure_reasons,
                        failure_reason_key(classify_world_error_failure_reason(&err)),
                    );
                    continue;
                }
            };

            let receipt = match self.answer_storage_challenge(&challenge, observed_at_unix_ms) {
                Ok(receipt) => receipt,
                Err(err) => {
                    report.failed_checks = report.failed_checks.saturating_add(1);
                    increment_failure_reason(
                        &mut report.failure_reasons,
                        failure_reason_key(classify_world_error_failure_reason(&err)),
                    );
                    continue;
                }
            };

            match verify_storage_challenge_receipt(
                &challenge,
                &receipt,
                config.allowed_clock_skew_ms,
            ) {
                Ok(()) => {
                    report.passed_checks = report.passed_checks.saturating_add(1);
                    report.latest_proof_semantics = Some(
                        storage_challenge_receipt_to_proof_semantics(&challenge, &receipt),
                    );
                }
                Err(_) => {
                    report.failed_checks = report.failed_checks.saturating_add(1);
                    increment_failure_reason(
                        &mut report.failure_reasons,
                        failure_reason_key(classify_receipt_failure_reason(
                            &challenge,
                            &receipt,
                            config.allowed_clock_skew_ms,
                        )),
                    );
                }
            }
        }

        advance_probe_cursor_state(state, &report, hashes.len(), observed_at_unix_ms, policy);
        Ok(report)
    }
}

fn validate_adaptive_policy(policy: &StorageChallengeAdaptivePolicy) -> Result<(), WorldError> {
    if policy.max_checks_per_round == 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "adaptive policy max_checks_per_round must be >= 1".to_string(),
        });
    }
    if policy.failure_backoff_base_ms < 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "adaptive policy failure_backoff_base_ms must be >= 0".to_string(),
        });
    }
    if policy.failure_backoff_max_ms < 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "adaptive policy failure_backoff_max_ms must be >= 0".to_string(),
        });
    }
    if policy.failure_backoff_max_ms < policy.failure_backoff_base_ms {
        return Err(WorldError::DistributedValidationFailed {
            reason: "adaptive policy failure_backoff_max_ms must be >= failure_backoff_base_ms"
                .to_string(),
        });
    }
    validate_backoff_multiplier(
        policy.backoff_multiplier_hash_mismatch,
        "backoff_multiplier_hash_mismatch",
    )?;
    validate_backoff_multiplier(
        policy.backoff_multiplier_missing_sample,
        "backoff_multiplier_missing_sample",
    )?;
    validate_backoff_multiplier(
        policy.backoff_multiplier_timeout,
        "backoff_multiplier_timeout",
    )?;
    validate_backoff_multiplier(
        policy.backoff_multiplier_read_io_error,
        "backoff_multiplier_read_io_error",
    )?;
    validate_backoff_multiplier(
        policy.backoff_multiplier_signature_invalid,
        "backoff_multiplier_signature_invalid",
    )?;
    validate_backoff_multiplier(
        policy.backoff_multiplier_unknown,
        "backoff_multiplier_unknown",
    )?;
    Ok(())
}

fn validate_backoff_multiplier(value: u32, field: &str) -> Result<(), WorldError> {
    if value == 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!("adaptive policy {field} must be >= 1"),
        });
    }
    Ok(())
}

fn validate_non_empty(value: &str, field: &str) -> Result<(), WorldError> {
    if value.trim().is_empty() {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!("probe field {} cannot be empty", field),
        });
    }
    if value != value.trim() || value.chars().any(char::is_control) {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!(
                "probe field {} cannot contain leading/trailing whitespace or control characters",
                field
            ),
        });
    }
    Ok(())
}

fn build_scheduled_challenge_id(
    node_id: &str,
    observed_at_unix_ms: i64,
    cursor: usize,
    probe_index: u32,
    content_hash: &str,
) -> String {
    let prefix_len = content_hash.len().min(12);
    let prefix = &content_hash[..prefix_len];
    format!(
        "sched-probe:{}:{}:{}:{}:{}",
        node_id, observed_at_unix_ms, cursor, probe_index, prefix
    )
}

fn build_scheduled_challenge_seed(
    world_id: &str,
    node_id: &str,
    observed_at_unix_ms: i64,
    cursor: usize,
    probe_index: u32,
) -> String {
    format!(
        "{}:{}:{}:{}:{}",
        world_id, node_id, observed_at_unix_ms, cursor, probe_index
    )
}

fn advance_probe_cursor_state(
    state: &mut StorageChallengeProbeCursorState,
    report: &StorageChallengeProbeReport,
    blob_count: usize,
    observed_at_unix_ms: i64,
    policy: &StorageChallengeAdaptivePolicy,
) {
    state.rounds_executed = state.rounds_executed.saturating_add(1);
    state.last_probe_unix_ms = Some(observed_at_unix_ms);
    state.cumulative_total_checks = state
        .cumulative_total_checks
        .saturating_add(report.total_checks);
    state.cumulative_passed_checks = state
        .cumulative_passed_checks
        .saturating_add(report.passed_checks);
    state.cumulative_failed_checks = state
        .cumulative_failed_checks
        .saturating_add(report.failed_checks);
    for (reason, count) in &report.failure_reasons {
        let entry = state
            .cumulative_failure_reasons
            .entry(reason.clone())
            .or_insert(0);
        *entry = entry.saturating_add(*count);
    }

    if report.failed_checks > 0 && report.passed_checks == 0 {
        state.consecutive_failure_rounds = state.consecutive_failure_rounds.saturating_add(1);
        let dominant_reason = dominant_failure_reason(&report.failure_reasons);
        let dominant_reason_key = failure_reason_key(dominant_reason);
        let reason_multiplier = backoff_multiplier_for_reason(policy, dominant_reason);
        let backoff_ms = compute_backoff_ms(
            policy.failure_backoff_base_ms,
            policy.failure_backoff_max_ms,
            state.consecutive_failure_rounds,
            reason_multiplier,
        );
        state.backoff_until_unix_ms = observed_at_unix_ms.saturating_add(backoff_ms);
        state.cumulative_backoff_applied_ms = state
            .cumulative_backoff_applied_ms
            .saturating_add(backoff_ms);
        state.last_backoff_duration_ms = backoff_ms;
        state.last_backoff_reason = Some(dominant_reason_key.to_string());
        state.last_backoff_multiplier = reason_multiplier;
    } else {
        state.consecutive_failure_rounds = 0;
        state.backoff_until_unix_ms = 0;
    }

    if blob_count == 0 {
        state.next_blob_cursor = 0;
        return;
    }
    let advance = (report.total_checks as usize) % blob_count;
    state.next_blob_cursor = (state.next_blob_cursor + advance) % blob_count;
}

fn compute_backoff_ms(
    base_ms: i64,
    max_ms: i64,
    failure_rounds: u64,
    reason_multiplier: u32,
) -> i64 {
    if base_ms <= 0 || max_ms <= 0 || failure_rounds == 0 {
        return 0;
    }
    let exponent = failure_rounds.saturating_sub(1).min(16) as u32;
    let multiplier = (1_u64 << exponent).min(i64::MAX as u64) as i64;
    base_ms
        .saturating_mul(multiplier)
        .saturating_mul(reason_multiplier as i64)
        .min(max_ms)
}

fn dominant_failure_reason(
    failure_reasons: &BTreeMap<String, u64>,
) -> StorageChallengeFailureReason {
    let mut dominant = StorageChallengeFailureReason::Unknown;
    let mut dominant_count = 0_u64;
    for (reason, count) in failure_reasons {
        if *count > dominant_count {
            dominant = parse_failure_reason_key(reason.as_str());
            dominant_count = *count;
        }
    }
    dominant
}

fn parse_failure_reason_key(reason: &str) -> StorageChallengeFailureReason {
    match reason {
        "MISSING_SAMPLE" => StorageChallengeFailureReason::MissingSample,
        "HASH_MISMATCH" => StorageChallengeFailureReason::HashMismatch,
        "TIMEOUT" => StorageChallengeFailureReason::Timeout,
        "READ_IO_ERROR" => StorageChallengeFailureReason::ReadIoError,
        "SIGNATURE_INVALID" => StorageChallengeFailureReason::SignatureInvalid,
        _ => StorageChallengeFailureReason::Unknown,
    }
}

fn backoff_multiplier_for_reason(
    policy: &StorageChallengeAdaptivePolicy,
    reason: StorageChallengeFailureReason,
) -> u32 {
    match reason {
        StorageChallengeFailureReason::HashMismatch => policy.backoff_multiplier_hash_mismatch,
        StorageChallengeFailureReason::MissingSample => policy.backoff_multiplier_missing_sample,
        StorageChallengeFailureReason::Timeout => policy.backoff_multiplier_timeout,
        StorageChallengeFailureReason::ReadIoError => policy.backoff_multiplier_read_io_error,
        StorageChallengeFailureReason::SignatureInvalid => {
            policy.backoff_multiplier_signature_invalid
        }
        StorageChallengeFailureReason::Unknown => policy.backoff_multiplier_unknown,
    }
}

#[cfg(test)]
mod tests;
