//! Composite sequence cursor state and stores for federated recovery drill alert consumption.

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use super::super::super::error::WorldError;
use super::super::normalized_schedule_key;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState
{
    pub world_id: String,
    pub consumer_id: String,
    pub since_event_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_node_id: Option<String>,
    #[serde(default)]
    pub since_node_event_offset: usize,
}

pub trait MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
{
    fn load(
        &self,
        world_id: &str,
        consumer_id: &str,
    ) -> Result<
        Option<
            MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
        >,
        WorldError,
    >;

    fn save(
        &self,
        state: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
    ) -> Result<(), WorldError>;
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
{
    states: Arc<
        Mutex<
            BTreeMap<
                (String, String),
                MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
            >,
        >,
    >,
}

impl InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
    for InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
{
    fn load(
        &self,
        world_id: &str,
        consumer_id: &str,
    ) -> Result<
        Option<
            MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
        >,
        WorldError,
    > {
        let key = normalized_schedule_key(world_id, consumer_id)?;
        let guard = self.states.lock().map_err(|_| {
            WorldError::Io(
                "membership revocation dead-letter replay rollback governance recovery drill alert composite sequence cursor state store lock poisoned"
                    .into(),
            )
        })?;
        Ok(guard.get(&key).cloned())
    }

    fn save(
        &self,
        state: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
    ) -> Result<(), WorldError> {
        let key = normalized_schedule_key(&state.world_id, &state.consumer_id)?;
        let mut normalized_state = state.clone();
        normalized_state.world_id = key.0.clone();
        normalized_state.consumer_id = key.1.clone();
        normalized_state.since_node_id = match state.since_node_id.as_deref() {
            Some(node_id) => {
                let (_, normalized_node_id) =
                    normalized_schedule_key(&normalized_state.world_id, node_id)?;
                Some(normalized_node_id)
            }
            None => None,
        };
        let mut guard = self.states.lock().map_err(|_| {
            WorldError::Io(
                "membership revocation dead-letter replay rollback governance recovery drill alert composite sequence cursor state store lock poisoned"
                    .into(),
            )
        })?;
        ensure_composite_sequence_cursor_state_not_rollback(
            guard.get(&key),
            &normalized_state,
        )?;
        guard.insert(key, normalized_state);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
{
    root_dir: PathBuf,
}

impl FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    fn state_path(&self, world_id: &str, consumer_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, consumer_id) = normalized_schedule_key(world_id, consumer_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{consumer_id}.revocation-dead-letter-replay-rollback-governance-recovery-drill-alert-composite-sequence-cursor-state.json"
        )))
    }
}

impl MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
    for FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorStateStore
{
    fn load(
        &self,
        world_id: &str,
        consumer_id: &str,
    ) -> Result<
        Option<
            MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
        >,
        WorldError,
    > {
        let path = self.state_path(world_id, consumer_id)?;
        if !path.exists() {
            return Ok(None);
        }
        let content = fs::read_to_string(path)?;
        if content.trim().is_empty() {
            return Ok(None);
        }
        let state: MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState =
            serde_json::from_str(&content)?;
        let (normalized_world_id, normalized_consumer_id) =
            normalized_schedule_key(world_id, consumer_id)?;
        if state.world_id != normalized_world_id || state.consumer_id != normalized_consumer_id {
            return Err(WorldError::DistributedValidationFailed {
                reason: "membership revocation dead-letter replay rollback governance recovery drill alert composite sequence cursor state file contains mismatched world_id or consumer_id".to_string(),
            });
        }
        Ok(Some(state))
    }

    fn save(
        &self,
        state: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
    ) -> Result<(), WorldError> {
        let (normalized_world_id, normalized_consumer_id) =
            normalized_schedule_key(&state.world_id, &state.consumer_id)?;
        let path = self.state_path(&normalized_world_id, &normalized_consumer_id)?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let normalized_since_node_id = match state.since_node_id.as_deref() {
            Some(node_id) => {
                let (_, normalized_node_id) =
                    normalized_schedule_key(&normalized_world_id, node_id)?;
                Some(normalized_node_id)
            }
            None => None,
        };
        let normalized_state =
            MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState {
                world_id: normalized_world_id,
                consumer_id: normalized_consumer_id,
                since_event_at_ms: state.since_event_at_ms,
                since_node_id: normalized_since_node_id,
                since_node_event_offset: state.since_node_event_offset,
            };
        let existing_state = self.load(&normalized_state.world_id, &normalized_state.consumer_id)?;
        ensure_composite_sequence_cursor_state_not_rollback(
            existing_state.as_ref(),
            &normalized_state,
        )?;
        crate::util::write_bytes_atomic(&path, &serde_json::to_vec(&normalized_state)?)?;
        Ok(())
    }
}

fn compare_composite_sequence_cursor(
    left_since_event_at_ms: i64,
    left_since_node_id: Option<&str>,
    left_since_node_event_offset: usize,
    right_since_event_at_ms: i64,
    right_since_node_id: Option<&str>,
    right_since_node_event_offset: usize,
) -> std::cmp::Ordering {
    left_since_event_at_ms
        .cmp(&right_since_event_at_ms)
        .then_with(|| left_since_node_id.cmp(&right_since_node_id))
        .then_with(|| left_since_node_event_offset.cmp(&right_since_node_event_offset))
}

fn ensure_composite_sequence_cursor_state_not_rollback(
    previous: Option<
        &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
    >,
    next: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventCompositeSequenceCursorState,
) -> Result<(), WorldError> {
    if let Some(previous) = previous {
        let ordering = compare_composite_sequence_cursor(
            previous.since_event_at_ms,
            previous.since_node_id.as_deref(),
            previous.since_node_event_offset,
            next.since_event_at_ms,
            next.since_node_id.as_deref(),
            next.since_node_event_offset,
        );
        if ordering == std::cmp::Ordering::Greater {
            return Err(WorldError::DistributedValidationFailed {
                reason: format!(
                    "membership revocation dead-letter replay rollback governance recovery drill alert composite sequence cursor state cannot rollback for world {} consumer {}",
                    next.world_id, next.consumer_id
                ),
            });
        }
    }
    Ok(())
}
