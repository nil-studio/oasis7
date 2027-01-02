//! Deterministic on-demand frontier ring parcel materialization and `< 4` expansion operator.
//! Emits 100% journaled events so `Snapshot(H0) + Journal(H0..H1)` replays identically.

use oasis7_agent_api::spatial_beacon::{
    FRAGMENT_MATERIAL_TABLE_MANIFEST_VERSION as MANIFEST_VER, M4_SPATIAL_BEACON_STATE_KEY,
    SiteFragmentEnvironmentBindingV1,
};
use oasis7_agent_api::world_action::{
    OrdinaryStarterCommandV1, OrdinaryStarterOfferV1, WorldRuleCommandV1,
    ordinary_starter_ring_offer_id, ordinary_starter_ring_slot_range,
};
use oasis7_wasm_abi::ModuleStateUpdate;
use oasis7_world_state::subsurface_discovery::{
    M4_SUBSURFACE_DISCOVERY_STATE_KEY, SubsurfaceDiscoveryRuleVersionV1,
    derive_subsurface_discovery_slot,
};
use oasis7_world_state::world_rules::{
    ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX, frontier_parcel_biome_unbounded,
    inspect_elastic_frontier_rings, ordinary_starter_offer_digest,
};

use crate::{DomainEvent, World, WorldEventBody};

fn site_subsurface_seed(site_id: &str, version: u32) -> u64 {
    let mut hasher = blake3::Hasher::new();
    hasher.update(b"oasis7.m4.subsurface_discovery.site_seed.v1:");
    hasher.update(&version.to_le_bytes());
    hasher.update(site_id.as_bytes());
    u64::from_le_bytes(
        hasher.finalize().as_bytes()[..8]
            .try_into()
            .unwrap_or_default(),
    )
}

impl World {
    pub fn materialize_frontier_ring(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        ring: u32,
        input_batches: u32,
    ) -> Result<OrdinaryStarterOfferV1, String> {
        self.materialize_frontier_ring_inner(
            supplier_agent_id,
            location_id,
            ring,
            input_batches,
            true,
        )
    }

    fn materialize_frontier_ring_inner(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        ring: u32,
        input_batches: u32,
        advance_sealed_clock: bool,
    ) -> Result<OrdinaryStarterOfferV1, String> {
        let offer_id =
            ordinary_starter_ring_offer_id(ring).ok_or("frontier ring index must be >= 1")?;
        let slot_range =
            ordinary_starter_ring_slot_range(ring).ok_or("frontier ring slot range overflow")?;
        let world_binding = self
            .world_rule_binding()
            .ok_or("frontier ring materialization requires a bound world genesis")?;
        if self
            .state
            .world_rules
            .as_ref()
            .is_some_and(|r| r.ordinary_starter.offers.contains_key(&offer_id))
        {
            return Err(format!(
                "frontier ring {ring} ({offer_id}) already materialized"
            ));
        }

        let mut candidate = self.clone();
        let advance_unsealed_tick = advance_sealed_clock
            && candidate.ordinary_step_rejection_reason().is_none()
            && candidate
                .tick_consensus_records()
                .iter()
                .any(|record| record.block.header.tick >= candidate.state.time);
        if advance_unsealed_tick {
            candidate.state.time = crate::world::step_staged_clock::TickClockDelta::ordinary_after(
                candidate.state.time,
            )
            .time();
        }
        let now = candidate.state.time;
        candidate.append_frontier_ring_module_states(location_id, ring, slot_range, now)?;
        let offer = candidate
            .state
            .build_frontier_ring_offer(
                ring,
                supplier_agent_id,
                location_id,
                &world_binding,
                input_batches,
                now,
            )
            .map_err(|e| format!("frontier ring offer build: {e:?}"))?;
        let digest = ordinary_starter_offer_digest(&offer)
            .map_err(|e| format!("frontier ring offer digest: {e:?}"))?;
        let event = DomainEvent::WorldRuleCommitted {
            action_id: 0,
            actor_id: supplier_agent_id.into(),
            request_id: format!("{ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX}{ring}:{digest}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Publish {
                    offer: offer.clone(),
                }),
            },
            governance_epoch: candidate.current_governance_epoch(),
            world_binding: Some(world_binding),
        };
        candidate
            .validate_ordinary_starter_event(&event)
            .map_err(|e| format!("frontier ring validate: {e:?}"))?;
        candidate
            .prepare_world_rule_event(&event, now)
            .map_err(|e| format!("frontier ring prepare: {e:?}"))?;
        candidate
            .append_event(WorldEventBody::Domain(event), None)
            .map_err(|e| format!("frontier ring publish: {e:?}"))?;
        *self = candidate;
        Ok(offer)
    }

    fn append_frontier_ring_module_states(
        &mut self,
        location_id: &str,
        ring: u32,
        slot_range: std::ops::RangeInclusive<usize>,
        now: u64,
    ) -> Result<(), String> {
        let mut spatial = self
            .state
            .spatial_beacon_registry()
            .map_err(|e| format!("frontier spatial registry: {e:?}"))?;
        let mut subsurface = self
            .state
            .subsurface_discovery_registry()
            .map_err(|e| format!("frontier subsurface registry: {e:?}"))?;
        let subsurface_rv = match subsurface.rule_version {
            active @ SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 { .. } => {
                Some(active)
            }
            SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled if MANIFEST_VER >= 2 => Some(
                SubsurfaceDiscoveryRuleVersionV1::DeterministicSubsurfaceV1 {
                    rule_manifest_version: MANIFEST_VER,
                },
            ),
            SubsurfaceDiscoveryRuleVersionV1::LegacyDisabled => None,
        };
        for slot_index in slot_range {
            let site_id = format!("ordinary-starter-site-{slot_index}");
            let biome = frontier_parcel_biome_unbounded(slot_index)?;
            spatial.site_environments.insert(
                site_id.clone(),
                SiteFragmentEnvironmentBindingV1 {
                    site_id: site_id.clone(),
                    location_id: location_id.into(),
                    fragment_id: Some(format!("ordinary-starter-fragment-{slot_index}")),
                    material: biome.material,
                    chunk_coord: biome.chunk_coord,
                    is_micro_depot: false,
                    manifest_version: MANIFEST_VER,
                },
            );
            if let Some(rv) = subsurface_rv
                && !subsurface.slots.contains_key(&site_id)
                && let Some(sub_slot) = derive_subsurface_discovery_slot(
                    site_subsurface_seed(
                        &site_id,
                        rv.active_manifest_version().unwrap_or(MANIFEST_VER),
                    ),
                    &site_id,
                    biome.material,
                    rv,
                )
            {
                subsurface.slots.insert(site_id, sub_slot);
            }
        }
        let mut spatial_scratch = self.state.clone();
        let spatial_bytes = spatial_scratch.store_spatial_beacon_registry(&spatial);
        self.append_event(
            WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                module_id: M4_SPATIAL_BEACON_STATE_KEY.into(),
                trace_id: format!("bind-site-fragment-env-frontier-ring-{ring}-{now}"),
                state: spatial_bytes,
            }),
            None,
        )
        .map_err(|e| format!("frontier spatial module state: {e:?}"))?;
        if let Some(rv) = subsurface_rv {
            subsurface.rule_version = rv;
            self.append_event(
                WorldEventBody::ModuleStateUpdated(ModuleStateUpdate {
                    module_id: M4_SUBSURFACE_DISCOVERY_STATE_KEY.into(),
                    trace_id: format!("subsurface-seed-frontier-ring-{ring}-{now}"),
                    state: subsurface.encode_bytes(),
                }),
                None,
            )
            .map_err(|e| format!("frontier subsurface module state: {e:?}"))?;
        }
        Ok(())
    }

    pub fn expand_frontier_ring_if_needed(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        input_batches: u32,
    ) -> Result<Option<OrdinaryStarterOfferV1>, String> {
        self.expand_frontier_ring_if_needed_inner(
            supplier_agent_id,
            location_id,
            input_batches,
            true,
        )
    }

    fn expand_frontier_ring_if_needed_inner(
        &mut self,
        supplier_agent_id: &str,
        location_id: &str,
        input_batches: u32,
        advance_sealed_clock: bool,
    ) -> Result<Option<OrdinaryStarterOfferV1>, String> {
        let binding = self.world_rule_binding();
        let Some(summary) =
            inspect_elastic_frontier_rings(&self.state, binding.as_deref(), self.state.time)
        else {
            return Ok(None);
        };
        let Some(next_ring) = summary.next_ring_to_materialize else {
            return Ok(None);
        };
        self.materialize_frontier_ring_inner(
            supplier_agent_id,
            location_id,
            next_ring,
            input_batches,
            advance_sealed_clock,
        )
        .map(Some)
    }

    pub(crate) fn expand_canonical_frontier_ring_if_needed(&mut self) -> Vec<crate::WorldEvent> {
        let Some(ring1) = self.state.world_rules.as_ref().and_then(|r| {
            r.ordinary_starter
                .offers
                .get(oasis7_agent_api::world_action::ORDINARY_STARTER_PROFILE_ID)
        }) else {
            return Vec::new();
        };
        if !oasis7_world_state::world_rules::is_canonical_frontier_ring_offer(ring1, 1) {
            return Vec::new();
        }
        let supplier_agent_id = ring1.supplier_agent_id.clone();
        let Some(slot1) = ring1.slots.get("ordinary-starter-slot-1") else {
            return Vec::new();
        };
        let location_id = slot1.location_id.clone();
        let input_batches = ring1.input_batches;
        let prev_len = self.journal.events.len();
        for _ in 0..4 {
            match self.expand_frontier_ring_if_needed_inner(
                &supplier_agent_id,
                &location_id,
                input_batches,
                false,
            ) {
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => break,
            }
        }
        self.journal.events[prev_len..]
            .iter()
            .filter(|ev| matches!(&ev.body, WorldEventBody::Domain(_)))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
#[path = "elastic_frontier_tests.rs"]
mod tests;
