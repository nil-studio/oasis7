//! Allowlisted inputs for a verified world-service cut. Nothing derived from
//! player bindings, agent bodies, prompts or execution debug state is needed.
use super::super::mapping::{
    runtime_agent_activity_to_simulator_projection, seed_location_for_runtime_agent,
};
use super::super::power_projection::runtime_storage_power_statuses;
use super::*;
use crate::runtime::WorldState;
use crate::viewer::world_view::projection::{
    PublishedAgent, PublishedFactory, PublishedSpatialRecords,
};
use oasis7_simulator::Location;
use std::borrow::Cow;

pub(super) fn project<'a>(
    state: &'a WorldState,
    sidecar: &RuntimeLlmSidecar,
    seed: Option<&'a WorldModel>,
) -> PublishedSpatialRecords<'a> {
    let mut records = PublishedSpatialRecords::default();
    if let Some(seed) = seed {
        records.locations.extend(
            seed.locations
                .iter()
                .map(|(id, location)| (id.clone(), Cow::Borrowed(location))),
        );
    }
    let mut power = runtime_storage_power_statuses(state);
    for (id, cell) in &state.agents {
        let pos = cell.state.pos;
        // A prior agent can fill a dangling seed location. Use the accumulated
        // locations, preserving the first record inserted for a given ID.
        let location = seed
            .and_then(|seed| seed.agents.get(id))
            .and_then(|agent| records.locations.get(&agent.location_id))
            .filter(|l| l.pos == pos)
            .cloned()
            .or_else(|| seed_location_for_runtime_agent(sidecar, id, pos).map(Cow::Owned));
        let location_id = location
            .as_ref()
            .map(|l| l.id.clone())
            .unwrap_or_else(|| location_id_for_pos(pos));
        records
            .locations
            .entry(location_id.clone())
            .or_insert_with(|| {
                location.unwrap_or_else(|| {
                    Cow::Owned(Location::new(
                        location_id.clone(),
                        format!("runtime-{location_id}"),
                        pos,
                    ))
                })
            });
        records.agents.insert(
            id,
            PublishedAgent {
                id,
                pos,
                location_id,
                resources: &cell.state.resources,
                activity: cell
                    .activity
                    .as_ref()
                    .map(runtime_agent_activity_to_simulator_projection),
                power: power.remove(id).unwrap_or_default(),
            },
        );
    }
    for factory in state.factories.values() {
        let location_id = records
            .agents
            .get(factory.builder_agent_id.as_str())
            .map(|agent| &agent.location_id)
            .unwrap_or(&factory.site_id)
            .clone();
        records.factories.insert(
            &factory.factory_id,
            PublishedFactory {
                kind: &factory.spec.factory_id,
                location_id,
            },
        );
    }
    records
}

#[cfg(test)]
#[path = "published_spatial_records_tests.rs"]
mod tests;
