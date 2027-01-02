use super::*;
use std::collections::BTreeSet;

#[test]
fn ordinary_starter_identity_constants_and_original_source_bytes_stay_available() {
    assert_eq!(SUPPLIER_ID, "ordinary-starter-supplier-v1");
    assert_eq!(LOCATION_ID, "ordinary-starter-yard-v1");
    assert_eq!(CIVIC_MICRO_DEPOT_SITE_ID, "civic-micro-depot-0");
    assert_eq!(SLOT_COUNT, 128);
    assert_eq!(SLOTS_PER_RING, 32);
    assert_eq!(INPUT_BATCHES, 5);
    assert_eq!(
        initializer_source_bytes(),
        include_bytes!("../ordinary_starter.rs")
    );
    assert!(initializer_source_bytes().starts_with(
        b"//! Explicit fresh-world finite public inventory; no participant receives assets here."
    ));
}

#[test]
fn ordinary_starter_initialize_seeds_128_radial_parcels_and_ring0_public_micro_depot() {
    let mut world = World::new();
    let pool = initialize(&mut world).unwrap();
    assert_eq!(
        (pool.slots.len(), pool.supplier_electricity),
        (128, 128 * 50)
    );
    assert_eq!(pool.profile_id, ORDINARY_STARTER_PROFILE_ID);
    assert_eq!(pool.supplier_agent_id, SUPPLIER_ID);
    assert_eq!(pool.location_id, LOCATION_ID);
    let supplier = MaterialLedgerId::agent(SUPPLIER_ID);
    assert!(!pool.supplier_materials.is_empty());
    for (material, total) in &pool.supplier_materials {
        assert_eq!(world.ledger_material_balance(&supplier, material), *total);
    }
    let reg = world.state().spatial_beacon_registry().unwrap();
    let depot = &reg.site_environments[CIVIC_MICRO_DEPOT_SITE_ID];
    assert!(depot.is_micro_depot);
    assert_eq!(depot.chunk_coord, ChunkCoord { x: 0, y: 0, z: 0 });
    let (mut coords, mut biomes) = (BTreeSet::from([(0, 0, 0)]), BTreeSet::new());
    let roles = [
        ("smelter", 10),
        ("rad-power", 0),
        ("miner", 4),
        ("thermal-power", 6),
        ("assembler", 10),
    ];
    for index in 1..=SLOT_COUNT {
        let site_id = format!("ordinary-starter-site-{index}");
        let slot = &pool.slots[index - 1];
        assert_eq!(slot.slot_id, format!("ordinary-starter-slot-{index}"));
        assert_eq!(slot.site_id, site_id);
        assert_eq!(slot.factory_id, format!("ordinary-starter-smelter-{index}"));
        let env = &reg.site_environments[&site_id];
        let (mat, coord, veins) = parcel_biome(index);
        assert_eq!((env.material, env.chunk_coord), (mat, coord));
        assert!(!env.is_micro_depot && coords.insert((coord.x, coord.y, coord.z)));
        biomes.insert(env.material);
        let site_l = MaterialLedgerId::site(&site_id);
        for (vein, amount) in veins {
            assert_eq!(world.ledger_material_balance(&site_l, vein), amount);
        }
        let cp = &world.state().factory_construction_power_profiles;
        for (role, pwr) in roles {
            let id = parcel_facility_id(role, index);
            assert!(world.state().factory_profiles.contains_key(&id));
            assert_eq!(cp[&id].electricity_amount, pwr);
        }
    }
    assert_eq!(biomes.len(), 3);
    assert_eq!(reg.site_environments.len(), SLOT_COUNT + 1);
    assert!(
        !world
            .state()
            .module_states
            .contains_key(M4_SUBSURFACE_DISCOVERY_STATE_KEY)
    );
    assert_eq!(
        world
            .journal()
            .events
            .iter()
            .filter(|ev| matches!(
                &ev.body,
                WorldEventBody::ModuleStateUpdated(u) if u.module_id == M4_SPATIAL_BEACON_STATE_KEY
            ))
            .count(),
        1
    );
    assert!(
        oasis7_world_state::codec::journal_cbor(world.journal())
            .unwrap()
            .len()
            < 512 * 1024
    );
    let mut restored = World::from_snapshot(world.snapshot(), world.journal().clone()).unwrap();
    let persisted = |world: &World| {
        use oasis7_world_state::codec::{journal_cbor, snapshot_cbor};
        (
            blake3::hash(&snapshot_cbor(&world.snapshot()).unwrap()),
            blake3::hash(&journal_cbor(world.journal()).unwrap()),
        )
    };
    let before = persisted(&restored);
    assert_eq!(
        initialize(&mut restored).unwrap_err(),
        "ordinary starter requires a fresh unclaimed public pool"
    );
    assert_eq!(persisted(&restored), before);

    let mut active_subsurface = World::new();
    active_subsurface
        .enable_deterministic_subsurface_discovery(7, 2)
        .unwrap();
    initialize(&mut active_subsurface).unwrap();
    assert_eq!(
        active_subsurface
            .state()
            .subsurface_discovery_registry()
            .unwrap()
            .slots
            .len(),
        SLOT_COUNT + 1
    );
    for (idx, expected_iv, expected_sv) in
        [(1, 240, 20), (34, 300, 25), (67, 360, 30), (100, 420, 35)]
    {
        let (_, _, veins) = parcel_biome(idx);
        assert_eq!(veins[0], (IV, expected_iv));
        assert_eq!(veins[3], (SV, expected_sv));
    }
    assert_eq!(parcel_biome(2).2[3], (SV, 40));
    assert_eq!(parcel_biome(3).2[3], (SV, 220));
    for p in default_progression_supply_chain_material_profiles() {
        assert!(world.state().material_profiles.contains_key(&p.kind));
    }
    for p in default_progression_supply_chain_recipe_profiles() {
        assert!(world.state().recipe_profiles.contains_key(&p.recipe_id));
    }
}
