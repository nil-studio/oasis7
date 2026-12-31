use super::*;

const LEGACY_V1_PRIVATE_KEY: &str =
    "c7a149783d4d97d4b36f6f97ae43eb71af7fe595b7f717d329c96be3e58fdc29";
const LEGACY_V1_PUBLIC_KEY: &str =
    "fded5085f1e8099257b7bfb2346eb6bd4194c3351d8f97686b18cfcc5969e0a3";
const V2_PRIVATE_KEY: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const V2_PUBLIC_KEY: &str = "d04ab232742bb4ab3a1368bd4615e4e6d0224ab71a016baf8520a332c9778737";
const V2_TO_ACCOUNT: &str =
    "oc:pk:204040e364c10f2bec9c1fe500a1cd4c247c89d650a01ed7e82caba867877c21";
const V2_SIGNATURE: &str = "octransferauth:v2:3fd629a44b16b1be40f20354756d1823aaf07d612c9823dc61a6505a9615e808f58f039f38a5d60cfccd8cc354bf01f61ca1a1d3723a5585b2a45bd2870d9e02";

fn missing_chain_id_transfer() -> runtime::Action {
    runtime::Action::TransferMainToken {
        from_account_id: format!("oc:pk:{LEGACY_V1_PUBLIC_KEY}"),
        to_account_id: "oc:pk:1111111111111111111111111111111111111111111111111111111111111111"
            .to_string(),
        amount: 1,
        nonce: 1,
        asset_id: None,
        memo: None,
        chain_id: None,
        network_id: None,
        tx_version: None,
        tx_type: None,
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    }
}

fn v2_action() -> runtime::Action {
    runtime::Action::TransferMainToken {
        from_account_id: format!("oc:pk:{V2_PUBLIC_KEY}"),
        to_account_id: V2_TO_ACCOUNT.to_string(),
        amount: 9,
        nonce: 4,
        asset_id: Some("main_token".to_string()),
        memo: Some("bridge:deposit:alpha".to_string()),
        chain_id: Some("oasis7-main".to_string()),
        network_id: Some("prod".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: Some(1_900_000_000_000),
        max_fee: Some(42),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: Some("sha256:payload-alpha".to_string()),
        client_request_id: Some("client-alpha".to_string()),
        priority_tip: None,
    }
}

#[test]
fn missing_chain_id_and_retired_v1_prefix_are_deterministically_rejected() {
    let action = missing_chain_id_transfer();
    let account_id = format!("oc:pk:{LEGACY_V1_PUBLIC_KEY}");
    let err = sign_main_token_runtime_action_auth(
        &action,
        account_id.as_str(),
        LEGACY_V1_PUBLIC_KEY,
        LEGACY_V1_PRIVATE_KEY,
    )
    .expect_err("transfer without chain_id must be rejected");
    assert!(matches!(err, MainTokenActionAuthError::InvalidRequest(_)));

    let v2 = v2_action();
    let mut forged_v1 = sign_main_token_runtime_action_auth(
        &v2,
        format!("oc:pk:{V2_PUBLIC_KEY}").as_str(),
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("v2 proof");
    forged_v1.signature = Some(forged_v1.signature.unwrap().replacen(
        "octransferauth:v2:",
        "octransferauth:v1:",
        1,
    ));
    let verify_err = verify_main_token_runtime_action_auth(&v2, &forged_v1)
        .expect_err("retired v1 prefix must be rejected");
    assert!(matches!(
        verify_err,
        MainTokenActionAuthError::InvalidSignature(_)
    ));
}

#[test]
fn noncanonical_transfer_signing_accounts_are_rejected() {
    let action = runtime::Action::TransferMainToken {
        from_account_id: "player:alice".to_string(),
        to_account_id: "player:bob".to_string(),
        amount: 9,
        nonce: 8,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-main".to_string()),
        network_id: None,
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    };
    let err = sign_main_token_runtime_action_auth(
        &action,
        "player:alice",
        LEGACY_V1_PUBLIC_KEY,
        LEGACY_V1_PRIVATE_KEY,
    )
    .expect_err("noncanonical player: account must be rejected for transfer signing");
    assert!(matches!(err, MainTokenActionAuthError::AccountMismatch(_)));
}

#[test]
fn canonical_transfer_signing_keeps_a1_account_binding_and_v2_vector() {
    let action = v2_action();
    let account_id = format!("oc:pk:{V2_PUBLIC_KEY}");
    let mismatch = sign_main_token_runtime_action_auth(
        &action,
        account_id.as_str(),
        LEGACY_V1_PUBLIC_KEY,
        LEGACY_V1_PRIVATE_KEY,
    )
    .expect_err("canonical account must stay A1-bound");
    assert!(matches!(
        mismatch,
        MainTokenActionAuthError::AccountMismatch(_)
    ));

    let expected_payload = format!(
        r#"{{"version":1,"operation":"transfer_main_token","account_id":"{account_id}","public_key":"{V2_PUBLIC_KEY}","action":{{"type":"TransferMainToken","data":{{"from_account_id":"{account_id}","to_account_id":"{V2_TO_ACCOUNT}","amount":"9","nonce":4,"asset_id":"main_token","memo":"bridge:deposit:alpha","chain_id":"oasis7-main","network_id":"prod","tx_version":2,"tx_type":"asset_transfer","valid_until_unix_ms":1900000000000,"max_fee":"42","fee_asset_id":"main_token","application_payload_hash":"sha256:payload-alpha","client_request_id":"client-alpha"}}}}}}"#,
    );
    let payload =
        build_main_token_action_signing_payload(&action, account_id.as_str(), V2_PUBLIC_KEY)
            .expect("v2 payload");
    assert_eq!(payload, expected_payload.as_bytes());

    let proof = sign_main_token_runtime_action_auth_with_context(
        &action,
        account_id.as_str(),
        "oasis7-main",
        None,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("v2 proof");
    assert_eq!(proof.chain_id.as_deref(), Some("oasis7-main"));
    assert_eq!(proof.signature.as_deref(), Some(V2_SIGNATURE));
    verify_main_token_runtime_action_auth_for_chain(&action, &proof, "oasis7-main")
        .expect("v2 verify on matching chain");
    assert!(
        verify_main_token_runtime_action_auth_for_chain(&action, &proof, "oasis7-testnet-1")
            .is_err()
    );
}

#[test]
fn threshold_transfer_signing_and_verification_are_rejected() {
    let action = v2_action();
    let account_id = format!("oc:pk:{V2_PUBLIC_KEY}");
    let err = sign_threshold_main_token_runtime_action_auth_with_context(
        &action,
        account_id.as_str(),
        "oasis7-main",
        None,
        2,
        &[
            (LEGACY_V1_PUBLIC_KEY, LEGACY_V1_PRIVATE_KEY),
            (V2_PUBLIC_KEY, V2_PRIVATE_KEY),
        ],
    )
    .expect_err("transfer must reject threshold scheme");
    assert!(matches!(err, MainTokenActionAuthError::InvalidRequest(_)));
}

#[test]
fn controller_actions_bind_chain_id_and_controller_nonce_against_cross_chain_replay() {
    let admin_action = runtime::Action::UpdateRestrictedStarterClaimAdminRegistry {
        controller_account_id: "msig.genesis.v1".into(),
        next_admin_account_ids: vec![format!("oc:pk:{V2_PUBLIC_KEY}")],
    };
    assert!(
        sign_threshold_main_token_runtime_action_auth_with_context(
            &admin_action,
            "msig.genesis.v1",
            "oasis7-mainnet-1",
            None,
            2,
            &[
                (LEGACY_V1_PUBLIC_KEY, LEGACY_V1_PRIVATE_KEY),
                (V2_PUBLIC_KEY, V2_PRIVATE_KEY),
            ],
        )
        .is_err(),
        "controller action must require controller_nonce > 0"
    );

    let proof = sign_threshold_main_token_runtime_action_auth_with_context(
        &admin_action,
        "msig.genesis.v1",
        "oasis7-mainnet-1",
        Some(3),
        2,
        &[
            (LEGACY_V1_PUBLIC_KEY, LEGACY_V1_PRIVATE_KEY),
            (V2_PUBLIC_KEY, V2_PRIVATE_KEY),
        ],
    )
    .expect("signed threshold admin registry proof");
    assert_eq!(proof.chain_id.as_deref(), Some("oasis7-mainnet-1"));
    assert_eq!(proof.controller_nonce, Some(3));
    verify_main_token_runtime_action_auth_for_chain(&admin_action, &proof, "oasis7-mainnet-1")
        .expect("matching chain_id + controller_nonce verifies");
    assert!(
        verify_main_token_runtime_action_auth_for_chain(&admin_action, &proof, "oasis7-testnet-1",)
            .is_err(),
        "cross-chain replay must fail"
    );
    let mut tampered_nonce = proof.clone();
    tampered_nonce.controller_nonce = Some(4);
    assert!(
        verify_main_token_runtime_action_auth_for_chain(
            &admin_action,
            &tampered_nonce,
            "oasis7-mainnet-1",
        )
        .is_err(),
        "tampering controller_nonce must invalidate signature"
    );
}

#[test]
fn fund_treasury_auth_enforces_oc_pk_ed25519_and_binds_chain_id() {
    let oc_pk = format!("oc:pk:{V2_PUBLIC_KEY}");
    let personal = runtime::Action::FundMainTokenTreasury {
        funding_id: "fund-ocpk".into(),
        funder_account_id: oc_pk.clone(),
        target_bucket_id: "ecosystem_pool".into(),
        amount: 50,
        nonce: 1,
        memo: None,
        priority_tip: None,
        max_fee: None,
    };
    let proof = sign_main_token_runtime_action_auth_with_context(
        &personal,
        &oc_pk,
        "oasis7-mainnet-1",
        None,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .unwrap();
    assert_eq!(
        verify_main_token_runtime_action_auth_for_chain(&personal, &proof, "oasis7-mainnet-1")
            .unwrap()
            .account_id,
        oc_pk
    );
    assert!(
        sign_threshold_main_token_runtime_action_auth_with_context(
            &personal,
            &oc_pk,
            "oasis7-mainnet-1",
            None,
            1,
            &[(V2_PUBLIC_KEY, V2_PRIVATE_KEY)],
        )
        .and_then(|p| {
            verify_main_token_runtime_action_auth_for_chain(&personal, &p, "oasis7-mainnet-1")
        })
        .is_err()
    );
}

#[test]
fn agent_claim_and_release_owner_auth_enforces_oc_pk_chain_id_nonce_and_inline_roundtrip() {
    let owner = format!("oc:pk:{V2_PUBLIC_KEY}");
    let (claim_action, claim_proof) = sign_claim_agent_action(
        "agent-root",
        "agent-target",
        owner.as_str(),
        "oasis7-main",
        1,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("sign claim_agent");
    assert!(
        claim_proof
            .signature
            .as_deref()
            .is_some_and(|sig| sig.starts_with(MAIN_TOKEN_AGENT_CLAIM_AUTH_SIGNATURE_V1_PREFIX))
    );
    let verified =
        verify_main_token_runtime_action_auth_for_chain(&claim_action, &claim_proof, "oasis7-main")
            .expect("verify claim_agent");
    assert_eq!(verified.account_id, owner);
    assert_eq!(verified.signer_public_keys, vec![V2_PUBLIC_KEY.to_string()]);

    let extracted = extract_inline_agent_claim_auth_proof(&claim_action)
        .expect("extract inline proof")
        .expect("claim_agent inline proof");
    assert_eq!(extracted, claim_proof);
    verify_main_token_runtime_action_auth_for_chain(&claim_action, &extracted, "oasis7-main")
        .expect("verify extracted inline proof");

    let (release_action, release_proof) = sign_release_agent_claim_action(
        "agent-root",
        "agent-target",
        owner.as_str(),
        "oasis7-main",
        2,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("sign release_agent_claim");
    assert!(release_proof.signature.as_deref().is_some_and(|sig| {
        sig.starts_with(MAIN_TOKEN_AGENT_CLAIM_RELEASE_AUTH_SIGNATURE_V1_PREFIX)
    }));
    verify_main_token_runtime_action_auth_for_chain(&release_action, &release_proof, "oasis7-main")
        .expect("verify release_agent_claim");

    // Cross-domain replay, wrong chain_id, non-canonical account_id, signer mismatch, and nonce=0 must fail.
    assert!(
        verify_main_token_runtime_action_auth_for_chain(
            &release_action,
            &claim_proof,
            "oasis7-main"
        )
        .is_err()
    );
    assert!(
        verify_main_token_runtime_action_auth_for_chain(
            &claim_action,
            &claim_proof,
            "oasis7-testnet"
        )
        .is_err()
    );
    assert!(
        sign_claim_agent_action(
            "agent-root",
            "agent-target",
            "agent-root",
            "oasis7-main",
            1,
            V2_PUBLIC_KEY,
            V2_PRIVATE_KEY,
        )
        .is_err()
    );
    assert!(
        sign_claim_agent_action(
            "agent-root",
            "agent-target",
            owner.as_str(),
            "oasis7-main",
            0,
            V2_PUBLIC_KEY,
            V2_PRIVATE_KEY,
        )
        .is_err()
    );
    assert!(
        sign_claim_agent_action(
            "agent-root",
            "agent-target",
            owner.as_str(),
            "oasis7-main",
            1,
            LEGACY_V1_PUBLIC_KEY,
            LEGACY_V1_PRIVATE_KEY,
        )
        .is_err()
    );
}

#[test]
fn fee_and_priority_tip_fields_are_bound_into_monetary_and_claim_signatures() {
    let oc_pk = format!("oc:pk:{V2_PUBLIC_KEY}");
    let mut transfer = v2_action();
    if let runtime::Action::TransferMainToken { priority_tip, .. } = &mut transfer {
        *priority_tip = Some(500_000);
    }
    let tx_proof = sign_main_token_runtime_action_auth_with_context(
        &transfer,
        &oc_pk,
        "oasis7-main",
        None,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("sign transfer with priority_tip");
    verify_main_token_runtime_action_auth_for_chain(&transfer, &tx_proof, "oasis7-main")
        .expect("verify transfer with priority_tip");
    let mut tampered_tx = transfer.clone();
    if let runtime::Action::TransferMainToken { priority_tip, .. } = &mut tampered_tx {
        *priority_tip = Some(600_000);
    }
    assert!(
        verify_main_token_runtime_action_auth_for_chain(&tampered_tx, &tx_proof, "oasis7-main")
            .is_err()
    );

    let vesting = crate::build_claim_main_token_vesting_action_with_fee(
        "bucket-1",
        &oc_pk,
        1,
        Some(250_000),
        Some(2_000_000),
    );
    let vest_proof = sign_main_token_runtime_action_auth_with_context(
        &vesting,
        &oc_pk,
        "oasis7-main",
        None,
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("sign vesting with fee");
    verify_main_token_runtime_action_auth_for_chain(&vesting, &vest_proof, "oasis7-main")
        .expect("verify vesting with fee");
    let tampered_vest = crate::build_claim_main_token_vesting_action_with_fee(
        "bucket-1",
        &oc_pk,
        1,
        Some(250_000),
        Some(3_000_000),
    );
    assert!(
        verify_main_token_runtime_action_auth_for_chain(&tampered_vest, &vest_proof, "oasis7-main")
            .is_err()
    );

    let (claim_action, claim_proof) = sign_claim_agent_action_with_max_fee(
        "agent-1",
        "agent-1",
        &oc_pk,
        "oasis7-main",
        1,
        Some(5_000_000),
        V2_PUBLIC_KEY,
        V2_PRIVATE_KEY,
    )
    .expect("sign claim agent with max_fee");
    verify_main_token_runtime_action_auth_for_chain(&claim_action, &claim_proof, "oasis7-main")
        .expect("verify claim agent with max_fee");
    let mut tampered_claim = claim_action.clone();
    if let runtime::Action::ClaimAgent { max_fee, .. } = &mut tampered_claim {
        *max_fee = Some(6_000_000);
    }
    assert!(
        verify_main_token_runtime_action_auth_for_chain(
            &tampered_claim,
            &claim_proof,
            "oasis7-main",
        )
        .is_err()
    );
}
