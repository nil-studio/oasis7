use super::super::KernelEvent;
use super::super::types::{ActionEnvelope, ActionId, WorldEventId, WorldTime};
use super::super::world_model::{WorldConfig, WorldModel};
use super::{ChunkRuntimeConfig, WorldKernel};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::VecDeque;

/// Complete serializable kernel state, excluding process-local capabilities and caches.
/// A host may decode its composite events before splitting out the native journal.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KernelState<E = KernelEvent> {
    pub time: WorldTime,
    pub config: WorldConfig,
    pub next_event_id: WorldEventId,
    pub next_action_id: ActionId,
    pub pending_actions: VecDeque<ActionEnvelope>,
    pub journal: Vec<E>,
    pub model: WorldModel,
    pub chunk_runtime: ChunkRuntimeConfig,
    pub intel_ttl_ticks: WorldTime,
}

impl Serialize for WorldKernel {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.serialize_with_journal(serializer, &self.journal)
    }
}

impl<'de> Deserialize<'de> for WorldKernel {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        KernelState::deserialize(deserializer).map(Self::from_state)
    }
}

impl WorldKernel {
    /// Hosts can supply a borrowed journal view with sidecars. All other
    /// fields come directly from this kernel, without taking a snapshot.
    pub fn serialize_with_journal<S: Serializer>(
        &self,
        serializer: S,
        journal: impl Serialize,
    ) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        #[serde(rename = "WorldKernel")]
        struct StateRef<'a, J> {
            time: WorldTime,
            config: &'a WorldConfig,
            next_event_id: WorldEventId,
            next_action_id: ActionId,
            pending_actions: &'a VecDeque<ActionEnvelope>,
            journal: J,
            model: &'a WorldModel,
            chunk_runtime: &'a ChunkRuntimeConfig,
            intel_ttl_ticks: WorldTime,
        }
        StateRef {
            time: self.time,
            config: &self.config,
            next_event_id: self.next_event_id,
            next_action_id: self.next_action_id,
            pending_actions: &self.pending_actions,
            journal,
            model: &self.model,
            chunk_runtime: &self.chunk_runtime,
            intel_ttl_ticks: self.intel_ttl_ticks,
        }
        .serialize(serializer)
    }

    pub fn state(&self) -> KernelState {
        KernelState {
            time: self.time,
            config: self.config.clone(),
            next_event_id: self.next_event_id,
            next_action_id: self.next_action_id,
            pending_actions: self.pending_actions.clone(),
            journal: self.journal.clone(),
            model: self.model.clone(),
            chunk_runtime: self.chunk_runtime.clone(),
            intel_ttl_ticks: self.intel_ttl_ticks,
        }
    }
    pub fn into_state(self) -> KernelState {
        KernelState {
            time: self.time,
            config: self.config,
            next_event_id: self.next_event_id,
            next_action_id: self.next_action_id,
            pending_actions: self.pending_actions,
            journal: self.journal,
            model: self.model,
            chunk_runtime: self.chunk_runtime,
            intel_ttl_ticks: self.intel_ttl_ticks,
        }
    }
    /// Direct state restores exact values. Use `from_kernel_snapshot` for
    /// versioned archives with validation and normalization.
    pub fn from_state(state: KernelState) -> Self {
        state.into_kernel_with_journal(|events| (events, ())).0
    }
}

impl<E> KernelState<E> {
    /// Split host-only extensions before installing the native journal.
    pub fn into_kernel_with_journal<T>(
        self,
        split: impl FnOnce(Vec<E>) -> (Vec<KernelEvent>, T),
    ) -> (WorldKernel, T) {
        let (journal, extensions) = split(self.journal);
        let kernel = WorldKernel {
            time: self.time,
            config: self.config,
            next_event_id: self.next_event_id,
            next_action_id: self.next_action_id,
            pending_actions: self.pending_actions,
            journal,
            model: self.model,
            chunk_runtime: self.chunk_runtime,
            intel_ttl_ticks: self.intel_ttl_ticks,
            intel_cache: Default::default(),
            last_intent_batch_report: None,
            rule_hooks: Default::default(),
            source_compiler: Default::default(),
        };
        (kernel, extensions)
    }
}
