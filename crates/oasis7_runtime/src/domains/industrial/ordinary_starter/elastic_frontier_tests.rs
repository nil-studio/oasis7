use oasis7_agent_api::world_action::{
    Action, GeoPos, ORDINARY_STARTER_PROFILE_ID, OrdinaryStarterCommandV1, WorldRuleCommandV1,
};
use oasis7_world_state::world_rules::{
    inspect_elastic_frontier_rings, ordinary_starter_offer_digest,
};

use crate::world::participant_tests::{fixture, policy, request};
use crate::{
    LocationAnchorV1, World, default_progression_mining_recipe_profiles,
    default_progression_supply_chain_material_profiles,
    default_progression_supply_chain_recipe_profiles, default_progression_vein_material_profiles,
};

const SUPPLIER: &str = "ordinary-starter-supplier-v1";
const LOCATION: &str = "ordinary-starter-yard-v1";

fn seed_ring1_world() -> World {
    let mut world = fixture();
    let mut pol = policy();
    pol.max_participants = 256;
    world
        .install_private_participant_fixture_policy(pol)
        .expect("install participant fixture policy");
    world.submit_action(Action::RegisterAgent {
        agent_id: SUPPLIER.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().expect("step supplier");
    for p in default_progression_vein_material_profiles()
        .into_iter()
        .chain(default_progression_supply_chain_material_profiles())
    {
        if !world.state.material_profiles.contains_key(&p.kind) {
            world.upsert_material_profile(p).expect("material profile");
        }
    }
    for p in default_progression_mining_recipe_profiles()
        .into_iter()
        .chain(default_progression_supply_chain_recipe_profiles())
    {
        if !world.state.recipe_profiles.contains_key(&p.recipe_id) {
            world.upsert_recipe_profile(p).expect("recipe profile");
        }
    }
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: LOCATION.into(),
            active: true,
            authority_revision: 1,
            effective_at: world.state.time,
        })
        .expect("location anchor");
    world
        .materialize_frontier_ring(SUPPLIER, LOCATION, 1, 5)
        .expect("materialize Ring 1");
    world.step().expect("commit Ring 1");
    world
}

#[test]
fn dynamic_frontier_expands_from_ring1_through_ring5_past_128_and_replays_snapshot() {
    let mut world = seed_ring1_world();
    let ring1_digest = ordinary_starter_offer_digest(
        &world
            .state
            .world_rules
            .as_ref()
            .unwrap()
            .ordinary_starter
            .offers[ORDINARY_STARTER_PROFILE_ID],
    )
    .expect("ring 1 digest");

    // With 32 slots available (>= 4), expand_frontier_ring_if_needed is a no-op.
    assert!(
        world
            .expand_frontier_ring_if_needed(SUPPLIER, LOCATION, 5)
            .expect("no-op check")
            .is_none()
    );

    // Register and claim across Ring 1 -> Ring 5 (130 claims > 128 legacy ceiling!).
    let mut next_pioneer = 1_usize;
    while next_pioneer <= 130 {
        let status = world.ordinary_starter_status(None);
        let (offer_id, offered) = status
            .offers
            .iter()
            .find(|(_, s)| !s.available_slots.is_empty())
            .expect("at least one available frontier slot");
        let slot_id = offered.available_slots[0].clone();
        let account = format!("pioneer-dyn-{next_pioneer}");
        let op = format!("reg-dyn-{next_pioneer}");
        let (owner_req, adm_req) = request(&account, &op);
        let receipt = world
            .apply_participant_registration(&owner_req, &adm_req, "main", 0)
            .expect("register pioneer");
        world.submit_action(Action::WorldRule {
            actor_id: receipt.agent_id,
            request_id: format!("claim-dyn-{next_pioneer}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Claim {
                    offer_id: offer_id.clone(),
                    offer_revision: offered.offer.revision,
                    slot_id,
                    offer_digest: offered.offer_digest.clone(),
                    owner_binding: receipt.owner_binding,
                    owner_generation: receipt.owner_generation.0,
                }),
            },
        });
        world.step().expect("step claim");
        let _ = world
            .expand_frontier_ring_if_needed(SUPPLIER, LOCATION, 5)
            .expect("maybe expand frontier ring");
        next_pioneer += 1;
    }

    let binding = world.world_rule_binding();
    let summary =
        inspect_elastic_frontier_rings(&world.state, binding.as_deref(), world.state.time)
            .expect("summary at Ring 5");
    assert_eq!(summary.materialized_rings, 5);
    assert_eq!(summary.ready_available_slots, 30);
    assert!(
        world
            .state
            .factory_site_authorities
            .contains_key("ordinary-starter-site-160")
    );
    // Ring 1 offer_digest never drifted across 4 dynamic ring expansions!
    let ring1_after = ordinary_starter_offer_digest(
        &world
            .state
            .world_rules
            .as_ref()
            .unwrap()
            .ordinary_starter
            .offers[ORDINARY_STARTER_PROFILE_ID],
    )
    .expect("ring 1 digest after expansion");
    assert_eq!(ring1_after, ring1_digest);

    // Cold snapshot + journal replay produces identical state root and ring offers.
    let restored = World::from_snapshot_with_release_security_policy(
        world.snapshot(),
        world.journal().clone(),
        world.release_security_policy().clone(),
    )
    .expect("cold restore dynamically expanded world");
    assert_eq!(
        inspect_elastic_frontier_rings(&restored.state, binding.as_deref(), restored.state.time),
        Some(summary)
    );
}
