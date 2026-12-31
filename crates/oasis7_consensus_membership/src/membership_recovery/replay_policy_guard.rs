use super::*;

pub(super) fn validation_err(reason: impl Into<String>) -> WorldError {
    WorldError::DistributedValidationFailed {
        reason: reason.into(),
    }
}

pub(super) fn require_positive_i64(value: i64, label: &str) -> Result<(), WorldError> {
    if value <= 0 {
        return Err(validation_err(format!(
            "membership revocation dead-letter {label} must be positive, got {value}"
        )));
    }
    Ok(())
}

pub(super) fn require_positive_usize(value: usize, label: &str) -> Result<(), WorldError> {
    if value == 0 {
        return Err(validation_err(format!(
            "membership revocation dead-letter {label} must be positive"
        )));
    }
    Ok(())
}

pub(super) fn validate_replay_interval_ms(replay_interval_ms: i64) -> Result<(), WorldError> {
    require_positive_i64(replay_interval_ms, "replay_interval_ms")
}

pub(super) fn validate_dead_letter_replay_policy(
    policy: &MembershipRevocationDeadLetterReplayPolicy,
) -> Result<(), WorldError> {
    require_positive_usize(policy.max_replay_per_run, "max_replay_per_run")?;
    require_positive_usize(
        policy.max_retry_limit_exceeded_streak,
        "max_retry_limit_exceeded_streak",
    )
}

pub(super) fn validate_adaptive_policy_bounds(
    metrics_lookback: usize,
    min_replay_per_run: usize,
    max_replay_per_run: usize,
    max_retry_limit_exceeded_streak: usize,
) -> Result<(), WorldError> {
    require_positive_usize(metrics_lookback, "metrics_lookback")?;
    require_positive_usize(min_replay_per_run, "min_replay_per_run")?;
    if min_replay_per_run > max_replay_per_run {
        return Err(validation_err(format!(
            "membership revocation dead-letter replay bounds are invalid: min={min_replay_per_run} > max={max_replay_per_run}"
        )));
    }
    require_positive_usize(
        max_retry_limit_exceeded_streak,
        "max_retry_limit_exceeded_streak",
    )
}

pub(super) fn validate_adaptive_policy_guard_bounds(
    policy_cooldown_ms: i64,
    max_replay_step_change: usize,
    max_retry_streak_step_change: usize,
) -> Result<(), WorldError> {
    require_positive_i64(policy_cooldown_ms, "policy_cooldown_ms")?;
    require_positive_usize(max_replay_step_change, "max_replay_step_change")?;
    require_positive_usize(max_retry_streak_step_change, "max_retry_streak_step_change")
}

pub(super) fn validate_dead_letter_replay_rollback_guard(
    guard: &MembershipRevocationDeadLetterReplayRollbackGuard,
) -> Result<(), WorldError> {
    require_positive_usize(guard.min_attempted, "rollback guard min_attempted")?;
    for (ratio, name) in [
        (guard.failure_ratio_per_mille, "failure_ratio_per_mille"),
        (
            guard.dead_letter_ratio_per_mille,
            "dead_letter_ratio_per_mille",
        ),
    ] {
        if ratio > 1_000 {
            return Err(validation_err(format!(
                "membership revocation dead-letter rollback guard {name} must be <= 1000, got {ratio}"
            )));
        }
    }
    require_positive_i64(
        guard.rollback_cooldown_ms,
        "rollback guard rollback_cooldown_ms",
    )
}

pub(super) fn should_rollback_to_stable_policy(
    state: &MembershipRevocationDeadLetterReplayPolicyState,
    now_ms: i64,
    metrics: &super::super::MembershipRevocationAlertDeliveryMetrics,
    guard: &MembershipRevocationDeadLetterReplayRollbackGuard,
) -> Result<bool, WorldError> {
    if state.active_policy == state.last_stable_policy {
        return Ok(false);
    }
    if metrics.attempted < guard.min_attempted {
        return Ok(false);
    }
    let failure_ratio_per_mille = ratio_per_mille(metrics.failed, metrics.attempted);
    let dead_letter_ratio_per_mille = ratio_per_mille(metrics.dead_lettered, metrics.attempted);
    let unhealthy = failure_ratio_per_mille >= guard.failure_ratio_per_mille
        || dead_letter_ratio_per_mille >= guard.dead_letter_ratio_per_mille;
    if !unhealthy {
        return Ok(false);
    }
    match state.last_rollback_at_ms {
        Some(last_rollback_at_ms) => {
            let elapsed_since_last_rollback =
                now_ms
                    .checked_sub(last_rollback_at_ms)
                    .ok_or_else(|| WorldError::DistributedValidationFailed {
                        reason: format!(
                            "membership revocation dead-letter rollback cooldown elapsed overflow: now_ms={now_ms}, last_rollback_at_ms={last_rollback_at_ms}"
                        ),
                    })?;
            Ok(elapsed_since_last_rollback >= guard.rollback_cooldown_ms)
        }
        None => Ok(true),
    }
}

pub(super) fn is_replay_policy_stable(
    policy: &MembershipRevocationDeadLetterReplayPolicy,
    dead_letter_len: usize,
    pending_len: usize,
    metrics: &super::super::MembershipRevocationAlertDeliveryMetrics,
) -> bool {
    let backlog_total = dead_letter_len.saturating_add(pending_len);
    backlog_total <= policy.max_replay_per_run
        && metrics.attempted >= 4
        && metrics.failed == 0
        && metrics.dead_lettered == 0
}

pub(super) fn clamp_policy_change_with_step_limit(
    current_policy: &MembershipRevocationDeadLetterReplayPolicy,
    recommended_policy: &MembershipRevocationDeadLetterReplayPolicy,
    max_replay_step_change: usize,
    max_retry_streak_step_change: usize,
) -> MembershipRevocationDeadLetterReplayPolicy {
    MembershipRevocationDeadLetterReplayPolicy {
        max_replay_per_run: clamp_usize_delta(
            current_policy.max_replay_per_run,
            recommended_policy.max_replay_per_run,
            max_replay_step_change,
        ),
        max_retry_limit_exceeded_streak: clamp_usize_delta(
            current_policy.max_retry_limit_exceeded_streak,
            recommended_policy.max_retry_limit_exceeded_streak,
            max_retry_streak_step_change,
        )
        .max(1),
    }
}

pub(super) fn clamp_usize_delta(current: usize, target: usize, max_step_change: usize) -> usize {
    if current == target {
        return target;
    }
    if current < target {
        current.saturating_add(max_step_change).min(target)
    } else {
        current.saturating_sub(max_step_change).max(target)
    }
}

pub(in super::super) fn aggregate_recent_delivery_metrics(
    metric_lines: &[(i64, super::super::MembershipRevocationAlertDeliveryMetrics)],
    metrics_lookback: usize,
) -> super::super::MembershipRevocationAlertDeliveryMetrics {
    let start = metric_lines.len().saturating_sub(metrics_lookback);
    metric_lines[start..].iter().fold(
        super::super::MembershipRevocationAlertDeliveryMetrics::default(),
        |mut total, (_, metrics)| {
            total.attempted = total.attempted.saturating_add(metrics.attempted);
            total.succeeded = total.succeeded.saturating_add(metrics.succeeded);
            total.failed = total.failed.saturating_add(metrics.failed);
            total.deferred = total.deferred.saturating_add(metrics.deferred);
            total.buffered = total.buffered.saturating_add(metrics.buffered);
            total.dropped_capacity = total
                .dropped_capacity
                .saturating_add(metrics.dropped_capacity);
            total.dropped_retry_limit = total
                .dropped_retry_limit
                .saturating_add(metrics.dropped_retry_limit);
            total.dead_lettered = total.dead_lettered.saturating_add(metrics.dead_lettered);
            total
        },
    )
}

pub(super) fn ratio_per_mille(numerator: usize, denominator: usize) -> usize {
    if denominator == 0 {
        return 0;
    }
    let scaled = (numerator as u128).saturating_mul(1000) / (denominator as u128);
    usize::try_from(scaled).unwrap_or(usize::MAX)
}

pub(super) fn exceeds_double(lhs: usize, rhs: usize) -> bool {
    (lhs as u128) > (rhs as u128).saturating_mul(2)
}

pub(super) fn fair_dead_letter_indices(
    dead_letters: &[MembershipRevocationAlertDeadLetterRecord],
    replay_count: usize,
    max_retry_limit_exceeded_streak: usize,
    prefer_capacity_evicted: bool,
) -> (Vec<usize>, bool) {
    let mut retry_limit_exceeded = Vec::new();
    let mut capacity_evicted = Vec::new();
    for (index, record) in dead_letters.iter().enumerate() {
        match record.reason {
            MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded => {
                retry_limit_exceeded.push(index);
            }
            MembershipRevocationAlertDeadLetterReason::CapacityEvicted => {
                capacity_evicted.push(index);
            }
        }
    }
    sort_dead_letter_bucket(dead_letters, &mut retry_limit_exceeded);
    sort_dead_letter_bucket(dead_letters, &mut capacity_evicted);

    let mut selected = Vec::with_capacity(replay_count);
    let mut retry_cursor = 0usize;
    let mut capacity_cursor = 0usize;
    let mut retry_streak = 0usize;
    let mut prefer_capacity_next = prefer_capacity_evicted;

    while selected.len() < replay_count {
        let retry_available = retry_cursor < retry_limit_exceeded.len();
        let capacity_available = capacity_cursor < capacity_evicted.len();
        if !retry_available && !capacity_available {
            break;
        }

        let take_capacity = if prefer_capacity_next && capacity_available {
            true
        } else if retry_available && capacity_available {
            retry_streak >= max_retry_limit_exceeded_streak
        } else {
            !retry_available && capacity_available
        };

        if take_capacity {
            selected.push(capacity_evicted[capacity_cursor]);
            capacity_cursor = capacity_cursor.saturating_add(1);
            retry_streak = 0;
            prefer_capacity_next = false;
            continue;
        }

        if retry_available {
            selected.push(retry_limit_exceeded[retry_cursor]);
            retry_cursor = retry_cursor.saturating_add(1);
            retry_streak = retry_streak.saturating_add(1);
            if capacity_cursor < capacity_evicted.len()
                && retry_streak >= max_retry_limit_exceeded_streak
            {
                prefer_capacity_next = true;
            }
            continue;
        }

        selected.push(capacity_evicted[capacity_cursor]);
        capacity_cursor = capacity_cursor.saturating_add(1);
        retry_streak = 0;
        prefer_capacity_next = false;
    }

    let capacity_selected = selected
        .iter()
        .filter(|index| {
            dead_letters[**index].reason
                == MembershipRevocationAlertDeadLetterReason::CapacityEvicted
        })
        .count();
    let capacity_remaining = capacity_cursor < capacity_evicted.len();
    let next_prefer_capacity_evicted = capacity_remaining && capacity_selected == 0;

    (selected, next_prefer_capacity_evicted)
}
