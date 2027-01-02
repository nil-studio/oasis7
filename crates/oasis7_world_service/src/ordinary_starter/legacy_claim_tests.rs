use super::*;
use std::collections::BTreeSet;

#[test]
fn ordinary_starter_identity_constants_and_original_source_bytes_stay_available() {
    assert_eq!(SUPPLIER_ID, "ordinary-starter-supplier-v1");
    assert_eq!(LOCATION_ID, "ordinary-starter-yard-v1");
    assert_eq!(CIVIC_MICRO_DEPOT_SITE_ID, "civic-micro-depot-0");
    assert_eq!(SLOT_COUNT, 32);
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
fn ordinary_starter_initialize_seeds_ring1_parcels_ring0_micro_depot_and_expands_past_128() {
    use oasis7_runtime::ChainResourceDerivationContext;
    use oasis7_world_state::world_rules::{
        frontier_parcel_biome_unbounded, inspect_elastic_frontier_rings,
        is_canonical_frontier_ring_offer,
    };

    let mut world = World::new();
    let pool = initialize(&mut world).unwrap();
    assert_eq!((pool.slots.len(), pool.supplier_electricity), (32, 32 * 50));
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
            < 160 * 1024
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
    for (idx, expected_iv, expected_sv) in [
        (1, 240, 20),
        (34, 300, 25),
        (67, 360, 30),
        (100, 420, 35),
        (133, 480, 40),
    ] {
        let (mat, coord, veins) = parcel_biome(idx);
        let canonical = frontier_parcel_biome_unbounded(idx).unwrap();
        assert_eq!(
            (mat, coord, veins),
            (canonical.material, canonical.chunk_coord, canonical.veins)
        );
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

    // Bind genesis, publish Ring 1, materialize Rings 2..=5 past legacy 128 ceiling, and verify replay.
    let (height, hash) = (world.state().time, world.current_manifest_hash().unwrap());
    let bound_snap = world.snapshot_with_chain_resource_context(
        ChainResourceDerivationContext {
            world_id: "elastic-frontier-genesis",
            chain_id: "elastic-frontier-genesis",
            genesis_ref: Some("blake3:11985"),
            created_at_height: height,
            manifest_height: height,
            commit_block_hash: None,
            tick: height,
        },
        hash,
        "elastic-frontier-genesis-v1",
    );
    let mut published = World::from_snapshot(bound_snap, world.journal().clone()).unwrap();
    publish(&mut published, &pool).unwrap();
    let pre_expansion_snap = published.snapshot();
    let ring1_status = &published.ordinary_starter_status(None).offers[ORDINARY_STARTER_PROFILE_ID];
    assert!(is_canonical_frontier_ring_offer(&ring1_status.offer, 1));
    assert_eq!(
        [ring1_status.unlocked_ring, ring1_status.total_rings],
        [1, 1]
    );
    let ring1_digest = ring1_status.offer_digest.clone();
    for ring in 2..=5 {
        published
            .materialize_frontier_ring(SUPPLIER_ID, LOCATION_ID, ring, INPUT_BATCHES)
            .unwrap();
    }
    published.step().unwrap();
    let post_status = published.ordinary_starter_status(None);
    assert_eq!(
        post_status.offers[ORDINARY_STARTER_PROFILE_ID].offer_digest,
        ring1_digest
    );
    assert!(
        post_status.offers["ordinary-industrial-starter-v1-ring-5"]
            .offer
            .slots
            .contains_key("ordinary-starter-slot-160")
    );
    let summary = inspect_elastic_frontier_rings(
        published.state(),
        post_status.world_binding.as_deref(),
        published.state().time,
    )
    .unwrap();
    assert_eq!(
        [
            summary.materialized_rings,
            summary.ready_available_slots as u32
        ],
        [5, 160]
    );
    let replayed = World::from_snapshot(pre_expansion_snap, published.journal().clone()).unwrap();
    replayed.verify_tick_consensus_chain().unwrap();
    assert_eq!(replayed.state(), published.state());
    assert_eq!(persisted(&replayed), persisted(&published));
}
