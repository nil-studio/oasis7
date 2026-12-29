use super::*;
use crate::tiered_file_log;
use oasis7_cas::LocalCasStore;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

pub trait MembershipRevocationAlertSink {
    fn emit(&self, alert: &MembershipRevocationAnomalyAlert) -> Result<(), WorldError>;
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationAlertSink {
    alerts: Arc<Mutex<Vec<MembershipRevocationAnomalyAlert>>>,
}

impl InMemoryMembershipRevocationAlertSink {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn list(&self) -> Result<Vec<MembershipRevocationAnomalyAlert>, WorldError> {
        let guard = self
            .alerts
            .lock()
            .map_err(|_| WorldError::Io("membership revocation alert sink lock poisoned".into()))?;
        Ok(guard.clone())
    }
}

impl MembershipRevocationAlertSink for InMemoryMembershipRevocationAlertSink {
    fn emit(&self, alert: &MembershipRevocationAnomalyAlert) -> Result<(), WorldError> {
        let mut guard = self
            .alerts
            .lock()
            .map_err(|_| WorldError::Io("membership revocation alert sink lock poisoned".into()))?;
        guard.push(alert.clone());
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationAlertSink {
    root_dir: PathBuf,
    cas_store: LocalCasStore,
}

const REVOCATION_ALERT_HOT_MAX_RECORDS: usize = 4096;
const REVOCATION_ALERT_COLD_SEGMENT_MAX_LINES: usize = 256;

impl FileMembershipRevocationAlertSink {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self {
            cas_store: LocalCasStore::new(root_dir.join("cas")),
            root_dir,
        })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn world_log_path(&self, world_id: &str) -> Result<PathBuf, WorldError> {
        let world_id = membership_logic::normalized_world_id(world_id)?;
        Ok(self
            .root_dir
            .join(format!("{world_id}.revocation-alerts.jsonl")))
    }

    fn world_cold_refs_path(&self, world_id: &str) -> Result<PathBuf, WorldError> {
        let world_id = membership_logic::normalized_world_id(world_id)?;
        Ok(self
            .root_dir
            .join(format!("{world_id}.revocation-alerts.cold.refs.jsonl")))
    }

    pub fn list(
        &self,
        world_id: &str,
    ) -> Result<Vec<MembershipRevocationAnomalyAlert>, WorldError> {
        let path = self.world_log_path(world_id)?;
        let cold_refs_path = self.world_cold_refs_path(world_id)?;
        let lines = tiered_file_log::collect_jsonl_lines_with_cas_refs(
            path.as_path(),
            cold_refs_path.as_path(),
            &self.cas_store,
        )?;
        let mut alerts = Vec::new();
        for line in lines {
            alerts.push(serde_json::from_str(line.as_str())?);
        }
        Ok(alerts)
    }
}

impl MembershipRevocationAlertSink for FileMembershipRevocationAlertSink {
    fn emit(&self, alert: &MembershipRevocationAnomalyAlert) -> Result<(), WorldError> {
        let path = self.world_log_path(&alert.world_id)?;
        let cold_refs_path = self.world_cold_refs_path(&alert.world_id)?;
        let line = serde_json::to_string(alert)?;
        tiered_file_log::append_jsonl_line_with_cas_offload(
            path.as_path(),
            cold_refs_path.as_path(),
            &self.cas_store,
            REVOCATION_ALERT_HOT_MAX_RECORDS,
            REVOCATION_ALERT_COLD_SEGMENT_MAX_LINES,
            line.as_str(),
        )
    }
}

pub trait MembershipRevocationScheduleStateStore {
    fn load(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationReconcileScheduleState, WorldError>;

    fn save(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationReconcileScheduleState,
    ) -> Result<(), WorldError>;
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationScheduleStateStore {
    states: Arc<Mutex<BTreeMap<(String, String), MembershipRevocationReconcileScheduleState>>>,
}

impl InMemoryMembershipRevocationScheduleStateStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl MembershipRevocationScheduleStateStore for InMemoryMembershipRevocationScheduleStateStore {
    fn load(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationReconcileScheduleState, WorldError> {
        crate::util::load_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            "membership revocation schedule store lock poisoned",
        )
    }

    fn save(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationReconcileScheduleState,
    ) -> Result<(), WorldError> {
        crate::util::save_scoped_state(
            &self.states,
            normalized_schedule_key(world_id, node_id)?,
            state,
            "membership revocation schedule store lock poisoned",
        )
    }
}

#[derive(Debug, Clone)]
pub struct FileMembershipRevocationScheduleStateStore {
    root_dir: PathBuf,
}

impl FileMembershipRevocationScheduleStateStore {
    pub fn new(root_dir: impl Into<PathBuf>) -> Result<Self, WorldError> {
        let root_dir = root_dir.into();
        fs::create_dir_all(&root_dir)?;
        Ok(Self { root_dir })
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }

    fn state_path(&self, world_id: &str, node_id: &str) -> Result<PathBuf, WorldError> {
        let (world_id, node_id) = normalized_schedule_key(world_id, node_id)?;
        Ok(self.root_dir.join(format!(
            "{world_id}.{node_id}.revocation-schedule-state.json"
        )))
    }
}

impl MembershipRevocationScheduleStateStore for FileMembershipRevocationScheduleStateStore {
    fn load(
        &self,
        world_id: &str,
        node_id: &str,
    ) -> Result<MembershipRevocationReconcileScheduleState, WorldError> {
        crate::util::read_json_or_default(&self.state_path(world_id, node_id)?)
    }

    fn save(
        &self,
        world_id: &str,
        node_id: &str,
        state: &MembershipRevocationReconcileScheduleState,
    ) -> Result<(), WorldError> {
        crate::util::write_compact_json_to_path(state, &self.state_path(world_id, node_id)?)
    }
}

pub trait MembershipRevocationScheduleCoordinator {
    fn acquire(
        &self,
        world_id: &str,
        node_id: &str,
        now_ms: i64,
        lease_ttl_ms: i64,
    ) -> Result<bool, WorldError>;

    fn release(&self, world_id: &str, node_id: &str) -> Result<(), WorldError>;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct InMemoryCoordinatorLease {
    holder_node_id: String,
    expires_at_ms: i64,
}

#[derive(Debug, Clone, Default)]
pub struct InMemoryMembershipRevocationScheduleCoordinator {
    leases: Arc<Mutex<BTreeMap<String, InMemoryCoordinatorLease>>>,
}

impl InMemoryMembershipRevocationScheduleCoordinator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn holder_node(&self, world_id: &str) -> Result<Option<String>, WorldError> {
        let world_id = membership_logic::normalized_world_id(world_id)?;
        let guard = self.leases.lock().map_err(|_| {
            WorldError::Io("membership revocation coordinator lock poisoned".into())
        })?;
        Ok(guard
            .get(&world_id)
            .map(|lease| lease.holder_node_id.clone()))
    }
}

impl MembershipRevocationScheduleCoordinator for InMemoryMembershipRevocationScheduleCoordinator {
    fn acquire(
        &self,
        world_id: &str,
        node_id: &str,
        now_ms: i64,
        lease_ttl_ms: i64,
    ) -> Result<bool, WorldError> {
        validate_coordinator_lease_ttl_ms(lease_ttl_ms)?;
        let world_id = membership_logic::normalized_world_id(world_id)?;
        let node_id = normalized_node_id(node_id)?;

        let mut guard = self.leases.lock().map_err(|_| {
            WorldError::Io("membership revocation coordinator lock poisoned".into())
        })?;

        if let Some(existing) = guard.get(&world_id) {
            let lease_active = now_ms < existing.expires_at_ms;
            if lease_active && existing.holder_node_id != node_id {
                return Ok(false);
            }
        }

        let expires_at_ms = checked_coordinator_lease_expiry(now_ms, lease_ttl_ms)?;

        guard.insert(
            world_id,
            InMemoryCoordinatorLease {
                holder_node_id: node_id,
                expires_at_ms,
            },
        );
        Ok(true)
    }

    fn release(&self, world_id: &str, node_id: &str) -> Result<(), WorldError> {
        let world_id = membership_logic::normalized_world_id(world_id)?;
        let node_id = normalized_node_id(node_id)?;

        let mut guard = self.leases.lock().map_err(|_| {
            WorldError::Io("membership revocation coordinator lock poisoned".into())
        })?;

        let should_remove = guard
            .get(&world_id)
            .map(|lease| lease.holder_node_id == node_id)
            .unwrap_or(false);
        if should_remove {
            guard.remove(&world_id);
        }
        Ok(())
    }
}
