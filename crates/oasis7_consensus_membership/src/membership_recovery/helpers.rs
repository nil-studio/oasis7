use std::cmp::Reverse;

use crate::error::WorldError;
use crate::membership_logic;

use super::{
    MembershipRevocationAlertAckRetryPolicy, MembershipRevocationAlertDeadLetterReason,
    MembershipRevocationAlertDeadLetterRecord, MembershipRevocationAlertDeadLetterStore,
    MembershipRevocationAlertDeliveryMetrics, MembershipRevocationPendingAlert,
};

pub(super) fn archive_dead_letter(
    dead_letter_store: &(dyn MembershipRevocationAlertDeadLetterStore + Send + Sync),
    world_id: &str,
    node_id: &str,
    dropped_at_ms: i64,
    reason: MembershipRevocationAlertDeadLetterReason,
    pending_alert: MembershipRevocationPendingAlert,
    metrics: &mut MembershipRevocationAlertDeliveryMetrics,
) -> Result<(), WorldError> {
    let next_dead_lettered =
        checked_usize_increment(metrics.dead_lettered, "delivery metrics dead_lettered")?;
    dead_letter_store.append(&MembershipRevocationAlertDeadLetterRecord {
        world_id: world_id.to_string(),
        node_id: node_id.to_string(),
        dropped_at_ms,
        reason,
        pending_alert,
    })?;
    metrics.dead_lettered = next_dead_lettered;
    Ok(())
}

pub(super) fn checked_usize_add(
    lhs: usize,
    rhs: usize,
    context: &str,
) -> Result<usize, WorldError> {
    lhs.checked_add(rhs)
        .ok_or_else(|| WorldError::DistributedValidationFailed {
            reason: format!("membership revocation {context} overflow: lhs={lhs}, rhs={rhs}"),
        })
}

pub(super) fn checked_usize_increment(value: usize, context: &str) -> Result<usize, WorldError> {
    checked_usize_add(value, 1, context)
}

pub(super) fn dead_letter_reason_priority(reason: MembershipRevocationAlertDeadLetterReason) -> u8 {
    match reason {
        MembershipRevocationAlertDeadLetterReason::RetryLimitExceeded => 2,
        MembershipRevocationAlertDeadLetterReason::CapacityEvicted => 1,
    }
}

pub(super) fn prioritized_dead_letter_indices(
    dead_letters: &[MembershipRevocationAlertDeadLetterRecord],
    replay_count: usize,
) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..dead_letters.len()).collect();
    indices.sort_by_key(|index| {
        let record = &dead_letters[*index];
        (
            Reverse(dead_letter_reason_priority(record.reason)),
            Reverse(record.pending_alert.attempt),
            record.dropped_at_ms,
            *index,
        )
    });
    indices.truncate(replay_count);
    indices
}

pub(crate) fn validate_coordinator_lease_ttl_ms(lease_ttl_ms: i64) -> Result<(), WorldError> {
    if lease_ttl_ms <= 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!(
                "membership revocation coordinator lease_ttl_ms must be positive, got {}",
                lease_ttl_ms
            ),
        });
    }
    Ok(())
}

pub(crate) fn checked_coordinator_lease_expiry(
    now_ms: i64,
    lease_ttl_ms: i64,
) -> Result<i64, WorldError> {
    now_ms.checked_add(lease_ttl_ms).ok_or_else(|| {
        WorldError::DistributedValidationFailed {
            reason: format!(
                "membership revocation coordinator lease expiry overflow: now_ms={now_ms}, lease_ttl_ms={lease_ttl_ms}"
            ),
        }
    })
}

pub(super) fn validate_ack_retry_policy(
    policy: &MembershipRevocationAlertAckRetryPolicy,
) -> Result<(), WorldError> {
    if policy.max_pending_alerts == 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "membership revocation max_pending_alerts must be positive".to_string(),
        });
    }
    if policy.max_retry_attempts == 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: "membership revocation max_retry_attempts must be positive".to_string(),
        });
    }
    if policy.retry_backoff_ms < 0 {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!(
                "membership revocation retry_backoff_ms must be non-negative, got {}",
                policy.retry_backoff_ms
            ),
        });
    }
    Ok(())
}

pub(super) fn normalized_node_id(raw: &str) -> Result<String, WorldError> {
    let normalized = raw.trim();
    if normalized.is_empty() {
        return Err(WorldError::DistributedValidationFailed {
            reason: "membership revocation checkpoint node_id cannot be empty".to_string(),
        });
    }
    if normalized.contains('/') || normalized.contains('\\') || normalized.contains("..") {
        return Err(WorldError::DistributedValidationFailed {
            reason: format!("membership revocation checkpoint node_id is invalid: {normalized}"),
        });
    }
    Ok(normalized.to_string())
}

pub(crate) fn normalized_schedule_key(
    world_id: &str,
    node_id: &str,
) -> Result<(String, String), WorldError> {
    Ok((
        membership_logic::normalized_world_id(world_id)?,
        normalized_node_id(node_id)?,
    ))
}

pub(super) fn normalized_dead_letter_replay_coordination_world_id(
    world_id: &str,
    target_node_id: &str,
) -> Result<String, WorldError> {
    let (world_id, target_node_id) = normalized_schedule_key(world_id, target_node_id)?;
    membership_logic::normalized_world_id(&format!(
        "{world_id}::revocation-dead-letter-replay::{target_node_id}"
    ))
}
