use crate::{
    Action, DomainEvent, GovernanceExecutionPolicy, MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
    MainTokenConfig, MainTokenGenesisAllocationPlan, RejectReason, World, WorldEventBody,
};
use ed25519_dalek::SigningKey;
use oasis7_client_api::runtime_action_auth::{
    sign_claim_agent_action, sign_main_token_runtime_action_auth_with_context,
    sign_release_agent_claim_action, verify_main_token_runtime_action_auth_for_chain,
};
use oasis7_world_state::world::main_token_monetary_publication::{MonetaryEdits, MonetaryRead};

const OC: u128 = 1_000_000_000;
const CHAIN_ID: &str = "oasis7-mainnet-1";

fn test_keypair(seed_byte: u8) -> (String, String, String) {
    let sk_bytes = [seed_byte; 32];
    let signing_key = SigningKey::from_bytes(&sk_bytes);
    let pub_hex = hex::encode(signing_key.verifying_key().to_bytes());
    let priv_hex = hex::encode(sk_bytes);
    let account_id = format!("oc:pk:{pub_hex}");
    (pub_hex, priv_hex, account_id)
}

#[test]
fn closed_loop_canonical_funding_signed_claim_release_refund_and_transfer_parity() {
    let (funder_pub, _funder_priv, funder_acct) = test_keypair(0x11);
    let (owner_pub, owner_priv, owner_acct) = test_keypair(0x22);
    let (_recipient_pub, _recipient_priv, recipient_acct) = test_keypair(0x33);
    assert_eq!(funder_pub.len(), 64);

    let mut world = World::new();
    world.set_chain_id_for_tests(CHAIN_ID);
    world
        .set_governance_execution_policy(GovernanceExecutionPolicy {
            epoch_length_ticks: 1,
            ..GovernanceExecutionPolicy::default()
        })
        .expect("set 1-tick epoch policy");
    world.set_main_token_config(MainTokenConfig {
        initial_supply: 10_000 * OC,
        ..MainTokenConfig::default()
    });
    for agent_id in ["starter-agent", "claimer", "target"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent_id.to_string(),
            pos: crate::tests::pos(0, 0),
        });
    }
    world.step().expect("register agents");

    let checkpoint = world.snapshot();
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![
            MainTokenGenesisAllocationPlan {
                bucket_id: "funder_seed".to_string(),
                ratio_bps: 5_000,
                recipient: funder_acct.clone(),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
            MainTokenGenesisAllocationPlan {
                bucket_id: "eco_direct".to_string(),
                ratio_bps: 5_000,
                recipient: format!("treasury:{MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL}"),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
        ],
    });
    world.submit_action(Action::ClaimMainTokenVesting {
        bucket_id: "funder_seed".to_string(),
        beneficiary: funder_acct.clone(),
        nonce: 1,
        priority_tip: None,
        max_fee: None,
    });
    world.submit_action(Action::ClaimStarterOc {
        agent_id: "starter-agent".to_string(),
        player_id: "owner-player".to_string(),
        public_key: Some(owner_pub.to_ascii_uppercase()),
        sybil_attestation: None,
    });
    world.submit_action(Action::TransferMainToken {
        from_account_id: funder_acct.clone(),
        to_account_id: owner_acct.clone(),
        amount: 600 * OC,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: Some("fund-canonical-owner".to_string()),
        chain_id: Some(CHAIN_ID.to_string()),
        network_id: None,
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    });
    world
        .step()
        .expect("initialize genesis, starter claim, and canonical funding");

    assert!(
        !world
            .state()
            .main_token_balances
            .contains_key("starter-agent")
    );
    assert!(!world.state().main_token_balances.contains_key("claimer"));
    assert!(!world.state().main_token_balances.contains_key("target"));
    let funded_balance = world.main_token_liquid_balance(&owner_acct);
    assert_eq!(funded_balance, 600 * OC + 100_000_000);

    // Signed ClaimAgent (nonce 1 under mtctrl:<owner_acct>) debits 325 OC upfront and locks 200 OC bond.
    let (claim_action, _) = sign_claim_agent_action(
        "claimer",
        "target",
        &owner_acct,
        CHAIN_ID,
        1,
        &owner_pub,
        &owner_priv,
    )
    .expect("sign ClaimAgent");
    world.submit_action(claim_action);
    world.step().expect("apply signed ClaimAgent");

    let claim = world.agent_claim("target").expect("claim created").clone();
    assert_eq!(claim.owner_account_id.as_deref(), Some(owner_acct.as_str()));
    assert_eq!(claim.locked_bond_amount, 200 * OC);
    assert_eq!(world.main_token_controller_last_nonce(&owner_acct), Some(1));
    assert_eq!(world.main_token_last_transfer_nonce(&owner_acct), None);
    assert!(!world.state().main_token_balances.contains_key("claimer"));
    assert!(!world.state().main_token_balances.contains_key("target"));

    // Signed ReleaseAgentClaim (nonce 2 under mtctrl:<owner_acct>) + cooldown settlement refunds 200 OC bond.
    let (release_action, _) = sign_release_agent_claim_action(
        "claimer",
        "target",
        &owner_acct,
        CHAIN_ID,
        2,
        &owner_pub,
        &owner_priv,
    )
    .expect("sign ReleaseAgentClaim");
    world.submit_action(release_action);
    world.step().expect("request signed ReleaseAgentClaim");
    assert_eq!(world.main_token_controller_last_nonce(&owner_acct), Some(2));

    let cooldown = claim.release_cooldown_epochs;
    for _ in 0..cooldown.saturating_sub(1) {
        world.step().expect("advance release cooldown");
    }
    let before_refund = world.main_token_liquid_balance(&owner_acct);
    world.step().expect("settle cooldown bond refund");
    assert!(world.agent_claim("target").is_none());
    let after_refund = world.main_token_liquid_balance(&owner_acct);
    assert!(after_refund >= before_refund + 200 * OC - claim.upkeep_per_epoch);

    // Owner signs TransferMainToken with the exact same Ed25519 keypair (transfer nonce 1) to move refunded 200 OC out.
    let transfer_out = Action::TransferMainToken {
        from_account_id: owner_acct.clone(),
        to_account_id: recipient_acct.clone(),
        amount: 200 * OC,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: Some("refunded-bond-transfer".to_string()),
        chain_id: Some(CHAIN_ID.to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: None,
        fee_asset_id: None,
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    };
    let transfer_proof = sign_main_token_runtime_action_auth_with_context(
        &transfer_out,
        &owner_acct,
        CHAIN_ID,
        None,
        &owner_pub,
        &owner_priv,
    )
    .expect("sign TransferMainToken");
    verify_main_token_runtime_action_auth_for_chain(&transfer_out, &transfer_proof, CHAIN_ID)
        .expect("verify TransferMainToken Ed25519 proof");
    world.submit_action(transfer_out);
    world.step().expect("transfer refunded 200 OC out");

    assert_eq!(world.main_token_liquid_balance(&recipient_acct), 200 * OC);
    assert_eq!(world.main_token_last_transfer_nonce(&owner_acct), Some(1));
    assert_eq!(world.main_token_controller_last_nonce(&owner_acct), Some(2));
    assert!(
        !world
            .state()
            .main_token_balances
            .contains_key("starter-agent")
    );
    assert!(!world.state().main_token_balances.contains_key("claimer"));
    assert!(!world.state().main_token_balances.contains_key("target"));

    let replayed =
        World::from_snapshot(checkpoint, world.journal().clone()).expect("journal replay succeeds");
    assert_eq!(replayed.journal(), world.journal());
    assert_eq!(
        replayed.snapshot().journal_commitment,
        world.snapshot().journal_commitment
    );
    let mut expected_state = world.state().clone();
    expected_state.time = replayed.state().time;
    expected_state.agent_claim_last_processed_epoch =
        replayed.state().agent_claim_last_processed_epoch;
    assert_eq!(replayed.state(), &expected_state);

    let restored = World::from_snapshot(world.snapshot(), world.journal().clone())
        .expect("full snapshot restore succeeds");
    assert_eq!(
        restored.current_state_root_hash().unwrap(),
        world.current_state_root_hash().unwrap()
    );
}

#[test]
fn signed_claim_and_release_reject_wrong_chain_nonce_replay_and_non_owner_and_illegal_recipient() {
    use crate::world::event_processing::evaluate_monetary;

    let (owner_pub, owner_priv, owner_acct) = test_keypair(0x44);
    let (attacker_pub, attacker_priv, attacker_acct) = test_keypair(0x55);

    let mut world = World::new();
    world.set_chain_id_for_tests(CHAIN_ID);
    world.set_main_token_config(MainTokenConfig {
        initial_supply: 2_000 * OC,
        ..MainTokenConfig::default()
    });
    for agent_id in ["claimer", "target", "target-2"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: agent_id.to_string(),
            pos: crate::tests::pos(0, 0),
        });
    }
    world.submit_action(Action::InitializeMainTokenGenesis {
        allocations: vec![
            MainTokenGenesisAllocationPlan {
                bucket_id: "owner_seed".to_string(),
                ratio_bps: 5_000,
                recipient: owner_acct.clone(),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
            MainTokenGenesisAllocationPlan {
                bucket_id: "attacker_seed".to_string(),
                ratio_bps: 5_000,
                recipient: attacker_acct.clone(),
                cliff_epochs: 0,
                linear_unlock_epochs: 0,
                start_epoch: 0,
            },
        ],
    });
    world.submit_action(Action::ClaimMainTokenVesting {
        bucket_id: "owner_seed".to_string(),
        beneficiary: owner_acct.clone(),
        nonce: 1,
        priority_tip: None,
        max_fee: None,
    });
    world.submit_action(Action::ClaimMainTokenVesting {
        bucket_id: "attacker_seed".to_string(),
        beneficiary: attacker_acct.clone(),
        nonce: 1,
        priority_tip: None,
        max_fee: None,
    });
    world
        .step()
        .expect("register agents and seed canonical balances");

    // 1) Wrong chain_id rejected.
    let (wrong_chain_claim, _) = sign_claim_agent_action(
        "claimer",
        "target",
        &owner_acct,
        "oasis7-testnet-1",
        1,
        &owner_pub,
        &owner_priv,
    )
    .unwrap();
    let id1 = world.submit_action(wrong_chain_claim);
    world.step().unwrap();
    assert!(world.agent_claim("target").is_none());
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, .. }) if *action_id == id1
    )));

    // 2) Forged signer public_key vs owner_account_id rejected.
    let (mut forged_claim, _) = sign_claim_agent_action(
        "claimer",
        "target",
        &owner_acct,
        CHAIN_ID,
        1,
        &owner_pub,
        &owner_priv,
    )
    .unwrap();
    if let Action::ClaimAgent { public_key, .. } = &mut forged_claim {
        *public_key = Some(attacker_pub.clone());
    }
    let id2 = world.submit_action(forged_claim);
    world.step().unwrap();
    assert!(world.agent_claim("target").is_none());
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason: RejectReason::RuleDenied { notes } })
            if *action_id == id2 && notes.iter().any(|n| n.contains("claim agent auth rejected"))
    )));

    // 3) Valid owner claim succeeds, then replayed nonce 1 is rejected, and attacker release is rejected.
    let (valid_claim, _) = sign_claim_agent_action(
        "claimer",
        "target",
        &owner_acct,
        CHAIN_ID,
        1,
        &owner_pub,
        &owner_priv,
    )
    .unwrap();
    world.submit_action(valid_claim);
    world.step().unwrap();
    assert!(world.agent_claim("target").is_some());

    let (replay_claim, _) = sign_claim_agent_action(
        "claimer",
        "target-2",
        &owner_acct,
        CHAIN_ID,
        1,
        &owner_pub,
        &owner_priv,
    )
    .unwrap();
    let id3 = world.submit_action(replay_claim);
    world.step().unwrap();
    assert!(world.agent_claim("target-2").is_none());
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, .. }) if *action_id == id3
    )));

    let (attacker_release, _) = sign_release_agent_claim_action(
        "claimer",
        "target",
        &attacker_acct,
        CHAIN_ID,
        1,
        &attacker_pub,
        &attacker_priv,
    )
    .unwrap();
    let id4 = world.submit_action(attacker_release);
    world.step().unwrap();
    assert!(
        world
            .agent_claim("target")
            .unwrap()
            .release_requested_at_epoch
            .is_none()
    );
    assert!(world.journal().events.iter().any(|e| matches!(
        &e.body,
        WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason: RejectReason::RuleDenied { notes } })
            if *action_id == id4 && notes.iter().any(|n| n.contains("owner_account_id mismatch"))
    )));

    // 4) Non-canonical TransferMainToken recipient keys are deterministically rejected under public chain guards.
    for bad_to in [
        "agent-1",
        "alice",
        "treasury:ecosystem_pool",
        "mtctrl:msig.v1",
        "oc:pk:1234",
        "oc:pk:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
    ] {
        let edits = MonetaryEdits::default();
        let account = |key: &str| world.state.main_token_balances.get(key);
        let treasury = |key: &str| world.state.main_token_treasury_balances.get(key).copied();
        let read = MonetaryRead {
            base: oasis7_world_state::AsPublicationWorldView::as_publication_world_view(
                &world.state,
            ),
            now: world.state.time,
            policy_epoch: world.current_governance_epoch(),
            edits: &edits,
            supply: &world.state.main_token_supply,
            account: &account,
            treasury: &treasury,
            pending_ledger: false,
            expected_chain_id: Some(CHAIN_ID),
            committed_at_unix_ms: Some(1_700_000_000_000),
            enforce_public_chain_guards: true,
        };
        let bad_action = Action::TransferMainToken {
            from_account_id: owner_acct.clone(),
            to_account_id: bad_to.to_string(),
            amount: OC,
            nonce: 1,
            asset_id: Some("main_token".to_string()),
            memo: None,
            chain_id: Some(CHAIN_ID.to_string()),
            network_id: Some("mainnet".to_string()),
            tx_version: Some(2),
            tx_type: Some("asset_transfer".to_string()),
            valid_until_unix_ms: None,
            max_fee: None,
            fee_asset_id: None,
            application_payload_hash: None,
            client_request_id: None,
            priority_tip: None,
        };
        let (ev, delta) = evaluate_monetary(read, 99, &bad_action, None).unwrap();
        assert!(delta.is_none(), "bad recipient {bad_to} must be rejected");
        assert!(
            matches!(ev, DomainEvent::ActionRejected { .. }),
            "expected ActionRejected for {bad_to}, got {ev:?}"
        );
    }
}
