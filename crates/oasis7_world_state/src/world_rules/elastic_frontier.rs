//! Elastic Rolling Frontier multi-ring inspection and dynamic `< 4` expansion threshold evaluation.
//! Preserves each published ring offer's `ordinary_starter_offer_digest` unchanged.

use std::collections::BTreeMap;

use oasis7_agent_api::world_action::{
    ORDINARY_STARTER_UNLOCK_THRESHOLD, OrdinaryStarterOfferStatusV1,
    ordinary_starter_offer_ring_index,
};

use crate::{WorldState, WorldTime};

use super::ordinary_starter::{is_active_ordinary_starter_claim, ordinary_starter_public_offers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElasticFrontierRingSummaryV1 {
    pub materialized_rings: u32,
    pub unlocked_ring: u32,
    pub ready_available_slots: usize,
    pub unlocked_available_slots: usize,
    pub needs_next_ring: bool,
    pub next_ring_to_materialize: Option<u32>,
}

fn ring_has_claim_or_structure(state: &WorldState, status: &OrdinaryStarterOfferStatusV1) -> bool {
    let claims = state
        .world_rules
        .as_ref()
        .map(|r| &r.ordinary_starter.claims);
    status.offer.slots.values().any(|slot| {
        let active_claim = claims.is_some_and(|map| {
            map.values().any(|claim| {
                is_active_ordinary_starter_claim(claim)
                    && (claim.site_id == slot.site_id || claim.factory_id == slot.factory_id)
            })
        });
        let built_or_pending = state.retired_factory_ids.contains(&slot.factory_id)
            || state
                .factories
                .values()
                .any(|f| f.factory_id == slot.factory_id || f.site_id == slot.site_id)
            || state
                .pending_factory_builds
                .values()
                .any(|b| b.spec.factory_id == slot.factory_id || b.site_id == slot.site_id);
        active_claim || built_or_pending
    })
}

pub fn inspect_elastic_frontier_rings(
    state: &WorldState,
    world_binding: Option<&str>,
    now: WorldTime,
) -> Option<ElasticFrontierRingSummaryV1> {
    let offers = ordinary_starter_public_offers(state, world_binding, now);
    let mut by_ring = BTreeMap::<u32, OrdinaryStarterOfferStatusV1>::new();
    for (offer_id, status) in offers {
        if let Some(ring) = ordinary_starter_offer_ring_index(&offer_id) {
            by_ring.insert(ring, status);
        }
    }
    if !by_ring.contains_key(&1) {
        return None;
    }
    let mut materialized_rings = 0u32;
    for expected in 1.. {
        if by_ring.contains_key(&expected) {
            materialized_rings = expected;
        } else {
            break;
        }
    }
    let mut unlocked_ring = 1u32;
    for ring in 1..=materialized_rings {
        if let Some(status) = by_ring.get(&ring)
            && ring_has_claim_or_structure(state, status)
        {
            unlocked_ring = unlocked_ring.max(ring);
        }
    }
    let ready_in_ring = |ring: u32| -> usize {
        by_ring
            .get(&ring)
            .filter(|s| s.blocker.is_none())
            .map_or(0, |s| s.available_slots.len())
    };
    while unlocked_ring < materialized_rings {
        let cumulative_ready: usize = (1..=unlocked_ring).map(ready_in_ring).sum();
        if cumulative_ready < ORDINARY_STARTER_UNLOCK_THRESHOLD {
            unlocked_ring += 1;
        } else {
            break;
        }
    }
    let ready_available_slots: usize = (1..=materialized_rings).map(ready_in_ring).sum();
    let unlocked_available_slots: usize = (1..=unlocked_ring).map(ready_in_ring).sum();
    let needs_next_ring = ready_available_slots < ORDINARY_STARTER_UNLOCK_THRESHOLD;
    let next_ring_to_materialize = needs_next_ring
        .then(|| materialized_rings.checked_add(1))
        .flatten();
    Some(ElasticFrontierRingSummaryV1 {
        materialized_rings,
        unlocked_ring,
        ready_available_slots,
        unlocked_available_slots,
        needs_next_ring,
        next_ring_to_materialize,
    })
}
