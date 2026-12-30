use super::*;

#[test]
fn submit_consensus_action_payload_rejects_unsigned_main_token_transfer_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-transfer",
            "world-token-transfer",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let (public_key_hex, _) = token_auth_test_signer(0x21);
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "TransferMainToken",
        "data": {
            "from_account_id": main_token_account_id_from_public_key(public_key_hex.as_str()),
            "to_account_id": "protocol:receiver",
            "amount": 7,
            "nonce": 1
        }
    }));
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("unsigned transfer payload must fail");
    assert!(err.to_string().contains("missing_main_token_auth"));
}

#[test]
fn submit_consensus_action_payload_accepts_signed_main_token_transfer_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-transfer-ok",
            "world-token-transfer-ok",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let (public_key_hex, _) = token_auth_test_signer(0x22);
    let account_id = main_token_account_id_from_public_key(public_key_hex.as_str());
    let payload = encode_signed_main_token_runtime_payload(
        json!({
            "type": "TransferMainToken",
            "data": {
                "from_account_id": account_id,
                "to_account_id": "protocol:receiver",
                "amount": 7,
                "nonce": 1
            }
        }),
        account_id.as_str(),
        "world-token-transfer-ok",
        0x22,
    );
    runtime
        .submit_consensus_action_payload(1, payload)
        .expect("signed transfer payload should pass");
}

#[test]
fn submit_consensus_action_payload_rejects_unsigned_main_token_claim_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new("node-token-claim", "world-token-claim", NodeRole::Observer)
            .expect("config"),
    );
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "ClaimMainTokenVesting",
        "data": {
            "bucket_id": "team_long_term_vesting",
            "beneficiary": "protocol:team-core-vesting",
            "nonce": 1
        }
    }));
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("unsigned claim payload must fail");
    assert!(err.to_string().contains("missing_main_token_auth"));
}

#[test]
fn submit_consensus_action_payload_accepts_signed_main_token_claim_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-claim-ok",
            "world-token-claim-ok",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_signed_main_token_runtime_payload(
        json!({
            "type": "ClaimMainTokenVesting",
            "data": {
                "bucket_id": "team_long_term_vesting",
                "beneficiary": "protocol:team-core-vesting",
                "nonce": 1
            }
        }),
        "protocol:team-core-vesting",
        "world-token-claim-ok",
        0x23,
    );
    runtime
        .submit_consensus_action_payload(1, payload)
        .expect("signed claim payload should pass");
}

#[test]
fn submit_consensus_action_payload_rejects_unsigned_main_token_genesis_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis",
            "world-token-genesis",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "InitializeMainTokenGenesis",
        "data": {
            "allocations": [{
                "bucket_id": "team_long_term_vesting",
                "ratio_bps": 2000,
                "recipient": "protocol:team-core-vesting",
                "cliff_epochs": 365,
                "linear_unlock_epochs": 1095,
                "start_epoch": 0
            }]
        }
    }));
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("unsigned genesis payload must fail");
    assert!(err.to_string().contains("missing_main_token_auth"));
}

#[test]
fn submit_consensus_action_payload_accepts_signed_main_token_genesis_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis-ok",
            "world-token-genesis-ok",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "InitializeMainTokenGenesis",
            "data": {
                "allocations": [{
                    "bucket_id": "team_long_term_vesting",
                    "ratio_bps": 2000,
                    "recipient": "protocol:team-core-vesting",
                    "cliff_epochs": 365,
                    "linear_unlock_epochs": 1095,
                    "start_epoch": 0
                }]
            }
        }),
        DEFAULT_GENESIS_CONTROLLER_SLOT,
        "world-token-genesis-ok",
        2,
        &[0x24, 0x28],
    );
    runtime
        .submit_consensus_action_payload(1, payload)
        .expect("signed genesis payload should pass");
}

#[test]
fn submit_consensus_action_payload_rejects_signed_main_token_genesis_action_with_wrong_controller_slot()
 {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis-wrong-slot",
            "world-token-genesis-wrong-slot",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "InitializeMainTokenGenesis",
            "data": {
                "allocations": [{
                    "bucket_id": "team_long_term_vesting",
                    "ratio_bps": 2000,
                    "recipient": "protocol:team-core-vesting",
                    "cliff_epochs": 365,
                    "linear_unlock_epochs": 1095,
                    "start_epoch": 0
                }]
            }
        }),
        "msig.foundation_ops.v1",
        "world-token-genesis-wrong-slot",
        2,
        &[0x24, 0x28],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("wrong genesis controller slot must fail");
    assert!(err.to_string().contains("genesis controller slot"));
}

#[test]
fn submit_consensus_action_payload_rejects_genesis_when_controller_policy_missing() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis-policy-missing",
            "world-token-genesis-policy-missing",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "InitializeMainTokenGenesis",
            "data": {
                "allocations": [{
                    "bucket_id": "team_long_term_vesting",
                    "ratio_bps": 2000,
                    "recipient": "protocol:team-core-vesting",
                    "cliff_epochs": 365,
                    "linear_unlock_epochs": 1095,
                    "start_epoch": 0
                }]
            }
        }),
        DEFAULT_GENESIS_CONTROLLER_SLOT,
        "world-token-genesis-policy-missing",
        1,
        &[0x24],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("missing controller policy must fail");
    assert!(err.to_string().contains("allowlist is empty"));
}

#[test]
fn submit_consensus_action_payload_rejects_genesis_when_threshold_not_met() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis-threshold-miss",
            "world-token-genesis-threshold-miss",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "InitializeMainTokenGenesis",
            "data": {
                "allocations": [{
                    "bucket_id": "team_long_term_vesting",
                    "ratio_bps": 2000,
                    "recipient": "protocol:team-core-vesting",
                    "cliff_epochs": 365,
                    "linear_unlock_epochs": 1095,
                    "start_epoch": 0
                }]
            }
        }),
        DEFAULT_GENESIS_CONTROLLER_SLOT,
        "world-token-genesis-threshold-miss",
        1,
        &[0x24],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("threshold mismatch must fail");
    assert!(err.to_string().contains("threshold mismatch"));
}

#[test]
fn submit_consensus_action_payload_rejects_genesis_when_signer_not_allowlisted() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-genesis-allowlist-miss",
            "world-token-genesis-allowlist-miss",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            1,
            &[0x24],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_signed_main_token_runtime_payload(
        json!({
            "type": "InitializeMainTokenGenesis",
            "data": {
                "allocations": [{
                    "bucket_id": "team_long_term_vesting",
                    "ratio_bps": 2000,
                    "recipient": "protocol:team-core-vesting",
                    "cliff_epochs": 365,
                    "linear_unlock_epochs": 1095,
                    "start_epoch": 0
                }]
            }
        }),
        DEFAULT_GENESIS_CONTROLLER_SLOT,
        "world-token-genesis-allowlist-miss",
        0x26,
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("signer outside allowlist must fail");
    assert!(err.to_string().contains("not allowlisted"));
}

#[test]
fn submit_consensus_action_payload_rejects_unsigned_main_token_treasury_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury",
            "world-token-treasury",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "DistributeMainTokenTreasury",
        "data": {
            "proposal_id": 1,
            "distribution_id": "treasury-1",
            "bucket_id": "ecosystem_pool",
            "distributions": [{
                "account_id": "protocol:ecosystem-grant",
                "amount": 50
            }]
        }
    }));
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("unsigned treasury payload must fail");
    assert!(err.to_string().contains("missing_main_token_auth"));
}

#[test]
fn submit_consensus_action_payload_accepts_signed_main_token_treasury_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury-ok",
            "world-token-treasury-ok",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "DistributeMainTokenTreasury",
            "data": {
                "proposal_id": 1,
                "distribution_id": "treasury-1",
                "bucket_id": "ecosystem_pool",
                "distributions": [{
                    "account_id": "protocol:ecosystem-grant",
                    "amount": 50
                }]
            }
        }),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-token-treasury-ok",
        2,
        &[0x25, 0x29],
    );
    runtime
        .submit_consensus_action_payload(1, payload)
        .expect("signed treasury payload should pass");
}

#[test]
fn submit_consensus_action_payload_rejects_signed_main_token_treasury_action_with_wrong_controller_slot()
 {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury-wrong-slot",
            "world-token-treasury-wrong-slot",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "DistributeMainTokenTreasury",
            "data": {
                "proposal_id": 1,
                "distribution_id": "treasury-1",
                "bucket_id": "ecosystem_pool",
                "distributions": [{
                    "account_id": "protocol:ecosystem-grant",
                    "amount": 50
                }]
            }
        }),
        "msig.treasury.v1",
        "world-token-treasury-wrong-slot",
        2,
        &[0x25, 0x29],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("wrong treasury controller slot must fail");
    assert!(err.to_string().contains("treasury controller slot"));
}

#[test]
fn submit_consensus_action_payload_rejects_treasury_when_allowlist_is_empty() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury-policy-missing",
            "world-token-treasury-policy-missing",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "DistributeMainTokenTreasury",
            "data": {
                "proposal_id": 1,
                "distribution_id": "treasury-1",
                "bucket_id": "ecosystem_pool",
                "distributions": [{
                    "account_id": "protocol:ecosystem-grant",
                    "amount": 50
                }]
            }
        }),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-token-treasury-policy-missing",
        1,
        &[0x25],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("empty treasury allowlist must fail");
    assert!(err.to_string().contains("allowlist is empty"));
}

#[test]
fn submit_consensus_action_payload_rejects_treasury_when_threshold_not_met() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury-threshold-miss",
            "world-token-treasury-threshold-miss",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "DistributeMainTokenTreasury",
            "data": {
                "proposal_id": 1,
                "distribution_id": "treasury-1",
                "bucket_id": "ecosystem_pool",
                "distributions": [{
                    "account_id": "protocol:ecosystem-grant",
                    "amount": 50
                }]
            }
        }),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-token-treasury-threshold-miss",
        1,
        &[0x25],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("treasury threshold mismatch must fail");
    assert!(err.to_string().contains("threshold mismatch"));
}

#[test]
fn submit_consensus_action_payload_rejects_treasury_when_signer_not_allowlisted() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-treasury-allowlist-miss",
            "world-token-treasury-allowlist-miss",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            1,
            &[0x25],
        ))
        .expect("controller binding"),
    );
    let payload = encode_signed_main_token_runtime_payload(
        json!({
            "type": "DistributeMainTokenTreasury",
            "data": {
                "proposal_id": 1,
                "distribution_id": "treasury-1",
                "bucket_id": "ecosystem_pool",
                "distributions": [{
                    "account_id": "protocol:ecosystem-grant",
                    "amount": 50
                }]
            }
        }),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-token-treasury-allowlist-miss",
        0x27,
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("treasury signer outside allowlist must fail");
    assert!(err.to_string().contains("not allowlisted"));
}

#[test]
fn submit_consensus_action_payload_rejects_unsigned_restricted_grant_admin_registry_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-restricted-admin",
            "world-token-restricted-admin",
            NodeRole::Observer,
        )
        .expect("config"),
    );
    let payload = encode_unsigned_runtime_payload(json!({
        "type": "UpdateRestrictedStarterClaimAdminRegistry",
        "data": {
            "controller_account_id": DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
            "next_admin_account_ids": ["liveops"]
        }
    }));
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("unsigned restricted admin registry payload must fail");
    assert!(err.to_string().contains("missing_main_token_auth"));
}

#[test]
fn submit_consensus_action_payload_accepts_signed_restricted_grant_admin_registry_action() {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-restricted-admin-ok",
            "world-token-restricted-admin-ok",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "UpdateRestrictedStarterClaimAdminRegistry",
            "data": {
                "controller_account_id": DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
                "next_admin_account_ids": ["liveops", "ops_backup"]
            }
        }),
        DEFAULT_ECOSYSTEM_TREASURY_CONTROLLER_SLOT,
        "world-token-restricted-admin-ok",
        2,
        &[0x25, 0x29],
    );
    runtime
        .submit_consensus_action_payload(1, payload)
        .expect("signed restricted admin registry payload should pass");
}

#[test]
fn submit_consensus_action_payload_rejects_restricted_grant_admin_registry_action_with_wrong_controller_slot()
 {
    let runtime = NodeRuntime::new(
        NodeConfig::new(
            "node-token-restricted-admin-wrong-slot",
            "world-token-restricted-admin-wrong-slot",
            NodeRole::Observer,
        )
        .expect("config")
        .with_main_token_controller_binding(configured_controller_binding(
            2,
            &[0x24, 0x28],
            2,
            &[0x25, 0x29],
        ))
        .expect("controller binding"),
    );
    let payload = encode_threshold_signed_main_token_runtime_payload(
        json!({
            "type": "UpdateRestrictedStarterClaimAdminRegistry",
            "data": {
                "controller_account_id": "msig.foundation_ops.v1",
                "next_admin_account_ids": ["liveops"]
            }
        }),
        "msig.foundation_ops.v1",
        "world-token-restricted-admin-wrong-slot",
        2,
        &[0x25, 0x29],
    );
    let err = runtime
        .submit_consensus_action_payload(1, payload)
        .expect_err("wrong restricted admin registry controller slot must fail");
    assert!(
        err.to_string()
            .contains("restricted claim admin registry controller slot")
    );
}

#[test]
fn local_main_token_wire_amount_verifies_decimal_u128_strings_above_u64_max() {
    use crate::node_runtime_core::LocalMainTokenWireAmount;
    use serde_json::json;

    let ten_billion_oc = json!("10000000000000000000");
    let max_u128 = json!("340282366920938463463374607431768211455");
    let parsed_10b = LocalMainTokenWireAmount::from_json_value(&ten_billion_oc).expect("10^19");
    let parsed_max = LocalMainTokenWireAmount::from_json_value(&max_u128).expect("u128::MAX");
    assert_eq!(
        serde_json::to_value(parsed_10b).expect("re-serialize 10^19"),
        ten_billion_oc
    );
    assert_eq!(
        serde_json::to_value(parsed_max).expect("re-serialize u128::MAX"),
        max_u128
    );

    let legacy_num = json!(325);
    let parsed_legacy = LocalMainTokenWireAmount::from_json_value(&legacy_num).expect("u64 num");
    assert_eq!(
        serde_json::to_value(parsed_legacy).expect("re-serialize u64"),
        legacy_num
    );

    for invalid in [
        json!(""),
        json!("00"),
        json!("01"),
        json!("-1"),
        json!("340282366920938463463374607431768211456"),
    ] {
        assert!(LocalMainTokenWireAmount::from_json_value(&invalid).is_none());
    }
}

#[test]
fn submit_consensus_action_payload_enforces_bound_chain_id_and_rejects_replay() {
    let runtime = NodeRuntime::new(
        NodeConfig::new("node-formal", "formal-fixture-world", NodeRole::Observer).expect("cfg"),
    )
    .with_bound_chain_id("formal-fixture-chain");
    let (pk, _) = token_auth_test_signer(0x46);
    let acct = main_token_account_id_from_public_key(pk.as_str());
    let mk_tx = |cid: &str| {
        encode_signed_main_token_runtime_payload(
            json!({"type": "TransferMainToken", "data": {"from_account_id": acct, "to_account_id": "protocol:receiver", "amount": 7, "nonce": 1, "chain_id": cid}}),
            acct.as_str(),
            cid,
            0x46,
        )
    };
    runtime
        .submit_consensus_action_payload(1, mk_tx("formal-fixture-chain"))
        .expect("bound chain_id accepted");
    let err = runtime
        .submit_consensus_action_payload(2, mk_tx("formal-fixture-world"))
        .expect_err("world_id rejected when bound_chain_id differs");
    assert!(err.to_string().contains("chain_id does not match"));
    let wrong_claim = encode_signed_main_token_runtime_payload(
        json!({"type": "ClaimMainTokenVesting", "data": {"bucket_id": "team_long_term_vesting", "beneficiary": "protocol:team-core-vesting", "nonce": 1}}),
        "protocol:team-core-vesting",
        "oasis7-testnet-1",
        0x45,
    );
    let claim_err = runtime
        .submit_consensus_action_payload(3, wrong_claim)
        .expect_err("cross-chain claim replay rejected");
    assert!(claim_err.to_string().contains("chain_id does not match"));
}

#[test]
fn submit_consensus_action_payload_enforces_agent_claim_and_release_owner_signatures() {
    use oasis7_client_api::runtime_action_auth::{
        sign_claim_agent_action, sign_release_agent_claim_action,
    };

    let runtime = NodeRuntime::new(
        NodeConfig::new("node-agent-claim", "world-agent-claim", NodeRole::Observer)
            .expect("config"),
    )
    .with_bound_chain_id("oasis7-mainnet-1");
    let (pk_hex, sk_hex) = token_auth_test_signer(0x51);
    let owner_acct = main_token_account_id_from_public_key(pk_hex.as_str());

    for kind in ["ClaimAgent", "ReleaseAgentClaim"] {
        let unsigned = encode_unsigned_runtime_payload(json!({
            "type": kind,
            "data": { "claimer_agent_id": "agent-a", "target_agent_id": "agent-b" }
        }));
        let err = runtime
            .submit_consensus_action_payload(1, unsigned)
            .expect_err("unsigned claim/release must be rejected at consensus ingress");
        assert!(err.to_string().contains("missing_main_token_auth"));
    }

    let (signed_claim, _) = sign_claim_agent_action(
        "agent-a",
        "agent-b",
        &owner_acct,
        "oasis7-mainnet-1",
        1,
        &pk_hex,
        &sk_hex,
    )
    .expect("sign claim");
    let claim_cbor = encode_unsigned_runtime_payload(
        serde_json::to_value(&signed_claim).expect("serialize signed claim"),
    );
    runtime
        .submit_consensus_action_payload(2, claim_cbor)
        .expect("inline signed ClaimAgent accepted at consensus ingress");

    let (signed_release, _) = sign_release_agent_claim_action(
        "agent-a",
        "agent-b",
        &owner_acct,
        "oasis7-mainnet-1",
        2,
        &pk_hex,
        &sk_hex,
    )
    .expect("sign release");
    let release_cbor = encode_unsigned_runtime_payload(
        serde_json::to_value(&signed_release).expect("serialize signed release"),
    );
    runtime
        .submit_consensus_action_payload(3, release_cbor)
        .expect("inline signed ReleaseAgentClaim accepted at consensus ingress");

    let (wrong_chain_claim, _) = sign_claim_agent_action(
        "agent-a",
        "agent-b",
        &owner_acct,
        "oasis7-testnet-9",
        3,
        &pk_hex,
        &sk_hex,
    )
    .expect("sign wrong-chain claim");
    let wrong_chain_err = runtime
        .submit_consensus_action_payload(
            4,
            encode_unsigned_runtime_payload(serde_json::to_value(&wrong_chain_claim).unwrap()),
        )
        .expect_err("wrong chain_id must fail");
    assert!(
        wrong_chain_err
            .to_string()
            .contains("chain_id does not match")
    );

    let mut tampered = serde_json::to_value(&signed_claim).unwrap();
    tampered["data"]["target_agent_id"] = json!("agent-forged");
    let forged_err = runtime
        .submit_consensus_action_payload(5, encode_unsigned_runtime_payload(tampered))
        .expect_err("forged target_agent_id must fail Ed25519 verification");
    assert!(forged_err.to_string().contains("signature"));
}

#[test]
fn submit_consensus_action_payload_rejects_non_canonical_transfer_recipient_keys() {
    let runtime = NodeRuntime::new(
        NodeConfig::new("node-acct-guard", "world-acct-guard", NodeRole::Observer).expect("cfg"),
    );
    let (pk_hex, _) = token_auth_test_signer(0x52);
    let from_acct = main_token_account_id_from_public_key(pk_hex.as_str());
    let upper_pk = format!("oc:pk:{}", "A".repeat(64));

    for bad_to in [
        "agent-1",
        "player:bob",
        "treasury:ecosystem_pool",
        "mtctrl:oc:pk:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        upper_pk.as_str(),
    ] {
        let payload = encode_signed_main_token_runtime_payload(
            json!({
                "type": "TransferMainToken",
                "data": {
                    "from_account_id": from_acct,
                    "to_account_id": bad_to,
                    "amount": 10,
                    "nonce": 1
                }
            }),
            from_acct.as_str(),
            "world-acct-guard",
            0x52,
        );
        let err = runtime
            .submit_consensus_action_payload(1, payload)
            .expect_err("non-canonical transfer recipient must fail consensus admission");
        assert!(
            err.to_string().contains("account_id"),
            "unexpected error for {bad_to}: {err}"
        );
    }
}
