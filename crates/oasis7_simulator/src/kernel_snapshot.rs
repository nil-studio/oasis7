//! Native kernel persistence values, independent of host archive extensions.
use super::kernel::{ChunkRuntimeConfig, WorldEventKind};
use super::types::{
    ActionEnvelope, ActionId, CHUNK_GENERATION_SCHEMA_VERSION, JOURNAL_VERSION, SNAPSHOT_VERSION,
    WorldEventId, WorldTime,
};
use super::world_model::{WorldConfig, WorldModel};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelSnapshot {
    pub version: u32,
    pub chunk_generation_schema_version: u32,
    pub time: WorldTime,
    pub config: WorldConfig,
    pub model: WorldModel,
    pub chunk_runtime: ChunkRuntimeConfig,
    pub intel_ttl_ticks: WorldTime,
    pub next_event_id: WorldEventId,
    pub next_action_id: ActionId,
    pub pending_actions: Vec<ActionEnvelope>,
    pub journal_len: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelEvent {
    pub id: WorldEventId,
    pub time: WorldTime,
    pub kind: WorldEventKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(bound(serialize = "R: Serialize", deserialize = "R: Deserialize<'de>"))]
pub struct CompositeWorldEvent<R = serde_json::Value> {
    pub id: WorldEventId,
    pub time: WorldTime,
    pub kind: WorldEventKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runtime_event: Option<R>,
}

impl<R> CompositeWorldEvent<R> {
    pub fn into_kernel_parts(self) -> (KernelEvent, Option<R>) {
        (
            KernelEvent {
                id: self.id,
                time: self.time,
                kind: self.kind,
            },
            self.runtime_event,
        )
    }

    pub fn from_kernel_parts(kernel: KernelEvent, runtime_event: Option<R>) -> Self {
        Self {
            id: kernel.id,
            time: kernel.time,
            kind: kernel.kind,
            runtime_event,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelJournal {
    pub version: u32,
    pub events: Vec<KernelEvent>,
}

impl KernelSnapshot {
    pub fn validate_version(&self) -> Result<(), super::persist_error::PersistError> {
        Self::validate_versions(self.version, self.chunk_generation_schema_version)
    }

    /// Check both native and host archive headers before restoring any state.
    pub fn validate_versions(
        version: u32,
        chunk_generation_schema_version: u32,
    ) -> Result<(), super::persist_error::PersistError> {
        validate_version("snapshot", version, SNAPSHOT_VERSION)?;
        validate_version(
            "chunk_generation_schema",
            chunk_generation_schema_version,
            CHUNK_GENERATION_SCHEMA_VERSION,
        )
    }
}
impl KernelJournal {
    pub fn validate_version(&self) -> Result<(), super::persist_error::PersistError> {
        validate_version("journal", self.version, JOURNAL_VERSION)
    }
}
fn validate_version(
    kind: &str,
    version: u32,
    expected: u32,
) -> Result<(), super::persist_error::PersistError> {
    if version == expected {
        Ok(())
    } else {
        Err(super::persist_error::PersistError::UnsupportedVersion {
            kind: kind.into(),
            version,
            expected,
        })
    }
}
