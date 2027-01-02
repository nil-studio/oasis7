use oasis7_agent_api::decimal_u64::DecimalU64;
use oasis7_agent_api::game::{
    GAME_PARTICIPANT_ADMISSION_DOMAIN, GAME_PARTICIPANT_REGISTER_DOMAIN,
    GameParticipantAdmissionV1, GameParticipantRegisterV1,
};
use oasis7_agent_api::world_action::{
    Action, GeoPos, MaterialLedgerId, ORDINARY_STARTER_PROFILE_ID, OrdinaryStarterCommandV1,
    WorldRuleCommandV1,
};
use oasis7_world_state::world_rules::{
    inspect_elastic_frontier_rings, ordinary_starter_offer_digest,
};

use crate::service_admission::participant::business_digest;
use crate::service_admission::{SignedReadRequest, sign_read_request};
use crate::world::participant_tests::{fixture, policy};
use crate::{
    LocationAnchorV1, World, default_progression_mining_recipe_profiles,
    default_progression_supply_chain_material_profiles,
    default_progression_supply_chain_recipe_profiles, default_progression_vein_material_profiles,
};

const SUPPLIER: &str = "ordinary-starter-supplier-v1";
const LOCATION: &str = "ordinary-starter-yard-v1";

fn pioneer_request_at_tick(
    account: &str,
    op: &str,
    now_tick: u64,
) -> (
    SignedReadRequest<GameParticipantRegisterV1>,
    SignedReadRequest<GameParticipantAdmissionV1>,
) {
    let pol = policy();
    let private = hex::encode([72; 32]);
    let public = sign_read_request("test", (), &private)
        .expect("sign key probe")
        .subject_public_key;
    let reg = GameParticipantRegisterV1 {
        api_rev: 1,
        client_operation_id: op.into(),
        identity_namespace: pol.identity_namespace.clone(),
        account_id: account.into(),
        world_id: pol.world_id.clone(),
        genesis_digest: pol.genesis_digest.clone(),
        owner_public_key: public,
        owner_key_version: DecimalU64(1),
    };
    let adm = GameParticipantAdmissionV1 {
        api_rev: 1,
        business_digest: business_digest(&reg).expect("business digest"),
        identity_namespace: pol.identity_namespace,
        account_id: account.into(),
        world_id: reg.world_id.clone(),
        genesis_digest: reg.genesis_digest.clone(),
        owner_public_key: reg.owner_public_key.clone(),
        branch_id: "main".into(),
        reorg_epoch: DecimalU64(0),
        policy_generation: DecimalU64(1),
        valid_from_tick: DecimalU64(now_tick),
        valid_until_tick: DecimalU64(now_tick + 16),
    };
    (
        sign_read_request(GAME_PARTICIPANT_REGISTER_DOMAIN, reg, &private).expect("sign register"),
        sign_read_request(
            GAME_PARTICIPANT_ADMISSION_DOMAIN,
            adm,
            &hex::encode([71; 32]),
        )
        .expect("sign admission"),
    )
}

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
fn dynamic_frontier_expands_past_128_and_replays_from_pre_expansion_snapshot() {
    let mut world = seed_ring1_world();
    // Capture H0 snapshot BEFORE any dynamic Ring 2..5 expansion occurs!
    let pre_expansion_snapshot = world.snapshot();
    assert_eq!(
        inspect_elastic_frontier_rings(
            &pre_expansion_snapshot.state,
            world.world_rule_binding().as_deref(),
            pre_expansion_snapshot.state.time,
        )
        .expect("initial Ring 1 summary")
        .materialized_rings,
        1
    );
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

    assert!(
        world
            .expand_frontier_ring_if_needed(SUPPLIER, LOCATION, 5)
            .expect("no-op check")
            .is_none()
    );

    // Register and claim across Ring 1 -> Ring 5 (130 claims > 128 legacy ceiling).
    for next_pioneer in 1..=130_usize {
        let status = world.ordinary_starter_status(None);
        let (offer_id, offered) = status
            .offers
            .iter()
            .find(|(_, s)| !s.available_slots.is_empty())
            .expect("at least one available frontier slot");
        let slot_id = offered.available_slots[0].clone();
        let account = format!("pioneer-dyn-{next_pioneer}");
        let op = format!("reg-dyn-{next_pioneer}");
        let (owner_req, adm_req) = pioneer_request_at_tick(&account, &op, world.state.time);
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
    }

    let binding = world.world_rule_binding();
    let summary =
        inspect_elastic_frontier_rings(&world.state, binding.as_deref(), world.state.time)
            .expect("summary at Ring 5");
    assert_eq!(summary.materialized_rings, 5);
    assert_eq!(summary.ready_available_slots, 30);
    let expected_site_160_veins =
        world.state.material_ledgers[&MaterialLedgerId::site("ordinary-starter-site-160")].clone();
    assert!(!expected_site_160_veins.is_empty());

    // Ring 1 offer_digest never drifted across 4 dynamic ring expansions.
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

    // Replay from pre-expansion Snapshot(H0) + Journal(0..H1) must reproduce identical state root,
    // outer-ring site mineral veins, outer-ring factory profiles, and frontier ring summary!
    let replayed_from_pre_expansion = World::from_snapshot_with_release_security_policy(
        pre_expansion_snapshot,
        world.journal().clone(),
        world.release_security_policy().clone(),
    )
    .expect("replay Ring 2..5 dynamic expansions from Ring 1 pre-expansion snapshot");
    assert_eq!(
        replayed_from_pre_expansion
            .current_state_root_hash()
            .expect("replayed state root"),
        world
            .current_state_root_hash()
            .expect("expected state root")
    );
    assert_eq!(
        replayed_from_pre_expansion.state.material_ledgers
            [&MaterialLedgerId::site("ordinary-starter-site-160")],
        expected_site_160_veins
    );
    assert!(
        replayed_from_pre_expansion
            .state
            .factory_profiles
            .contains_key("ordinary-starter-smelter-160")
    );
    assert_eq!(
        inspect_elastic_frontier_rings(
            &replayed_from_pre_expansion.state,
            binding.as_deref(),
            replayed_from_pre_expansion.state.time
        ),
        Some(summary)
    );
}
