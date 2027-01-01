#![allow(unused_imports, dead_code)]
use super::*;

#[cfg(feature = "test_tier_full")]
#[test]
fn network_tier_genesis_bootstrap_resolves_repo_root_relative_child_refs() {
    let repo_root = temp_dir("network-tier-bootstrap-repo-root");
    let evidence_dir = repo_root.join("doc/testing/evidence");
    std::fs::create_dir_all(&evidence_dir).expect("create evidence dir");
    let execution_world_dir = repo_root.join("world");
    let manifest_path = repo_root.join("network-tier.json");
    let bootstrap_path = repo_root.join("bootstrap.txt");
    let genesis_path = evidence_dir.join("public-testnet-governed-bootstrap-genesis.json");
    let governance_manifest_path =
        evidence_dir.join("public-testnet-governance-public-signers.json");
    let liveops_manifest_path = evidence_dir.join("public-testnet-liveops-public-signers.json");
    let validator_registry_path =
        evidence_dir.join("public-testnet-governed-bootstrap-validator-registry.json");

    std::fs::write(bootstrap_path.as_path(), b"").expect("write bootstrap peers");
    std::fs::write(
            governance_manifest_path.as_path(),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": "oasis7.signer_truth_bundle.v1",
                "entries": [
                    {
                        "slot_id": "msig.genesis.v1",
                        "signer_id": "signer01",
                        "scheme": "ed25519",
                        "public_key_hex": "1111111111111111111111111111111111111111111111111111111111111111"
                    },
                    {
                        "slot_id": "msig.genesis.v1",
                        "signer_id": "signer02",
                        "scheme": "ed25519",
                        "public_key_hex": "2222222222222222222222222222222222222222222222222222222222222222"
                    },
                    {
                        "slot_id": "msig.staking_governance.v1",
                        "signer_id": "signer01",
                        "scheme": "ed25519",
                        "public_key_hex": "3333333333333333333333333333333333333333333333333333333333333333"
                    },
                    {
                        "slot_id": "msig.staking_governance.v1",
                        "signer_id": "signer02",
                        "scheme": "ed25519",
                        "public_key_hex": "4444444444444444444444444444444444444444444444444444444444444444"
                    },
                    {
                        "slot_id": "msig.ecosystem_governance.v1",
                        "signer_id": "signer01",
                        "scheme": "ed25519",
                        "public_key_hex": "5555555555555555555555555555555555555555555555555555555555555555"
                    },
                    {
                        "slot_id": "msig.ecosystem_governance.v1",
                        "signer_id": "signer02",
                        "scheme": "ed25519",
                        "public_key_hex": "6666666666666666666666666666666666666666666666666666666666666666"
                    },
                    {
                        "slot_id": "msig.security_council.v1",
                        "signer_id": "signer01",
                        "scheme": "ed25519",
                        "public_key_hex": "7777777777777777777777777777777777777777777777777777777777777777"
                    },
                    {
                        "slot_id": "msig.security_council.v1",
                        "signer_id": "signer02",
                        "scheme": "ed25519",
                        "public_key_hex": "8888888888888888888888888888888888888888888888888888888888888888"
                    },
                    {
                        "slot_id": "governance.finality.v1",
                        "signer_id": "triad-testnet-sequencer",
                        "scheme": "ed25519",
                        "threshold": 2,
                        "public_key_hex": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                    },
                    {
                        "slot_id": "governance.finality.v1",
                        "signer_id": "triad-testnet-storage",
                        "scheme": "ed25519",
                        "threshold": 2,
                        "public_key_hex": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
                    },
                    {
                        "slot_id": "ops.rollback.on_call.v1",
                        "signer_id": "triad-rollback-on-call",
                        "scheme": "ed25519",
                        "threshold": 1,
                        "public_key_hex": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                    },
                    {
                        "slot_id": "governance.rollback.v1",
                        "signer_id": "triad-rollback-governance",
                        "scheme": "ed25519",
                        "threshold": 1,
                        "public_key_hex": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
                    }
                ]
            }))
            .expect("encode governance manifest"),
        )
        .expect("write governance manifest");
    std::fs::write(
            liveops_manifest_path.as_path(),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": "oasis7.signer_truth_bundle.v1",
                "entries": [
                    {
                        "slot_id": "liveops",
                        "signer_id": "signer01",
                        "scheme": "ed25519",
                        "threshold": 1,
                        "public_key_hex": "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
                    }
                ]
            }))
            .expect("encode liveops manifest"),
        )
        .expect("write liveops manifest");
    std::fs::write(
            validator_registry_path.as_path(),
            serde_json::to_vec_pretty(&serde_json::json!({
                "slot_id": "governance.finality.v1",
                "threshold": 2,
                "validators": [
                    {
                        "node_id": "triad-testnet-sequencer",
                        "scheme": "ed25519",
                        "finality_signer_public_key": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
                        "stake": 60
                    },
                    {
                        "node_id": "triad-testnet-storage",
                        "scheme": "ed25519",
                        "finality_signer_public_key": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                        "stake": 40
                    }
                ]
            }))
            .expect("encode validator registry"),
        )
        .expect("write validator registry");
    std::fs::write(
            genesis_path.as_path(),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": "oasis7.genesis.example.v1",
                "network_tier": "public_testnet",
                "chain_id": "oasis7-public-testnet-governed",
                "world_id": "oasis7-public-testnet-governed",
                "governance_bootstrap_refs": {
                    "governance_public_manifest_ref": "doc/testing/evidence/public-testnet-governance-public-signers.json",
                    "liveops_public_manifest_ref": "doc/testing/evidence/public-testnet-liveops-public-signers.json",
                    "genesis_validator_registry_ref": "doc/testing/evidence/public-testnet-governed-bootstrap-validator-registry.json"
                }
            }))
            .expect("encode genesis"),
        )
        .expect("write genesis");
    std::fs::write(manifest_path.as_path(), b"{}").expect("touch manifest path");

    let loaded_manifest = public_testnet_loaded_manifest_with_paths(
        manifest_path.as_path(),
        genesis_path.as_path().to_str().unwrap(),
        bootstrap_path.as_path().to_str().unwrap(),
    );

    ensure_world_governance_validator_registry(
        execution_world_dir.as_path(),
        None,
        Some(&loaded_manifest),
    )
    .expect("bootstrap governance world");

    let world = oasis7_runtime_world_host::world::load_from_dir(execution_world_dir.as_path())
        .expect("load world");
    let finality_registry = world
        .resolve_governance_effective_finality_signer_registry()
        .expect("resolve finality registry")
        .expect("finality registry");
    assert_eq!(
        finality_registry
            .signer_bindings
            .get("governance.finality.v1.triad-testnet-sequencer")
            .map(String::as_str),
        Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
    );
    assert_eq!(
        world
            .governance_main_token_controller_registry()
            .and_then(|registry| registry.controller_signer_policies.get("msig.genesis.v1"))
            .map(|policy| policy.threshold),
        Some(2)
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn genesis_public_manifest_requires_explicit_threshold_for_four_validators() {
    let temp_dir = temp_dir("genesis-public-manifest-threshold");
    std::fs::create_dir_all(&temp_dir).expect("create temp dir");
    let manifest_path = temp_dir.join("public-manifest-entries.json");
    std::fs::write(
        manifest_path.as_path(),
        serde_json::to_vec_pretty(&serde_json::json!([
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-a",
                "scheme": "ed25519",
                "public_key_hex": "1111111111111111111111111111111111111111111111111111111111111111"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-b",
                "scheme": "ed25519",
                "public_key_hex": "2222222222222222222222222222222222222222222222222222222222222222"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-c",
                "scheme": "ed25519",
                "public_key_hex": "3333333333333333333333333333333333333333333333333333333333333333"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-d",
                "scheme": "ed25519",
                "public_key_hex": "4444444444444444444444444444444444444444444444444444444444444444"
            }
        ]))
        .expect("encode manifest"),
    )
    .expect("write manifest");

    let err = ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        Some(manifest_path.as_path()),
        Some(&public_testnet_loaded_manifest()),
    )
    .expect_err("public manifest entries require explicit threshold");

    assert!(err.contains("requires explicit threshold"), "{err}");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn genesis_public_manifest_preserves_explicit_three_of_four_threshold() {
    let temp_dir = temp_dir("genesis-public-manifest-three-of-four");
    std::fs::create_dir_all(&temp_dir).expect("create temp dir");
    let manifest_path = temp_dir.join("public-manifest-entries.json");
    std::fs::write(
        manifest_path.as_path(),
        serde_json::to_vec_pretty(&serde_json::json!([
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-a",
                "scheme": "ed25519",
                "threshold": 3,
                "public_key_hex": "1111111111111111111111111111111111111111111111111111111111111111"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-b",
                "scheme": "ed25519",
                "threshold": 3,
                "public_key_hex": "2222222222222222222222222222222222222222222222222222222222222222"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-c",
                "scheme": "ed25519",
                "threshold": 3,
                "public_key_hex": "3333333333333333333333333333333333333333333333333333333333333333"
            },
            {
                "slot_id": "governance.finality.v1",
                "signer_id": "validator-d",
                "scheme": "ed25519",
                "threshold": 3,
                "public_key_hex": "4444444444444444444444444444444444444444444444444444444444444444"
            }
        ]))
        .expect("encode manifest"),
    )
    .expect("write manifest");

    ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        Some(manifest_path.as_path()),
        Some(&public_testnet_loaded_manifest()),
    )
    .expect("ensure genesis registry");
    let world =
        oasis7_runtime_world_host::world::load_from_dir(temp_dir.as_path()).expect("load world");
    let registry = world
        .resolve_governance_effective_finality_signer_registry()
        .expect("resolve registry")
        .expect("registry");

    assert_eq!(registry.threshold, 3);
    assert_eq!(registry.signer_bindings.len(), 4);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn genesis_validator_registry_rejects_existing_world_without_registry() {
    let temp_dir = temp_dir("genesis-existing-world");
    let world = oasis7_runtime_world_host::world::new();
    world.save_to_dir(&temp_dir).expect("save existing world");
    let manifest_path = temp_dir.join("genesis-validator-registry.json");
    std::fs::write(
            manifest_path.as_path(),
            serde_json::to_vec_pretty(&serde_json::json!({
                "slot_id": "governance.finality.v1",
                "threshold": 1,
                "validators": [
                    {
                        "node_id": "validator-a",
                        "scheme": "ed25519",
                        "finality_signer_public_key": "1111111111111111111111111111111111111111111111111111111111111111",
                        "stake": 100
                    }
                ]
            }))
            .expect("encode manifest"),
        )
        .expect("write manifest");

    let err = ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        Some(manifest_path.as_path()),
        Some(&public_testnet_loaded_manifest()),
    )
    .expect_err("existing world must use migration path");

    assert!(
        err.contains("refusing to import genesis validator registry"),
        "{err}"
    );
    assert!(
        err.contains("dedicated governance registry import"),
        "{err}"
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn genesis_validator_registry_allows_existing_world_with_registry() {
    let temp_dir = temp_dir("genesis-existing-world-with-registry");
    let mut world = oasis7_runtime_world_host::world::new();
    world
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: "governance.finality.v1".to_string(),
            threshold: 1,
            threshold_bps: 0,
            signer_bindings: BTreeMap::from([(
                "governance.finality.v1.validator-a".to_string(),
                "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
            )]),
            validator_stakes: BTreeMap::from([(
                "governance.finality.v1.validator-a".to_string(),
                100,
            )]),
        })
        .expect("write registry");
    world.save_to_dir(&temp_dir).expect("save existing world");
    let manifest_path = temp_dir.join("genesis-validator-registry.json");
    std::fs::write(
        manifest_path.as_path(),
        serde_json::to_vec_pretty(&serde_json::json!({
            "slot_id": "governance.finality.v1",
            "threshold": 1,
            "validators": [
                {
                    "node_id": "validator-a",
                    "scheme": "ed25519",
                    "finality_signer_public_key": "1111111111111111111111111111111111111111111111111111111111111111",
                    "stake": 100
                }
            ]
        }))
        .expect("encode manifest"),
    )
    .expect("write manifest");

    ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        Some(manifest_path.as_path()),
        Some(&public_testnet_loaded_manifest()),
    )
    .expect("existing world with registry should be idempotent");
    let reloaded =
        oasis7_runtime_world_host::world::load_from_dir(temp_dir.as_path()).expect("reload world");
    let persisted = reloaded
        .resolve_governance_effective_finality_signer_registry()
        .expect("resolve persisted finality signer registry")
        .expect("persisted finality signer registry");
    assert_eq!(persisted.slot_id, "governance.finality.v1");
    assert_eq!(persisted.threshold, 1);
    assert_eq!(persisted.signer_bindings.len(), 1);
}

#[cfg(feature = "test_tier_full")]
#[test]
fn public_tier_existing_world_with_finality_but_without_rollback_registry_fails_startup() {
    let temp_dir = temp_dir("public-existing-world-missing-rollback-registry");
    let mut world = oasis7_runtime_world_host::world::new();
    world
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: "governance.finality.v1".to_string(),
            threshold: 1,
            threshold_bps: 0,
            signer_bindings: BTreeMap::from([(
                "governance.finality.v1.validator-a".to_string(),
                "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
            )]),
            validator_stakes: BTreeMap::from([(
                "governance.finality.v1.validator-a".to_string(),
                100,
            )]),
        })
        .expect("configure finality registry");
    world.step().expect("make world non-bootstrap");
    world.save_to_dir(&temp_dir).expect("save existing world");

    let err = ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        None,
        Some(&public_testnet_loaded_manifest()),
    )
    .expect_err("public-tier startup must require a governed rollback registry");

    assert!(err.contains("rollback"), "unexpected startup error: {err}");
    assert!(
        err.contains("governance registry import") || err.contains("migration"),
        "startup error must identify the remediation path: {err}"
    );
}

#[cfg(feature = "test_tier_full")]
#[test]
fn public_tier_without_world_registry_or_genesis_manifest_fails() {
    let temp_dir = temp_dir("public-missing-registry");
    std::fs::create_dir_all(&temp_dir).expect("create temp dir");

    let err = ensure_world_governance_validator_registry(
        temp_dir.as_path(),
        None,
        Some(&public_testnet_loaded_manifest()),
    )
    .expect_err("public tier must require registry truth");

    assert!(err.contains("public validator registry required"), "{err}");
    assert!(err.contains("public_testnet"), "{err}");
    assert!(err.contains("--genesis-validator-registry"), "{err}");
}

#[cfg(feature = "test_tier_full")]
#[test]
fn world_finality_registry_strips_slot_prefix_from_validator_ids() {
    let temp_dir = temp_dir("finality-prefix-override");
    let mut world = oasis7_runtime_world_host::world::new();
    world
        .set_governance_finality_signer_registry(GovernanceFinalitySignerRegistry {
            slot_id: "governance.finality.v1".to_string(),
            threshold: 2,
            threshold_bps: 0,
            signer_bindings: BTreeMap::from([
                (
                    "governance.finality.v1.triad-testnet-sequencer".to_string(),
                    "1111111111111111111111111111111111111111111111111111111111111111".to_string(),
                ),
                (
                    "governance.finality.v1.triad-testnet-storage".to_string(),
                    "2222222222222222222222222222222222222222222222222222222222222222".to_string(),
                ),
            ]),
            validator_stakes: BTreeMap::from([
                (
                    "governance.finality.v1.triad-testnet-sequencer".to_string(),
                    60,
                ),
                (
                    "governance.finality.v1.triad-testnet-storage".to_string(),
                    40,
                ),
            ]),
        })
        .expect("set finality registry");
    world.save_to_dir(&temp_dir).expect("save execution world");

    let config = apply_world_governance_registry_overrides(
        NodeConfig::new("triad-testnet-sequencer", "world-a", NodeRole::Sequencer)
            .expect("node config"),
        &temp_dir,
    )
    .expect("apply registry overrides");

    let validator_ids = config
        .pos_config
        .validators
        .iter()
        .map(|validator| validator.validator_id.as_str())
        .collect::<Vec<_>>();
    assert_eq!(
        validator_ids,
        vec!["triad-testnet-sequencer", "triad-testnet-storage"]
    );
    assert_eq!(
        config
            .pos_config
            .validator_signer_public_keys
            .get("triad-testnet-sequencer")
            .map(String::as_str),
        Some("1111111111111111111111111111111111111111111111111111111111111111")
    );
    let validator_stakes = config
        .pos_config
        .validators
        .iter()
        .map(|validator| (validator.validator_id.as_str(), validator.stake))
        .collect::<BTreeMap<_, _>>();
    assert_eq!(validator_stakes.get("triad-testnet-sequencer"), Some(&60));
    assert_eq!(validator_stakes.get("triad-testnet-storage"), Some(&40));
}
