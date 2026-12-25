//! Concrete borrowed fields of the current native Tick candidate.
//! These views serialize DATA and confer no source or execution qualification.
use super::*;
use oasis7_agent_api::world_resource::{ResourceKind, ResourceStock};
use serde::ser::{SerializeMap, SerializeSeq, SerializeStruct};
use serde::{Serialize, Serializer};
use std::collections::VecDeque;

/// Absolute updates from the current Actor row. Zero removes a stock key.
#[derive(Debug, Default, Clone, Copy)]
pub struct TickAgentResourceEdits {
    pub electricity: Option<i64>,
    pub data: Option<i64>,
}

#[derive(Debug)]
pub struct TickAgentFields<'a> {
    pub id: &'a str,
    pub cell: &'a AgentCell,
    pub pos: oasis7_agent_api::world_action::GeoPos,
    pub last_active: u64,
    pub activity: Option<&'a crate::agent_cell::AgentActivityV1>,
    pub resources: &'a ResourceStock,
    pub resource_edits: TickAgentResourceEdits,
    pub body_view: &'a crate::agent_state::BodyKernelView,
    pub body_state: &'a crate::agent_state::AgentBodyState,
    pub mailbox: &'a VecDeque<DomainEvent>,
    pub appended: (&'a [DomainEvent], &'a [DomainEvent]),
}
/// One borrowed factory row. This is serialization DATA, not update authority.
#[derive(Debug)]
pub struct TickFactoryFields<'a> {
    pub terminal: Option<&'a super::FactoryProductionState>,
    pub id: &'a str,
    pub factory: &'a FactoryState,
    pub durability_ppm: i64,
    /// True only if the most recent pause is newer than any staged block.
    pub paused: bool,
    pub followup: super::factory_durability_projection::TickProductionFollowup<'a>,
    pub recipe_start: Option<super::factory_durability_projection::TickRecipeProduction<'a>>,
}
impl Serialize for TickFactoryFields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        super::factory_durability_projection::FactoryDurabilityProjection::new(
            self.factory,
            self.durability_ppm,
        )
        .with_terminal(self.terminal)
        .with_paused_production(self.paused)
        .with_recipe_start(self.recipe_start)
        .with_followup(self.followup)
        .serialize(serializer)
    }
}
struct Factories<'a>(&'a [TickFactoryFields<'a>]);
impl Serialize for Factories<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(self.0.len()))?;
        for row in self.0 {
            out.serialize_entry(row.id, row)?;
        }
        out.end()
    }
}
pub type TickMaterialMaps<'a> = (&'a BTreeMap<String, i64>, &'a BTreeMap<String, i64>);

#[derive(Debug, Clone, Copy)]
pub struct TickStateOverlay<'a> {
    pub time: u64,
    pub agents: &'a [TickAgentFields<'a>],
    pub materials: Option<TickMaterialMaps<'a>>,
    pub factories: Option<&'a [TickFactoryFields<'a>]>,
}
impl TickStateOverlay<'_> {
    pub(super) fn serialize_factories<S: SerializeStruct>(
        &self,
        out: &mut S,
    ) -> Result<(), S::Error> {
        out.serialize_field(
            "factories",
            &Factories(self.factories.expect("factory rows selected")),
        )
    }

    pub(super) fn serialize_agents<S: SerializeStruct>(&self, out: &mut S) -> Result<(), S::Error> {
        out.serialize_field("agents", &Agents(self.agents))
    }
    pub(super) fn serialize_materials<S: SerializeStruct>(
        &self,
        base: &WorldState,
        out: &mut S,
    ) -> Result<(), S::Error> {
        if let Some((compatibility, world)) = self.materials {
            out.serialize_field("materials", compatibility)?;
            out.serialize_field(
                "material_ledgers",
                &Ledgers {
                    base: &base.material_ledgers,
                    world,
                },
            )?;
        } else {
            out.serialize_field("materials", &base.materials)?;
            out.serialize_field("material_ledgers", &base.material_ledgers)?;
        }
        Ok(())
    }
}
struct Agents<'a>(&'a [TickAgentFields<'a>]);
impl Serialize for Agents<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(self.0.len()))?;
        for row in self.0 {
            out.serialize_entry(row.id, row)?;
        }
        out.end()
    }
}
impl Serialize for TickAgentFields<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let AgentCell {
            state: _,
            mailbox: _,
            last_active: _,
            activity: _,
            intent,
        } = self.cell;
        let mut out = serializer.serialize_struct(
            "AgentCell",
            3 + usize::from(self.activity.is_some()) + usize::from(intent.is_some()),
        )?;
        out.serialize_field("state", &State(self))?;
        out.serialize_field("mailbox", &Mailbox(self))?;
        out.serialize_field("last_active", &self.last_active)?;
        if self.activity.is_some() {
            out.serialize_field("activity", &self.activity)?;
        }
        if intent.is_some() {
            out.serialize_field("intent", intent)?;
        }
        out.end()
    }
}
struct State<'a, 'b>(&'a TickAgentFields<'b>);
impl Serialize for State<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let crate::agent_state::AgentState {
            agent_id,
            pos: _,
            body,
            resources: _,
            body_view: _,
            body_state: _,
        } = &self.0.cell.state;
        let mut out = serializer.serialize_struct("AgentState", 6)?;
        out.serialize_field("agent_id", agent_id)?;
        out.serialize_field("pos", &self.0.pos)?;
        out.serialize_field("body", body)?;
        let edits = self.0.resource_edits;
        if edits.electricity.is_none() && edits.data.is_none() {
            out.serialize_field("resources", self.0.resources)?;
        } else {
            out.serialize_field("resources", &Stock(self.0.resources, edits))?;
        }
        out.serialize_field("body_view", self.0.body_view)?;
        out.serialize_field("body_state", self.0.body_state)?;
        out.end()
    }
}
struct Stock<'a>(&'a ResourceStock, TickAgentResourceEdits);
impl Serialize for Stock<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let base = &self.0.amounts;
        let select = |kind, change: Option<i64>| match change {
            Some(next) => (next != 0).then_some(next),
            None => base.get(&kind).copied(),
        };
        let entries = [
            (
                ResourceKind::Electricity,
                select(ResourceKind::Electricity, self.1.electricity),
            ),
            (ResourceKind::Data, select(ResourceKind::Data, self.1.data)),
        ];
        let mut out = serializer.serialize_struct("ResourceStock", 1)?;
        out.serialize_field("amounts", &StockAmounts(entries))?;
        out.end()
    }
}
struct StockAmounts([(ResourceKind, Option<i64>); 2]);
impl Serialize for StockAmounts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_map(Some(
            self.0.iter().filter(|(_, amount)| amount.is_some()).count(),
        ))?;
        for (kind, amount) in &self.0 {
            if let Some(amount) = amount {
                out.serialize_entry(kind, amount)?;
            }
        }
        out.end()
    }
}

struct Mailbox<'a, 'b>(&'a TickAgentFields<'b>);
impl Serialize for Mailbox<'_, '_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let row = self.0;
        let count = row
            .mailbox
            .len()
            .checked_add(row.appended.0.len())
            .and_then(|n| n.checked_add(row.appended.1.len()))
            .ok_or_else(|| serde::ser::Error::custom("tick mailbox length overflow"))?;
        let mut out = serializer.serialize_seq(Some(count))?;
        for event in row
            .mailbox
            .iter()
            .chain(row.appended.0)
            .chain(row.appended.1)
        {
            out.serialize_element(event)?;
        }
        out.end()
    }
}
struct Ledgers<'a> {
    base: &'a BTreeMap<MaterialLedgerId, BTreeMap<String, i64>>,
    world: &'a BTreeMap<String, i64>,
}
impl Serialize for Ledgers<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let key = MaterialLedgerId::world();
        let count = self.base.len() + usize::from(!self.base.contains_key(&key));
        let mut out = serializer.serialize_map(Some(count))?;
        let mut emitted = false;
        for (id, value) in self.base {
            if !emitted && id >= &key {
                out.serialize_entry(&key, self.world)?;
                emitted = true;
            }
            if id != &key {
                out.serialize_entry(id, value)?;
            }
        }
        if !emitted {
            out.serialize_entry(&key, self.world)?;
        }
        out.end()
    }
}

#[cfg(all(test, feature = "test_tier_full"))]
#[path = "tick_projection_tests.rs"]
mod body_projection_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tick_overlay_preserves_clock_and_rejects_conflicting_actor_sources() {
        let state = WorldState::default();
        let states = BTreeMap::new();
        let resources = BTreeMap::new();
        let agents = BTreeMap::from([(
            "competing-agent".into(),
            AgentCell::new(
                crate::agent_state::AgentState::new(
                    "competing-agent",
                    oasis7_agent_api::world_action::GeoPos::new(0, 0, 0),
                ),
                8,
            ),
        )]);
        let overlay = TickStateOverlay {
            time: 7,
            agents: &[],
            materials: None,
            factories: None,
        };
        let mismatched = super::super::WorldStateProjection::borrowed(&state)
            .with_tick_overlay(overlay)
            .with_command_overlay(super::super::CommandStateOverlay {
                module_states: &states,
                resources: &resources,
                agents: &agents,
            });
        assert!(
            serde_json::to_value(&mismatched)
                .unwrap_err()
                .to_string()
                .contains("conflicting tick field projections")
        );
        let stock = BTreeMap::new();
        let mismatched = super::super::WorldStateProjection::borrowed(&state)
            .with_tick_overlay(overlay)
            .with_command_agent_resources(&stock);
        assert!(
            serde_json::to_value(&mismatched)
                .unwrap_err()
                .to_string()
                .contains("conflicting tick field projections")
        );
        let mut expected = state.clone();
        expected.time = 7;
        assert_eq!(
            serde_json::to_value(
                super::super::WorldStateProjection::borrowed(&state).with_tick_overlay(overlay)
            )
            .unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
    }
}
