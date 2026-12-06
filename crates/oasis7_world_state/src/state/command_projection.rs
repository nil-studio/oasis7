//! Borrowed state serialization for trusted module-command preparation.
//!
//! A command stage owns only changed map entries and agent cells.  These
//! projections overlay those values while hashing without constructing a
//! second `WorldState`.

use super::super::agent_cell::AgentCell;
use oasis7_agent_api::world_action::ResourceKind;
use serde::Serialize;
use serde::ser::SerializeMap;
use std::collections::BTreeMap;

/// Changed state projections owned by a trusted command stage.
#[derive(Debug, Clone, Copy)]
pub struct CommandStateOverlay<'a> {
    /// The actual candidate clock, when preparation advances the base tick.
    pub time: Option<u64>,
    pub module_states: &'a BTreeMap<String, Vec<u8>>,
    pub resources: &'a BTreeMap<ResourceKind, i64>,
    pub agents: &'a BTreeMap<String, AgentCell>,
}

pub struct CommandAgentMapProjection<'a> {
    pub agents: &'a BTreeMap<String, AgentCell>,
    pub updates: &'a BTreeMap<String, AgentCell>,
}

impl Serialize for CommandAgentMapProjection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.agents.len()))?;
        for (agent_id, cell) in self.agents {
            map.serialize_entry(agent_id, self.updates.get(agent_id).unwrap_or(cell))?;
        }
        map.end()
    }
}

pub struct CommandResourceMapProjection<'a> {
    pub resources: &'a BTreeMap<ResourceKind, i64>,
    pub updates: &'a BTreeMap<ResourceKind, i64>,
}

impl Serialize for CommandResourceMapProjection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let added = self
            .updates
            .keys()
            .filter(|key| !self.resources.contains_key(*key))
            .count();
        let mut map = serializer.serialize_map(Some(self.resources.len() + added))?;
        for (key, value) in self.resources {
            map.serialize_entry(key, self.updates.get(key).unwrap_or(value))?;
        }
        for (key, value) in self.updates {
            if !self.resources.contains_key(key) {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

pub struct CommandModuleStateMapProjection<'a> {
    pub module_states: &'a BTreeMap<String, Vec<u8>>,
    pub updates: &'a BTreeMap<String, Vec<u8>>,
}

impl Serialize for CommandModuleStateMapProjection<'_> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        let added = self
            .updates
            .keys()
            .filter(|key| !self.module_states.contains_key(*key))
            .count();
        let mut map = serializer.serialize_map(Some(self.module_states.len() + added))?;
        for (key, value) in self.module_states {
            map.serialize_entry(key, self.updates.get(key).unwrap_or(value))?;
        }
        for (key, value) in self.updates {
            if !self.module_states.contains_key(key) {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

/// A command changes only the payer's stock and activity clock. Other cell
/// children remain borrowed, including historical mailbox and intent values.
#[derive(Debug)]
pub struct CommandAgentResourceUpdate {
    pub resources: oasis7_agent_api::world_resource::ResourceStock,
    pub last_active: u64,
}

pub(super) struct CommandAgentResourceMapProjection<'a> {
    pub agents: &'a BTreeMap<String, AgentCell>,
    pub updates: &'a BTreeMap<String, CommandAgentResourceUpdate>,
}
impl Serialize for CommandAgentResourceMapProjection<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = serializer.serialize_map(Some(self.agents.len()))?;
        for (key, cell) in self.agents {
            if let Some(update) = self.updates.get(key) {
                map.serialize_entry(key, &ResourceCell { cell, update })?;
            } else {
                map.serialize_entry(key, cell)?;
            }
        }
        map.end()
    }
}
struct ResourceCell<'a> {
    cell: &'a AgentCell,
    update: &'a CommandAgentResourceUpdate,
}
impl Serialize for ResourceCell<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // Exhaustive patterns keep both borrowed serializers coupled to the
        // actual schemas when fields are added; no child is cloned or omitted.
        let AgentCell {
            state,
            mailbox,
            last_active: _,
            activity,
            intent,
        } = self.cell;
        let mut out = serializer.serialize_struct(
            "AgentCell",
            3 + usize::from(activity.is_some()) + usize::from(intent.is_some()),
        )?;
        out.serialize_field(
            "state",
            &ResourceState {
                state,
                update: self.update,
            },
        )?;
        out.serialize_field("mailbox", mailbox)?;
        out.serialize_field("last_active", &self.update.last_active)?;
        if activity.is_some() {
            out.serialize_field("activity", activity)?;
        }
        if intent.is_some() {
            out.serialize_field("intent", intent)?;
        }
        out.end()
    }
}
struct ResourceState<'a> {
    state: &'a crate::agent_state::AgentState,
    update: &'a CommandAgentResourceUpdate,
}
impl Serialize for ResourceState<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let crate::agent_state::AgentState {
            agent_id,
            pos,
            body,
            resources: _,
            body_view,
            body_state,
        } = self.state;
        let mut out = serializer.serialize_struct("AgentState", 6)?;
        out.serialize_field("agent_id", agent_id)?;
        out.serialize_field("pos", pos)?;
        out.serialize_field("body", body)?;
        out.serialize_field("resources", &self.update.resources)?;
        out.serialize_field("body_view", body_view)?;
        out.serialize_field("body_state", body_state)?;
        out.end()
    }
}

#[cfg(test)]
mod resource_tests {
    use super::*;

    #[test]
    fn resource_patch_matches_old_cell_and_complete_state_bytes() {
        use crate::{
            agent_state::AgentState,
            state::{WorldState, WorldStateProjection},
        };
        use oasis7_agent_api::world_action::GeoPos;
        let mut base = WorldState::default();
        let mut cell = AgentCell::new(AgentState::new("payer", GeoPos::new(3, 4, 5)), 7);
        cell.state.body.kind = "unchanged-body".repeat(1024);
        cell.mailbox
            .push_back(crate::events::DomainEvent::ModuleTickScheduleUpdated {
                instance_id: "historical-mailbox".repeat(128),
                next_tick: Some(91),
            });
        let mut activity = crate::agent_cell::AgentActivityV1::idle(13);
        activity.operation_kind = Some("retained-activity".repeat(128));
        cell.activity = Some(activity);
        cell.intent = Some(
            serde_json::from_value(serde_json::json!({
                "schema_version": 2, "agent_id": "payer", "intent_id": "historical",
                "kind": "move", "summary": "unchanged-intent".repeat(256),
                "status": "accepted", "source": "client", "logical_time": 4,
                "event_seq": 8, "updated_at": 7
            }))
            .unwrap(),
        );
        cell.state.resources.amounts.insert(ResourceKind::Data, -9);
        cell.state
            .resources
            .amounts
            .insert(ResourceKind::Electricity, 0);
        base.agents.insert("payer".into(), cell.clone());
        for resources in [cell.state.resources.clone(), Default::default()] {
            let updates = BTreeMap::from([(
                "payer".into(),
                CommandAgentResourceUpdate {
                    resources: resources.clone(),
                    last_active: 99,
                },
            )]);
            let mut expected = base.clone();
            let target = expected.agents.get_mut("payer").unwrap();
            target.state.resources = resources;
            target.last_active = 99;
            assert_eq!(
                serde_cbor::to_vec(&ResourceCell {
                    cell: &cell,
                    update: &updates["payer"]
                })
                .unwrap(),
                serde_cbor::to_vec(target).unwrap()
            );
            assert_eq!(
                serde_cbor::to_vec(
                    &WorldStateProjection::borrowed(&base).with_command_agent_resources(&updates)
                )
                .unwrap(),
                serde_cbor::to_vec(&expected).unwrap()
            );
        }
        assert_eq!(base.agents["payer"], cell);
    }
}
