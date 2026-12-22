//! Recovery drill alert event bus implementations and aggregated collection helpers.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use oasis7_cas::LocalCasStore;
use serde::{Deserialize, Serialize};

use super::super::super::error::WorldError;
use super::super::super::membership_reconciliation::MembershipRevocationAlertSeverity;
use super::super::normalized_schedule_key;
use super::super::replay_archive_tiered::MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertRunReport;
use crate::tiered_file_log;

type RecoveryDrillAlertEvents = Arc<
    Mutex<
        BTreeMap<
            (String, String),
            Vec<MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent>,
        >,
    >,
>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome {
    Emitted,
    SuppressedCooldown,
    SuppressedNoAnomaly,
    SkippedNoDrill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent {
    pub world_id: String,
    pub node_id: String,
    pub event_at_ms: i64,
    pub outcome:
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reasons: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub severity: Option<MembershipRevocationAlertSeverity>,
}

pub trait MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus {
    fn publish(
        &self,
        world_id: &str,
        node_id: &str,
        event: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent,
    ) -> Result<(), WorldError>;

    fn list(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<
        Vec<MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent>,
        WorldError,
    >;
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
{
    events: RecoveryDrillAlertEvents,
}

impl InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
    for InMemoryMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
{
    fn publish(
        &self,
        world_id: &str,
        node_id: &str,
        event: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent,
    ) -> Result<(), WorldError> {
        let key = normalized_schedule_key(world_id, node_id)?;
        let mut guard = self.events.lock().map_err(|_| {
            WorldError::Io(
                "membership revocation dead-letter replay rollback governance recovery drill alert event bus lock poisoned"
                    .into(),
            )
        })?;
        guard.entry(key).or_default().push(event.clone());
        Ok(())
    }

    fn list(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<
        Vec<MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent>,
        WorldError,
    > {
        let key = normalized_schedule_key(world_id, node_id)?;
        let guard = self.events.lock().map_err(|_| {
            WorldError::Io(
                "membership revocation dead-letter replay rollback governance recovery drill alert event bus lock poisoned"
                    .into(),
            )
        })?;
        Ok(guard.get(&key).cloned().unwrap_or_default())
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus {
    root_dir: PathBuf,
    cas_store: LocalCasStore,
}

impl FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self {
            cas_store: LocalCasStore::new(root_dir.join("cas")),
            root_dir,
        })
    }

    fn event_path(&self, world_id: &str, node_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, node_id) = normalized_schedule_key(world_id, node_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{node_id}.revocation-dead-letter-replay-rollback-governance-recovery-drill-alert-event.jsonl"
        )))
    }

    fn event_cold_refs_path(&self, world_id: &str, node_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, node_id) = normalized_schedule_key(world_id, node_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{node_id}.revocation-dead-letter-replay-rollback-governance-recovery-drill-alert-event.cold.refs.jsonl"
        )))
    }
}

const RECOVERY_DRILL_ALERT_EVENT_HOT_MAX_RECORDS: usize = 4096;
const RECOVERY_DRILL_ALERT_EVENT_COLD_SEGMENT_MAX_LINES: usize = 256;

impl MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
    for FileMembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
{
    fn publish(
        &self,
        world_id: &str,
        node_id: &str,
        event: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent,
    ) -> Result<(), WorldError> {
        let path = self.event_path(world_id, node_id)?;
        let cold_refs_path = self.event_cold_refs_path(world_id, node_id)?;
        let line = serde_json::to_string(event)?;
        tiered_file_log::append_jsonl_line_with_cas_offload(
            path.as_path(),
            cold_refs_path.as_path(),
            &self.cas_store,
            RECOVERY_DRILL_ALERT_EVENT_HOT_MAX_RECORDS,
            RECOVERY_DRILL_ALERT_EVENT_COLD_SEGMENT_MAX_LINES,
            line.as_str(),
        )
    }

    fn list(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<
        Vec<MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent>,
        WorldError,
    > {
        let path = self.event_path(world_id, node_id)?;
        let cold_refs_path = self.event_cold_refs_path(world_id, node_id)?;
        let lines = tiered_file_log::collect_jsonl_lines_with_cas_refs(
            path.as_path(),
            cold_refs_path.as_path(),
            &self.cas_store,
        )?;
        let mut events = Vec::new();
        for line in lines {
            events.push(serde_json::from_str(line.as_str())?);
        }
        Ok(events)
    }
}

pub(super) fn collect_governance_recovery_drill_alert_events_aggregated(
    world_id: &str,
    node_ids: &[String],
    min_event_at_ms: Option<i64>,
    outcomes: &[MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome],
    event_bus: &(
         dyn MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventBus
             + Send
             + Sync
     ),
) -> Result<
    Vec<MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent>,
    WorldError,
> {
    if node_ids.is_empty() {
        return Err(WorldError::DistributedValidationFailed {
            reason: "membership revocation dead-letter rollback governance recovery drill alert event aggregate query requires at least one node_id".to_string(),
        });
    }
    let first_node_id = node_ids.first().ok_or_else(|| WorldError::DistributedValidationFailed {
        reason: "membership revocation dead-letter rollback governance recovery drill alert event aggregate query requires at least one node_id".to_string(),
    })?;
    let (normalized_world_id, _) = normalized_schedule_key(world_id, first_node_id)?;
    let mut queried_nodes = BTreeSet::new();
    for node_id in node_ids {
        let (_, node_id) = normalized_schedule_key(&normalized_world_id, node_id)?;
        queried_nodes.insert(node_id);
    }
    let mut events = Vec::new();
    for node_id in queried_nodes {
        let node_events = event_bus.list(&normalized_world_id, &node_id)?;
        for event in node_events {
            if event.world_id != normalized_world_id || event.node_id != node_id {
                continue;
            }
            if let Some(min_event_at_ms) = min_event_at_ms
                && event.event_at_ms < min_event_at_ms
            {
                continue;
            }
            if !outcomes.is_empty() && !outcomes.contains(&event.outcome) {
                continue;
            }
            events.push(event);
        }
    }
    Ok(events)
}

pub(super) fn governance_recovery_drill_alert_event_outcome_label(
    outcome: MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome,
) -> &'static str {
    match outcome {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::Emitted => "emitted",
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SuppressedCooldown => "suppressed_cooldown",
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SuppressedNoAnomaly => "suppressed_no_anomaly",
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SkippedNoDrill => "skipped_no_drill",
    }
}

pub(super) fn alert_event_from_run_report(
    event_at_ms: i64,
    run_report: &MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertRunReport,
) -> MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent {
    let outcome = if !run_report.drill_executed {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SkippedNoDrill
    } else if !run_report.anomaly_detected {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SuppressedNoAnomaly
    } else if run_report.alert_emitted {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::Emitted
    } else if run_report.cooldown_blocked {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SuppressedCooldown
    } else {
        MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEventOutcome::SuppressedNoAnomaly
    };
    let severity = if !run_report.anomaly_detected {
        None
    } else if run_report
        .reasons
        .iter()
        .any(|reason| reason == "emergency_history_detected")
    {
        Some(MembershipRevocationAlertSeverity::Critical)
    } else {
        Some(MembershipRevocationAlertSeverity::Warn)
    };
    MembershipRevocationDeadLetterReplayRollbackGovernanceRecoveryDrillAlertEvent {
        world_id: run_report.world_id.clone(),
        node_id: run_report.node_id.clone(),
        event_at_ms,
        outcome,
        reasons: run_report.reasons.clone(),
        severity,
    }
}
