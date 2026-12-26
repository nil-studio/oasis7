use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use futures::channel::mpsc;

use crate::error::WorldError;
use crate::util::unix_now_ms_i64;
use oasis7_proto::distributed::WorldHeadAnnounce;
use oasis7_proto::distributed_dht::MembershipDirectorySnapshot;

use super::Command;

const RECENT_VALUE_PRUNE_INTERVAL_MS: i64 = 1_000;
pub(super) const LIFECYCLE_EVENT_ERROR_COOLDOWN_MS: i64 = 5_000;

pub(super) fn decode_world_head(bytes: &[u8]) -> Result<WorldHeadAnnounce, WorldError> {
    Ok(serde_cbor::from_slice(bytes)?)
}

pub(super) fn decode_membership_directory(
    bytes: &[u8],
) -> Result<MembershipDirectorySnapshot, WorldError> {
    Ok(serde_cbor::from_slice(bytes)?)
}

pub(super) fn now_ms() -> i64 {
    unix_now_ms_i64()
}

pub(super) fn try_send_command(
    command_tx: &mpsc::Sender<Command>,
    command: Command,
) -> Result<(), WorldError> {
    let mut sender = command_tx.clone();
    sender
        .try_send(command)
        .map_err(|err| WorldError::NetworkProtocolUnavailable {
            protocol: if err.is_full() {
                "libp2p command queue saturated".to_string()
            } else {
                "libp2p command queue disconnected".to_string()
            },
        })
}

pub(super) fn lock_unpoisoned<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(super) fn push_bounded_clone<T: Clone>(
    values: &Arc<Mutex<Vec<T>>>,
    value: T,
    max_len: usize,
    _lock_label: &str,
) {
    let mut guard = lock_unpoisoned(values);
    push_bounded_vec(&mut guard, value, max_len);
}

#[cfg(test)]
#[expect(
    clippy::too_many_arguments,
    reason = "Test helper mirrors the keyed production helper while preserving bounded-log semantics"
)]
pub(super) fn push_bounded_string_with_cooldown(
    values: &Arc<Mutex<Vec<String>>>,
    recent_values_at_ms: &mut HashMap<String, i64>,
    last_prune_at_ms: &mut Option<i64>,
    value: String,
    max_len: usize,
    lock_label: &str,
    now_ms: i64,
    cooldown_ms: i64,
) -> bool {
    push_bounded_string_with_keyed_cooldown(
        values,
        recent_values_at_ms,
        last_prune_at_ms,
        value.clone(),
        value,
        max_len,
        lock_label,
        now_ms,
        cooldown_ms,
    )
}

#[expect(
    clippy::too_many_arguments,
    reason = "Bounded-log helper keeps mutable cooldown state and lock labels explicit"
)]
pub(super) fn push_bounded_string_with_keyed_cooldown(
    values: &Arc<Mutex<Vec<String>>>,
    recent_values_at_ms: &mut HashMap<String, i64>,
    last_prune_at_ms: &mut Option<i64>,
    key: String,
    value: String,
    max_len: usize,
    lock_label: &str,
    now_ms: i64,
    cooldown_ms: i64,
) -> bool {
    if cooldown_ms > 0 {
        let should_prune = last_prune_at_ms
            .map(|last_ms| now_ms.saturating_sub(last_ms) >= RECENT_VALUE_PRUNE_INTERVAL_MS)
            .unwrap_or(true);
        if should_prune {
            recent_values_at_ms.retain(|_, last_ms| now_ms.saturating_sub(*last_ms) < cooldown_ms);
            *last_prune_at_ms = Some(now_ms);
        }
        if recent_values_at_ms
            .get(key.as_str())
            .is_some_and(|last_ms| now_ms.saturating_sub(*last_ms) < cooldown_ms)
        {
            return false;
        }
        recent_values_at_ms.insert(key, now_ms);
    }
    push_bounded_clone(values, value, max_len, lock_label);
    true
}

pub(super) fn push_bounded_vec<T>(values: &mut Vec<T>, value: T, max_len: usize) {
    let max_len = max_len.max(1);
    values.push(value);
    let overflow = values.len().saturating_sub(max_len);
    if overflow > 0 {
        values.drain(0..overflow);
    }
}

pub(super) fn should_republish(last_ms: i64, now_ms: i64, interval_ms: i64) -> bool {
    if interval_ms <= 0 {
        return false;
    }
    now_ms.saturating_sub(last_ms) >= interval_ms
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_bounded_string_with_cooldown_suppresses_repeat_within_window() {
        let values = Arc::new(Mutex::new(Vec::new()));
        let mut recent_values_at_ms = HashMap::new();
        let mut last_prune_at_ms = None;

        assert!(push_bounded_string_with_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "libp2p connection established peer=peer-a".to_string(),
            8,
            "lock errors",
            1_000,
            5_000,
        ));
        assert!(!push_bounded_string_with_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "libp2p connection established peer=peer-a".to_string(),
            8,
            "lock errors",
            4_000,
            5_000,
        ));
        assert!(push_bounded_string_with_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "libp2p connection established peer=peer-a".to_string(),
            8,
            "lock errors",
            6_001,
            5_000,
        ));

        let guard = values.lock().expect("lock errors");
        assert_eq!(
            guard.as_slice(),
            &[
                "libp2p connection established peer=peer-a".to_string(),
                "libp2p connection established peer=peer-a".to_string(),
            ]
        );
    }

    #[test]
    fn push_bounded_string_with_cooldown_keeps_distinct_messages() {
        let values = Arc::new(Mutex::new(Vec::new()));
        let mut recent_values_at_ms = HashMap::new();
        let mut last_prune_at_ms = None;

        assert!(push_bounded_string_with_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "libp2p connection closed peer=peer-a num_established=1 active_path=/ip4/1.1.1.1/udp/4101/quic-v1".to_string(),
            8,
            "lock errors",
            1_000,
            5_000,
        ));
        assert!(push_bounded_string_with_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "libp2p connection closed peer=peer-a num_established=2 active_path=/ip4/1.1.1.1/udp/4101/quic-v1".to_string(),
            8,
            "lock errors",
            2_000,
            5_000,
        ));

        let guard = values.lock().expect("lock errors");
        assert_eq!(guard.len(), 2);
    }

    #[test]
    fn push_bounded_string_with_keyed_cooldown_suppresses_distinct_messages_for_same_key() {
        let values = Arc::new(Mutex::new(Vec::new()));
        let mut recent_values_at_ms = HashMap::new();
        let mut last_prune_at_ms = None;

        assert!(push_bounded_string_with_keyed_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "connection-closed:peer-a".to_string(),
            "libp2p connection closed peer=peer-a num_established=7 active_path=/ip4/1.1.1.1/tcp/4101".to_string(),
            8,
            "lock errors",
            1_000,
            5_000,
        ));
        assert!(!push_bounded_string_with_keyed_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "connection-closed:peer-a".to_string(),
            "libp2p connection closed peer=peer-a num_established=8 active_path=/ip4/1.1.1.1/tcp/4102".to_string(),
            8,
            "lock errors",
            2_000,
            5_000,
        ));

        let guard = values.lock().expect("lock errors");
        assert_eq!(guard.len(), 1);
    }

    #[test]
    fn keyed_cooldown_prunes_tracked_keys_only_after_prune_interval() {
        let values = Arc::new(Mutex::new(Vec::new()));
        let mut recent_values_at_ms =
            HashMap::from([("stale".to_string(), 0), ("fresh".to_string(), 9_500)]);
        let mut last_prune_at_ms = Some(9_200);

        assert!(push_bounded_string_with_keyed_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "new".to_string(),
            "event".to_string(),
            8,
            "lock errors",
            10_000,
            5_000,
        ));
        assert!(recent_values_at_ms.contains_key("stale"));

        assert!(push_bounded_string_with_keyed_cooldown(
            &values,
            &mut recent_values_at_ms,
            &mut last_prune_at_ms,
            "newer".to_string(),
            "event-2".to_string(),
            8,
            "lock errors",
            10_300,
            5_000,
        ));
        assert!(!recent_values_at_ms.contains_key("stale"));
        assert!(recent_values_at_ms.contains_key("fresh"));
    }

    #[test]
    fn lock_unpoisoned_recovers_bounded_log_and_reachability_snapshot_after_poison() {
        let values = Arc::new(Mutex::new(vec!["initial".to_string()]));
        let poisoned_values = Arc::clone(&values);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_values.lock().expect("lock before panic");
            panic!("simulated telemetry panic");
        })
        .join();
        assert!(values.is_poisoned());
        push_bounded_clone(&values, "recovered".to_string(), 4, "lock errors");
        assert_eq!(
            lock_unpoisoned(&values).as_slice(),
            &["initial".to_string(), "recovered".to_string()]
        );

        let reachability = Arc::new(Mutex::new(
            super::super::reachability::Libp2pReachabilitySnapshot::default(),
        ));
        let poisoned_reachability = Arc::clone(&reachability);
        let _ = std::thread::spawn(move || {
            let _guard = poisoned_reachability.lock().expect("lock before panic");
            panic!("simulated reachability panic");
        })
        .join();
        assert!(reachability.is_poisoned());
        let snap = super::super::reachability::snapshot_clone(&reachability);
        assert!(!snap.relay_reservation_active);
    }
}
