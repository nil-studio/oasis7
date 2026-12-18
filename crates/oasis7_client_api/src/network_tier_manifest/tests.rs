use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

fn temp_dir(label: &str) -> PathBuf {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("oasis7-network-tier-{label}-{nonce}"));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn build_public_testnet_manifest_json(
    tier: &str,
    status: &str,
    genesis_ref: &str,
    bootstrap_peer_ref: &str,
    denied_claims: &[&str],
) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "schema_version": NETWORK_TIER_MANIFEST_SCHEMA_V1,
        "tier": tier,
        "status": status,
        "network_id": "oasis7-public-testnet",
        "chain_id": "oasis7-public-testnet",
        "runtime_refs": {
            "release_candidate_bundle_ref": "output/release-candidates/public-testnet.json",
            "genesis_ref": genesis_ref,
            "bootstrap_peer_ref": bootstrap_peer_ref
        },
        "endpoint_policy": {
            "rpc_ref": "https://public-testnet.example.invalid/rpc",
            "explorer_ref": "https://public-testnet.example.invalid/explorer",
            "faucet_ref": "https://public-testnet.example.invalid/faucet"
        },
        "validator_policy": {
            "governance_mode": "shared_ops",
            "validator_admission": "allowlist_or_governed_candidate",
            "target_validator_count": 4,
            "allow_observer_nodes": true
        },
        "token_policy": {
            "symbol": "OC",
            "faucet_mode": "guarded_testnet_faucet",
            "reset_policy": "resettable",
            "value_semantics": "testnet"
        },
        "claims_policy": {
            "allowed_claims": ["public_testnet"],
            "denied_claims": denied_claims
        },
        "promotion_policy": {
            "promote_from": ["local_devnet"],
            "required_gates": [
                "public_testnet_rehearsal_pass",
                "public_rpc_ready",
                "faucet_guard_ready",
                "reset_policy_announced"
            ]
        },
        "evidence_refs": ["doc/testing/evidence/public-testnet.md"]
    }))
    .expect("serialize test manifest")
}

#[test]
fn load_manifest_reads_bootstrap_peer_file() {
    let dir = temp_dir("load");
    let peers_path = dir.join("bootstrap.txt");
    let genesis_path = dir.join("genesis.json");
    fs::write(
        &peers_path,
        "# comment\n/ip4/127.0.0.1/tcp/4100\n/dns4/bootstrap.example/tcp/4101\n",
    )
    .expect("write peers");
    fs::write(&genesis_path, "{}\n").expect("write genesis");
    let manifest_path = dir.join("manifest.json");
    fs::write(
        &manifest_path,
        build_public_testnet_manifest_json(
            "public_testnet",
            "rehearsal",
            genesis_path.to_string_lossy().as_ref(),
            peers_path.to_string_lossy().as_ref(),
            &["mainnet_live", "production_oc_settlement"],
        ),
    )
    .expect("write manifest");

    let loaded = LoadedNetworkTierManifest::load(manifest_path.as_path()).expect("load");
    assert_eq!(loaded.manifest.tier, "public_testnet");
    assert_eq!(
        loaded.bootstrap_peers,
        vec![
            "/ip4/127.0.0.1/tcp/4100".to_string(),
            "/dns4/bootstrap.example/tcp/4101".to_string()
        ]
    );
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn load_manifest_rejects_invalid_tier_missing_genesis_and_missing_settlement_deny() {
    struct RejectCase<'a> {
        label: &'a str,
        tier: &'a str,
        write_genesis: bool,
        denied_claims: &'a [&'a str],
        expected_err: &'a str,
    }
    let cases = [
        RejectCase {
            label: "invalid-tier",
            tier: "wrong",
            write_genesis: true,
            denied_claims: &["mainnet_live", "production_oc_settlement"],
            expected_err: "invalid tier",
        },
        RejectCase {
            label: "missing-genesis",
            tier: "public_testnet",
            write_genesis: false,
            denied_claims: &["mainnet_live", "production_oc_settlement"],
            expected_err: "missing runtime_refs.genesis_ref",
        },
        RejectCase {
            label: "missing-settlement-deny",
            tier: "public_testnet",
            write_genesis: true,
            denied_claims: &["mainnet_live"],
            expected_err: "production_oc_settlement",
        },
    ];

    for case in cases {
        let dir = temp_dir(case.label);
        let peers_path = dir.join("bootstrap.txt");
        fs::write(&peers_path, "/ip4/127.0.0.1/tcp/4100\n").expect("write peers");
        let genesis_ref = if case.write_genesis {
            let genesis_path = dir.join("genesis.json");
            fs::write(&genesis_path, "{}\n").expect("write genesis");
            genesis_path.to_string_lossy().into_owned()
        } else {
            "missing-genesis.json".to_string()
        };
        let manifest_path = dir.join("manifest.json");
        fs::write(
            &manifest_path,
            build_public_testnet_manifest_json(
                case.tier,
                "specified_skeleton_only",
                genesis_ref.as_str(),
                peers_path.to_string_lossy().as_ref(),
                case.denied_claims,
            ),
        )
        .expect("write manifest");

        let err = LoadedNetworkTierManifest::load(manifest_path.as_path()).expect_err("reject");
        assert!(
            err.contains(case.expected_err),
            "case {} expected '{}' in '{err}'",
            case.label,
            case.expected_err
        );
        let _ = fs::remove_dir_all(dir);
    }
}

#[test]
fn claim_list_contains_ascii_case_insensitive_substrings_without_joining() {
    let claims = vec![
        "PUBLIC_TESTNET_READY".to_string(),
        "production_OC_settlement_denied".to_string(),
    ];

    assert!(string_list_contains_ascii_case_insensitive(
        claims.as_slice(),
        "public_testnet"
    ));
    assert!(string_list_contains_ascii_case_insensitive(
        claims.as_slice(),
        "production_oc_settlement"
    ));
    assert!(!string_list_contains_ascii_case_insensitive(
        claims.as_slice(),
        "mainnet"
    ));
}
