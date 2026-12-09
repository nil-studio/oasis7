//! Native continuation lifecycle fields shared by Hot and the paid trace.
use crate::cognition_scheduler::SchedulerWakeV1;
use crate::cognition_wake::{AgentContinuation, ContinuationStatusV1};
use serde::{Serialize, Serializer, ser::SerializeMap};

#[path = "paid_cognition_journal.rs"]
#[allow(dead_code)] // dark: #8600, root installation follows this trace preparation.
pub(super) mod paid;

pub(super) const EVENT_SCHEMA: &str = "cognition-journal-event.v1";
pub(super) const PAYLOAD_DOMAIN: &str = "oasis7.cognition.event-payload.v1";
pub(super) const EVENT_DOMAIN: &str = "oasis7.cognition.event.v1";
pub(super) const HEAD_DOMAIN: &str = "oasis7.cognition.journal-head.v1";

#[derive(Clone, Copy)]
pub(super) struct LifecycleDetails<'a> {
    pub(super) continuation: &'a AgentContinuation,
    pub(super) status: ContinuationStatusV1,
    pub(super) status_digest: Option<&'a str>,
    pub(super) scheduler_policy_digest: &'a str,
    pub(super) cursor_seq: u64,
    pub(super) wake: Option<&'a SchedulerWakeV1>,
}

impl LifecycleDetails<'_> {
    fn fields(&self) -> usize {
        11 + if self.wake.is_some() { 2 } else { 0 }
    }

    fn write<M: SerializeMap>(&self, map: &mut M, world_id: &str) -> Result<(), M::Error> {
        let row = self.continuation;
        map.serialize_entry("continuation_id", &row.continuation_id)?;
        map.serialize_entry("wake_id", &row.wake_id)?;
        map.serialize_entry("world_id", world_id)?;
        map.serialize_entry("agent_id", &row.agent_id)?;
        map.serialize_entry("agent_session_id", &row.agent_session_id)?;
        map.serialize_entry("agent_turn_id", &row.agent_turn_id)?;
        map.serialize_entry("decision_request_id", &row.decision_request_id)?;
        map.serialize_entry("status", &self.status)?;
        map.serialize_entry("continuation_status_digest", &self.status_digest)?;
        map.serialize_entry("scheduler_policy_digest", self.scheduler_policy_digest)?;
        map.serialize_entry("cursor_seq", &self.cursor_seq)?;
        if let Some(wake) = self.wake {
            map.serialize_entry("scheduler_action", "deactivated")?;
            map.serialize_entry("wake", wake)?;
        }
        Ok(())
    }
}

impl Serialize for LifecycleDetails<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.fields()))?;
        self.write(&mut map, &self.continuation.world_id)?;
        map.end()
    }
}
