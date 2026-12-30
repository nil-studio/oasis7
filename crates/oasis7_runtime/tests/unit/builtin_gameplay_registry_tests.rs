//! Check shipped logical IDs separately from the artifacts shared by some IDs.
use super::*;
use crate::builtin_wasm_materializer::parse_builtin_module_ids_manifest;
use crate::world::module_tick_runtime::module_has_tick_subscription_with_work;
use std::collections::BTreeSet;

const GAMEPLAY_IDS: &str = include_str!("../../src/world/artifacts/m5_builtin_module_ids.txt");

#[test]
fn published_builtin_ids_have_unique_owners_and_match_artifact_manifests() {
    let mut owners = BTreeSet::new();
    for (set, ids, hashes, identities) in [
        (
            "m1",
            include_str!("../../src/world/artifacts/m1_builtin_module_ids.txt"),
            include_str!("../../src/world/artifacts/m1_builtin_modules.sha256"),
            include_str!("../../src/world/artifacts/m1_builtin_modules.identity.json"),
        ),
        (
            "m4",
            include_str!("../../src/world/artifacts/m4_builtin_module_ids.txt"),
            include_str!("../../src/world/artifacts/m4_builtin_modules.sha256"),
            include_str!("../../src/world/artifacts/m4_builtin_modules.identity.json"),
        ),
        (
            "m5",
            GAMEPLAY_IDS,
            include_str!("../../src/world/artifacts/m5_builtin_modules.sha256"),
            include_str!("../../src/world/artifacts/m5_builtin_modules.identity.json"),
        ),
    ] {
        let mut published = parse_builtin_module_ids_manifest(ids);
        assert!(!published.is_empty(), "{set}");
        for &id in &published {
            assert_eq!(id.split('.').next(), Some(set), "{id}");
            assert!(owners.insert(id), "duplicate logical module {id}");
        }
        let identity: serde_json::Value = serde_json::from_str(identities).unwrap();
        assert_eq!(identity["module_set"], set);
        let mut signed: Vec<_> = identity["modules"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["module_id"].as_str().unwrap())
            .collect();
        let mut hashed: Vec<_> = hashes
            .lines()
            .filter_map(|line| line.split_whitespace().next())
            .collect();
        // Compare sorted lists, not sets: a repeated row must fail too.
        published.sort_unstable();
        signed.sort_unstable();
        hashed.sort_unstable();
        assert_eq!(signed, published, "{set} identities");
        assert_eq!(hashed, published, "{set} hashes");
    }

    // Storage v0.2 is another artifact for the same logical owner.
    let storage = crate::M1_STORAGE_POWER_MODULE_ID;
    assert!(owners.contains(storage));
    for hash in crate::m1_builtin_manifest_hash_tokens(storage).unwrap() {
        assert!(crate::m1_builtin_wasm_artifact::storage_power_v2_hash_matches(&hash));
        crate::m1_builtin_module_artifact_identity(storage, &hash).unwrap();
    }
}

fn check_routes(manifests: &[ModuleManifest]) -> Result<(), String> {
    let ids = parse_builtin_module_ids_manifest(GAMEPLAY_IDS);
    let actual: Vec<_> = manifests.iter().map(|m| m.module_id.as_str()).collect();
    if actual != ids {
        return Err(format!(
            "bootstrap order or coverage: {actual:?}, expected {ids:?}"
        ));
    }
    let mut kinds = BTreeSet::new();
    for m in manifests {
        let id = &m.module_id;
        let kind = m.abi_contract.gameplay.as_ref().unwrap().kind;
        if !kinds.insert(kind) {
            return Err(format!("duplicate gameplay owner {kind:?} at {id}"));
        }
        assert_eq!(id.split('.').nth(2), Some(kind.as_str()), "{id}");
        assert_eq!(m.role, ModuleRole::Gameplay, "{id}");
        assert_eq!(m.version, M5_GAMEPLAY_MODULE_VERSION, "{id}");
        let tick = module_has_tick_subscription_with_work(m, &mut |_, _| Ok::<_, ()>(())).unwrap();
        if !tick {
            return Err(format!("missing Tick subscription at {id}"));
        }
        let [tick, event] = m.subscriptions.as_slice() else {
            return Err(format!("unexpected subscription count at {id}"));
        };
        assert_eq!(tick.resolved_stage(), ModuleSubscriptionStage::Tick, "{id}");
        assert!(
            tick.event_kinds.is_empty() && tick.action_kinds.is_empty() && tick.filters.is_none()
        );
        assert_eq!(
            event.resolved_stage(),
            ModuleSubscriptionStage::PostEvent,
            "{id}"
        );
        assert_eq!(event.event_kinds, ["domain.*"], "{id}");
        assert!(event.action_kinds.is_empty() && event.filters.is_none());
    }
    Ok(())
}

fn gameplay_manifests() -> Vec<ModuleManifest> {
    M5_BOOTSTRAP
        .iter()
        .map(|module| {
            let hash = crate::m5_builtin_manifest_hash_tokens(module.module_id)
                .unwrap()
                .remove(0);
            let identity =
                crate::m5_builtin_module_artifact_identity(module.module_id, &hash).unwrap();
            m5_gameplay_manifest(module, hash, identity)
        })
        .collect()
}

#[test]
fn gameplay_bootstrap_matches_release_order_and_schedules_each_kind_once() {
    check_routes(&gameplay_manifests()).unwrap();
}

#[test]
fn gameplay_inventory_rejects_missing_owners_duplicates_and_lost_ticks() {
    let mut manifests = gameplay_manifests();
    assert!(
        check_routes(&manifests[1..])
            .unwrap_err()
            .contains("coverage")
    );
    let first = manifests[0].abi_contract.gameplay.as_ref().unwrap().kind;
    let second = manifests[1].abi_contract.gameplay.as_mut().unwrap();
    let original = std::mem::replace(&mut second.kind, first);
    assert!(check_routes(&manifests).unwrap_err().contains("duplicate"));
    manifests[1].abi_contract.gameplay.as_mut().unwrap().kind = original;
    manifests[0].subscriptions.remove(0);
    assert!(
        check_routes(&manifests)
            .unwrap_err()
            .contains("missing Tick")
    );
}
