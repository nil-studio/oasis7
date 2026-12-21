use crate::geometry::space_distance_cm;
use crate::{GeoPos, Location, ResourceStock};
use std::collections::BTreeMap;

use super::super::ChunkState;
use super::super::chunking::ChunkCoord;
use super::super::init::{AsteroidFragmentInitConfig, WorldInitConfig, generate_chunk_fragments};
use super::WorldKernel;
use super::types::{
    ChunkGenerationCause, Observation, ObservedAgent, ObservedLocation,
    ObservedModuleArtifactRecord, ObservedModuleLifecycleState, ObservedModuleMarketState,
    ObservedPowerMarketState, ObservedSocialState, RejectReason, WorldEventKind,
};

/// Per-agent inputs for a decision, without execution or presentation state.
#[derive(Debug, Clone, PartialEq)]
pub struct ObservationAgent {
    pub location_id: String,
    pub pos: GeoPos,
    pub resources: ResourceStock,
}

/// Runtime replaces the seed roster. Only newly resolved locations are stored here.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ObservationRoster {
    pub agents: BTreeMap<String, ObservationAgent>,
    pub added_locations: BTreeMap<String, Location>,
}

impl ObservationRoster {
    pub fn observe_agent_at(
        &self,
        agent_id: &str,
        time: super::WorldTime,
        visibility_range_cm: i64,
        seed: Option<&super::WorldModel>,
    ) -> Result<Observation, RejectReason> {
        let empty;
        let seed = match seed {
            Some(seed) => seed,
            None => {
                empty = super::WorldModel::default();
                &empty
            }
        };
        let mut observation = seed.build_observation(
            agent_id,
            time,
            visibility_range_cm,
            self.agents.get(agent_id).map(|a| (a.pos, &a.resources)),
            self.agents
                .iter()
                .map(|(id, a)| (id, &a.location_id, a.pos)),
            seed.locations.iter().chain(self.added_locations.iter()),
        )?;
        // Preserve wire BTreeMap order across the two disjoint location sets.
        if !self.added_locations.is_empty() && !seed.locations.is_empty() {
            observation
                .visible_locations
                .sort_unstable_by(|a, b| a.location_id.cmp(&b.location_id));
        }
        Ok(observation)
    }
}

impl super::WorldModel {
    /// Read the current projection without generating chunks or caching intel.
    /// Live simulation must use WorldKernel::observe to perform those steps.
    pub fn observe_agent_at(
        &self,
        agent_id: &str,
        time: super::WorldTime,
        visibility_range_cm: i64,
    ) -> Result<Observation, RejectReason> {
        self.build_observation(
            agent_id,
            time,
            visibility_range_cm,
            self.agents.get(agent_id).map(|a| (a.pos, &a.resources)),
            self.agents
                .iter()
                .map(|(id, a)| (id, &a.location_id, a.pos)),
            self.locations.iter(),
        )
    }

    fn build_observation<'a>(
        &self,
        agent_id: &str,
        time: super::WorldTime,
        visibility_range_cm: i64,
        subject: Option<(GeoPos, &ResourceStock)>,
        agents: impl Iterator<Item = (&'a String, &'a String, GeoPos)>,
        locations: impl Iterator<Item = (&'a String, &'a Location)>,
    ) -> Result<Observation, RejectReason> {
        let Some((pos, resources)) = subject else {
            return Err(RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            });
        };
        let visibility_range_cm = visibility_range_cm.max(0);
        let mut visible_agents = Vec::new();
        for (other_id, other_location_id, other_pos) in agents {
            if other_id == agent_id {
                continue;
            }
            let distance_cm = space_distance_cm(pos, other_pos);
            if distance_cm <= visibility_range_cm {
                visible_agents.push(ObservedAgent {
                    agent_id: other_id.clone(),
                    location_id: other_location_id.clone(),
                    pos: other_pos,
                    distance_cm,
                });
            }
        }

        let mut visible_locations = Vec::new();
        for (location_id, location) in locations {
            let distance_cm = space_distance_cm(pos, location.pos);
            if distance_cm <= visibility_range_cm {
                visible_locations.push(ObservedLocation {
                    location_id: location_id.clone(),
                    name: location.name.clone(),
                    pos: location.pos,
                    profile: location.profile.clone(),
                    distance_cm,
                });
            }
        }

        let module_artifacts = self
            .module_artifacts
            .values()
            .map(|artifact| ObservedModuleArtifactRecord {
                wasm_hash: artifact.wasm_hash.clone(),
                publisher_agent_id: artifact.publisher_agent_id.clone(),
                module_id_hint: artifact.module_id_hint.clone(),
                bytes_len: artifact.wasm_bytes.len() as u64,
                deployed_at_tick: artifact.deployed_at_tick,
            })
            .collect::<Vec<_>>();

        let installed_modules = self.installed_modules.values().cloned().collect::<Vec<_>>();

        let mut module_listings = self
            .module_artifact_listings
            .values()
            .cloned()
            .collect::<Vec<_>>();
        module_listings.sort_by_key(|listing| listing.order_id);

        let mut module_bids = self
            .module_artifact_bids
            .values()
            .flat_map(|bids| bids.iter().cloned())
            .collect::<Vec<_>>();
        module_bids.sort_by_key(|bid| bid.order_id);

        let mut power_open_orders = self.power_order_book.open_orders.clone();
        power_open_orders.sort_by_key(|order| order.order_id);

        let social_facts = self.social_facts.values().cloned().collect::<Vec<_>>();

        let social_edges = self.social_edges.values().cloned().collect::<Vec<_>>();

        Ok(Observation {
            time,
            agent_id: agent_id.to_string(),
            pos,
            self_resources: resources.clone(),
            visibility_range_cm,
            visible_agents,
            visible_locations,
            module_lifecycle: ObservedModuleLifecycleState {
                artifacts: module_artifacts,
                installed_modules,
            },
            module_market: ObservedModuleMarketState {
                listings: module_listings,
                bids: module_bids,
            },
            power_market: ObservedPowerMarketState {
                next_order_id: self.power_order_book.next_order_id,
                open_orders: power_open_orders,
            },
            social_state: ObservedSocialState {
                facts: social_facts,
                edges: social_edges,
            },
        })
    }
}

impl WorldKernel {
    pub fn observe(&mut self, agent_id: &str) -> Result<Observation, RejectReason> {
        if self.intel_ttl_ticks > 0
            && let Some(cached) = self.intel_cache.get(agent_id)
            && cached.expires_at_tick > self.time
        {
            return Ok(cached.observation.clone());
        }

        let Some(agent) = self.model.agents.get(agent_id) else {
            return Err(RejectReason::AgentNotFound {
                agent_id: agent_id.to_string(),
            });
        };
        let agent_pos = agent.pos;
        self.ensure_chunk_generated_at(agent_pos, ChunkGenerationCause::Observe)?;

        let observation =
            self.model
                .observe_agent_at(agent_id, self.time, self.config.visibility_range_cm)?;
        if self.intel_ttl_ticks > 0 {
            self.intel_cache.insert(
                agent_id.to_string(),
                super::IntelCacheEntry {
                    observation: observation.clone(),
                    expires_at_tick: self.time.saturating_add(self.intel_ttl_ticks),
                },
            );
        }
        Ok(observation)
    }

    pub(super) fn ensure_chunk_generated_at(
        &mut self,
        pos: crate::geometry::GeoPos,
        cause: ChunkGenerationCause,
    ) -> Result<(), RejectReason> {
        let Some(coord) = super::super::chunking::chunk_coord_of(pos, &self.config.space) else {
            return Ok(());
        };
        if self
            .model
            .chunks
            .get(&coord)
            .is_some_and(|state| matches!(state, ChunkState::Generated | ChunkState::Exhausted))
        {
            return Ok(());
        }

        if !self.chunk_runtime.asteroid_fragment_enabled {
            self.model.chunks.insert(coord, ChunkState::Generated);
            self.model.chunk_resource_budgets.entry(coord).or_default();
            return Ok(());
        }

        let init = WorldInitConfig {
            seed: self.chunk_runtime.world_seed,
            asteroid_fragment: AsteroidFragmentInitConfig {
                enabled: self.chunk_runtime.asteroid_fragment_enabled,
                seed_offset: self.chunk_runtime.asteroid_fragment_seed_offset,
                min_fragment_spacing_cm: self.chunk_runtime.min_fragment_spacing_cm,
                bootstrap_chunks: Vec::new(),
            },
            ..WorldInitConfig::default()
        };

        let summary = generate_chunk_fragments(
            &mut self.model,
            &self.config,
            &init,
            coord,
            Some(self.chunk_runtime.asteroid_fragment_seed()),
        )
        .map_err(|_| reject_chunk_generation(coord))?;

        self.record_event(WorldEventKind::ChunkGenerated {
            coord: summary.coord,
            seed: summary.seed,
            fragment_count: summary.fragment_count,
            block_count: summary.block_count,
            chunk_budget: summary.chunk_budget,
            cause,
        });

        Ok(())
    }
}

fn reject_chunk_generation(coord: ChunkCoord) -> RejectReason {
    RejectReason::ChunkGenerationFailed {
        x: coord.x,
        y: coord.y,
        z: coord.z,
    }
}
