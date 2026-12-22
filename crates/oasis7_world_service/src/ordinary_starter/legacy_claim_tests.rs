use super::*;
use std::collections::BTreeSet;

#[test]
fn ordinary_starter_identity_constants_and_original_source_bytes_stay_available() {
    assert_eq!(SUPPLIER_ID, "ordinary-starter-supplier-v1");
    assert_eq!(LOCATION_ID, "ordinary-starter-yard-v1");
    assert_eq!(SLOT_COUNT, 32);
    assert_eq!(INPUT_BATCHES, 5);
    assert!(initializer_source_bytes().starts_with(
        b"//! Explicit fresh-world finite public inventory; no participant receives assets here."
    ));
}

#[test]
fn ordinary_starter_initialize_seeds_32_multi_biome_parcels_and_progression_profiles() {
    let mut world = World::new();
    let pool = initialize(&mut world).unwrap();
    assert_eq!((pool.slots.len(), pool.supplier_electricity), (32, 32 * 50));
    let reg = world.state().spatial_beacon_registry().unwrap();
    let (mut coords, mut biomes) = (BTreeSet::new(), BTreeSet::new());
    let roles = [
        ("smelter", 10),
        ("rad-power", 0),
        ("miner", 4),
        ("thermal-power", 6),
        ("assembler", 10),
    ];
    for index in 1..=SLOT_COUNT {
        let site_id = format!("ordinary-starter-site-{index}");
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
}
