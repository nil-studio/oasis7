use super::super::*;
use std::collections::{BTreeMap, BTreeSet};

#[path = "main_token/raw_monetary_core_publication_transaction_regressions.rs"]
mod raw_monetary_core_publication_transaction_regressions;
#[path = "main_token/raw_monetary_governance_publication_transaction_regressions.rs"]
mod raw_monetary_governance_publication_transaction_regressions;
#[path = "main_token/raw_policy_treasury_publication_transaction_regressions.rs"]
mod raw_policy_treasury_publication_transaction_regressions;
#[path = "main_token/raw_starter_oc_publication_transaction_regressions.rs"]
mod raw_starter_oc_publication_transaction_regressions;

pub(super) fn set_main_token_controller_registry_for_tests(
    world: &mut World,
    ecosystem_controller: &str,
) {
    world
        .set_governance_main_token_controller_registry(GovernanceMainTokenControllerRegistry {
            genesis_controller_account_id: "msig.genesis.v1".to_string(),
            treasury_bucket_controller_slots: BTreeMap::from([(
                MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
                ecosystem_controller.to_string(),
            )]),
            restricted_starter_claim_admin_account_ids: BTreeSet::new(),
            controller_signer_policies: BTreeMap::from([
                (
                    "msig.genesis.v1".to_string(),
                    GovernanceThresholdSignerPolicy {
                        threshold: 1,
                        allowed_public_keys: BTreeSet::from([
                            "6249e5a58278dbc4e629a16b5d33f6b84c39e3ceeb10e963bb9ef64ea4daac30"
                                .to_string(),
                        ]),
                    },
                ),
                (
                    ecosystem_controller.to_string(),
                    GovernanceThresholdSignerPolicy {
                        threshold: 2,
                        allowed_public_keys: BTreeSet::from([
                            "13c160fc0f516b9a5663aa00c2a5446be6467f68ce341fdd79cdb64224dffd20"
                                .to_string(),
                            "10fa4d90abf753ec1aa54aee3ea53bab25f43e7078897e1fb6a3777af2255bcb"
                                .to_string(),
                        ]),
                    },
                ),
            ]),
        })
        .expect("set controller registry for tests");
}

#[path = "main_token_core_tests.rs"]
mod core_tests;
#[path = "main_token_governance_tests.rs"]
mod governance_tests;

#[test]
fn unbound_claim_rejects_starter_sized_balance_without_liveops_funding() {
    const STARTER: u128 = 100_000_000;
    let mut world = World::new();
    for id in ["claimer", "target"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: crate::tests::pos(0, 0),
        });
    }
    world.step().expect("register unbound claim actors");
    // This independent control reaches slot-1 funding without an existing
    // starter binding or an industrial-delivery prerequisite.
    world.set_main_token_supply(MainTokenSupplyState {
        total_supply: STARTER,
        circulating_supply: STARTER,
        ..MainTokenSupplyState::default()
    });
    world
        .set_main_token_account_balance("claimer", STARTER, 0)
        .expect("seed the same liquid amount as the starter grant");
    assert!(!world.state().starter_oc_claims.contains_key("claimer"));
    assert_eq!(
        world.main_token_treasury_balance(
            MAIN_TOKEN_TREASURY_BUCKET_RESTRICTED_STARTER_CLAIM_LIVEOPS_POOL
        ),
        0
    );
    let before = world.main_token_supply().clone();
    let request = world.submit_action(crate::new_claim_agent_action("claimer", "target"));
    world.step().expect("reject the unaffordable unbound claim");
    let reason = world
        .journal()
        .events
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason })
                if *action_id == request =>
            {
                Some(reason)
            }
            _ => None,
        })
        .expect("exact unbound claim rejection");
    assert!(
        matches!(reason, RejectReason::RuleDenied { notes } if notes.iter().any(|note| note.contains("slot-1 eligible claim balance insufficient: eligible=100000000 liquid=100000000 restricted=0 amount=325000000000"))),
        "{reason:?}"
    );
    assert!(world.agent_claim("target").is_none());
    assert_eq!(world.main_token_liquid_balance("claimer"), STARTER);
    assert_eq!(world.main_token_supply(), &before);
}

#[test]
fn production_10b_oc_supply_crosses_u64_max_and_0_1_starter_oc_cannot_cover_claim() {
    const STARTER: u128 = 100_000_000;
    const ECOSYSTEM: u128 = 1_500_000_000_000_000_000;
    let mut w = World::new();
    let mut cfg = production_hardened_main_token_config();
    cfg.inflation_policy.epochs_per_year = 1;
    w.set_main_token_config(cfg);
    for id in ["c", "t"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: crate::tests::pos(0, 0),
        });
    }
    w.step().expect("register both agents");

    // Keep the frozen allocation ratios, but use immediate unlocks for this
    // mature-circulation fixture. A direct treasury allocation cannot vest.
    let mut allocations = core_tests::frozen_supply_genesis_sheet_fixture();
    allocations[4].recipient = "treasury:ecosystem_pool".into();
    for allocation in &mut allocations {
        allocation.cliff_epochs = 0;
        allocation.linear_unlock_epochs = 0;
    }
    w.submit_action(Action::InitializeMainTokenGenesis {
        allocations: allocations.clone(),
    });
    w.step().expect("initialize production-sized genesis");
    assert_eq!(
        w.main_token_supply().total_supply,
        FROZEN_MAIN_TOKEN_INITIAL_SUPPLY
    );
    assert_eq!(w.main_token_supply().circulating_supply, 0);
    assert_eq!(
        w.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        ECOSYSTEM
    );
    assert!(
        w.main_token_genesis_bucket("ecosystem_governance_reserve")
            .is_some()
    );

    let starter_pk = "1111111111111111111111111111111111111111111111111111111111111111";
    let starter_acct = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
    w.submit_action(Action::ClaimStarterOc {
        agent_id: "c".into(),
        player_id: "p1".into(),
        public_key: Some(starter_pk.into()),
        sybil_attestation: None,
    });
    w.step()
        .expect("claim starter from the initialized treasury");
    assert_eq!(w.main_token_liquid_balance(starter_acct), STARTER);
    assert_eq!(w.main_token_liquid_balance("c"), 0);
    let starter = &w.state().starter_oc_claims["c"];
    assert_eq!(starter.amount, STARTER);
    assert_eq!(
        starter.source_treasury_bucket_id.as_deref(),
        Some(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL)
    );
    assert_eq!(
        w.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        ECOSYSTEM - STARTER
    );
    assert_eq!(
        w.main_token_supply().total_supply,
        FROZEN_MAIN_TOKEN_INITIAL_SUPPLY
    );
    const {
        assert!(STARTER < crate::agent_claims::AGENT_CLAIM_BASE_UPKEEP_PER_EPOCH);
    };
    let rejected_claim = w.submit_action(crate::new_claim_agent_action("c", "t"));
    w.step().expect("reject the unaffordable claim");
    assert!(w.agent_claim("t").is_none());
    assert_eq!(w.main_token_liquid_balance(starter_acct), STARTER);
    // A real starter is already bound. An ordinary second actor is rejected
    // by the industrial-delivery rule before any funding quote is evaluated.
    let reason = w
        .journal()
        .events
        .iter()
        .find_map(|event| match &event.body {
            WorldEventBody::Domain(DomainEvent::ActionRejected { action_id, reason })
                if *action_id == rejected_claim =>
            {
                Some(reason)
            }
            _ => None,
        })
        .expect("exact bound starter claim rejection");
    assert!(
        matches!(reason, RejectReason::RuleDenied { notes } if notes.iter().any(|note| note == "additional_agent_requires_industrial_delivery")),
        "{reason:?}"
    );

    // Issuance uses circulating, not total, supply. Release the other six
    // allocations through the real vesting action; issuance stays in treasury.
    const VEST_TX_FEE: u128 = 1_000_000;
    const VEST_FEE_BURN: u128 = 300_000;
    for allocation in allocations
        .iter()
        .filter(|a| a.recipient != "treasury:ecosystem_pool")
    {
        let expected = FROZEN_MAIN_TOKEN_INITIAL_SUPPLY * u128::from(allocation.ratio_bps) / 10_000;
        w.submit_action(Action::ClaimMainTokenVesting {
            bucket_id: allocation.bucket_id.clone(),
            beneficiary: allocation.recipient.clone(),
            nonce: 1,
            priority_tip: None,
            max_fee: Some(VEST_TX_FEE),
        });
        w.step()
            .expect("release fixture allocation into circulation");
        assert_eq!(
            w.main_token_liquid_balance(&allocation.recipient),
            expected - VEST_TX_FEE
        );
        assert_eq!(
            w.main_token_genesis_bucket(&allocation.bucket_id)
                .expect("genesis bucket")
                .claimed_amount,
            expected
        );
    }
    let total_vest_fees = 6 * VEST_TX_FEE;
    let total_vest_burned = 6 * VEST_FEE_BURN;
    assert_eq!(
        w.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        total_vest_fees - total_vest_burned
    );
    let circulation = FROZEN_MAIN_TOKEN_INITIAL_SUPPLY - ECOSYSTEM + STARTER - total_vest_fees;
    assert_eq!(w.main_token_supply().circulating_supply, circulation);
    let expected_issued = circulation * 800 / 10_000;
    let buckets = [
        MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD,
        MAIN_TOKEN_TREASURY_BUCKET_NODE_SERVICE_REWARD,
        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
        MAIN_TOKEN_TREASURY_BUCKET_SECURITY_RESERVE,
    ];
    // At fixed circulation, twelve epochs are below u64::MAX and thirteen
    // cross it. Do not pretend issuance in treasury compounds circulation.
    assert!(FROZEN_MAIN_TOKEN_INITIAL_SUPPLY + 12 * expected_issued <= u128::from(u64::MAX));
    assert!(FROZEN_MAIN_TOKEN_INITIAL_SUPPLY + 13 * expected_issued > u128::from(u64::MAX));
    let epoch_ticks = w.governance_execution_policy().epoch_length_ticks.max(1);
    for e in 1..=13 {
        let before = buckets.map(|bucket| w.main_token_treasury_balance(bucket));
        w.state.time = e * epoch_ticks;
        w.apply_endogenous_main_token_epoch_issuance(e, 0)
            .expect("apply epoch issuance");
        let r = w
            .main_token_epoch_issuance_record(e)
            .unwrap_or_else(|| panic!("missing issuance receipt for epoch {e}"));
        assert_eq!(r.inflation_rate_bps, 800);
        assert_eq!(r.issued_amount, expected_issued);
        let amounts = [
            r.staking_reward_amount,
            r.node_service_reward_amount,
            r.ecosystem_pool_amount,
            r.security_reserve_amount,
        ];
        assert_eq!(amounts.iter().sum::<u128>(), expected_issued);
        for ((bucket, prior), amount) in buckets.into_iter().zip(before).zip(amounts) {
            assert_eq!(w.main_token_treasury_balance(bucket), prior + amount);
        }
        let s = w.main_token_supply();
        let issued = u128::from(e) * expected_issued;
        assert_eq!(s.total_issued, issued);
        assert_eq!(s.total_burned, total_vest_burned);
        assert_eq!(
            s.total_supply,
            FROZEN_MAIN_TOKEN_INITIAL_SUPPLY - total_vest_burned + issued
        );
        assert_eq!(s.circulating_supply, circulation);
    }
    assert!(w.main_token_supply().total_supply > u128::from(u64::MAX));
}

#[test]
fn public_chain_transfer_guards_enforce_chain_id_and_deterministic_block_expiry() {
    use crate::world::event_processing::{
        evaluate_monetary, main_token_endogenous::evaluate_endogenous_fee_settlement,
    };
    use oasis7_world_state::world::main_token_monetary_publication::{MonetaryEdits, MonetaryRead};

    let mut world = World::new();
    world.set_main_token_config(production_hardened_main_token_config());
    world.set_chain_id_for_tests("oasis7-mainnet-1");
    assert_eq!(world.bound_main_token_chain_id(), Some("oasis7-mainnet-1"));

    let mut allocations = core_tests::frozen_supply_genesis_sheet_fixture();
    allocations[4].recipient = "treasury:ecosystem_pool".to_string();
    allocations[4].cliff_epochs = 0;
    allocations[4].linear_unlock_epochs = 0;
    world.submit_action(Action::InitializeMainTokenGenesis { allocations });
    world.step().unwrap();
    assert!(
        world
            .main_token_genesis_bucket("ecosystem_governance_reserve")
            .is_some()
    );

    let sender = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
    let recipient = "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";
    world.state.main_token_balances.insert(
        sender.to_string(),
        MainTokenAccountBalance {
            account_id: sender.to_string(),
            liquid_balance: 5_000_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        },
    );
    world.state.main_token_supply.circulating_supply = 5_000_000_000;
    world.state.main_token_supply.total_supply += 5_000_000_000;

    let eval_guarded = |world: &World, committed_ms: Option<i64>, id: u64, action: &Action| {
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
            expected_chain_id: world.bound_main_token_chain_id(),
            committed_at_unix_ms: committed_ms,
            enforce_public_chain_guards: true,
        };
        evaluate_monetary(read, id, action, None)
    };
    let make_transfer = |chain_id: Option<&str>, valid_until_unix_ms: Option<i64>, to: &str| {
        Action::TransferMainToken {
            from_account_id: sender.to_string(),
            to_account_id: to.to_string(),
            amount: 1_000_000_000,
            nonce: 1,
            asset_id: Some("main_token".to_string()),
            memo: None,
            chain_id: chain_id.map(ToOwned::to_owned),
            network_id: Some("mainnet".to_string()),
            tx_version: Some(2),
            tx_type: Some("asset_transfer".to_string()),
            valid_until_unix_ms,
            max_fee: Some(1_000_000),
            fee_asset_id: Some("main_token".to_string()),
            application_payload_hash: None,
            client_request_id: None,
            priority_tip: None,
        }
    };

    // 1) Missing chain_id is rejected
    let (missing_chain_ev, missing_delta) = eval_guarded(
        &world,
        Some(1_700_000_000_000),
        1,
        &make_transfer(None, Some(1_700_000_005_000), recipient),
    )
    .unwrap();
    assert!(missing_delta.is_none());
    assert!(format!("{missing_chain_ev:?}").contains("chain_id is required"));

    // 2) Cross-chain mismatch is rejected
    let (wrong_chain_ev, wrong_delta) = eval_guarded(
        &world,
        Some(1_700_000_000_000),
        2,
        &make_transfer(Some("oasis7-testnet-1"), Some(1_700_000_005_000), recipient),
    )
    .unwrap();
    assert!(wrong_delta.is_none());
    assert!(format!("{wrong_chain_ev:?}").contains("chain_id mismatch"));

    // 3) Expired against deterministic committed block timestamp is rejected
    let (expired_ev, expired_delta) = eval_guarded(
        &world,
        Some(1_700_000_005_001),
        3,
        &make_transfer(Some("oasis7-mainnet-1"), Some(1_700_000_005_000), recipient),
    )
    .unwrap();
    assert!(expired_delta.is_none());
    assert!(format!("{expired_ev:?}").contains("expired at deterministic block time"));

    // 4) Reserved `mtctrl:` controller nonce namespace cannot be targeted by transfer
    let (reserved_ev, reserved_delta) = eval_guarded(
        &world,
        Some(1_700_000_005_000),
        4,
        &make_transfer(
            Some("oasis7-mainnet-1"),
            Some(1_700_000_005_000),
            "mtctrl:msig.genesis.v1",
        ),
    )
    .unwrap();
    assert!(reserved_delta.is_none());
    assert!(format!("{reserved_ev:?}").contains("reserved controller nonce prefix"));

    // 5) Matching chain_id and unexpired deterministic block timestamp succeeds
    let (ok_ev, ok_delta) = eval_guarded(
        &world,
        Some(1_700_000_005_000),
        5,
        &make_transfer(Some("oasis7-mainnet-1"), Some(1_700_000_005_000), recipient),
    )
    .unwrap();
    assert!(matches!(ok_ev, DomainEvent::MainTokenTransferred { .. }));
    assert!(ok_delta.is_some());

    // 6) Controller nonce domain separation & endogenous fee settlement conservation
    assert_eq!(
        world
            .state
            .record_main_token_controller_nonce("msig.ecosystem.v1", 1),
        Ok(1)
    );
    assert_eq!(
        world.main_token_controller_last_nonce("msig.ecosystem.v1"),
        Some(1)
    );
    assert!(
        world
            .state
            .record_main_token_controller_nonce("msig.ecosystem.v1", 1)
            .is_err()
    );
    assert_eq!(
        world.main_token_last_transfer_nonce("msig.ecosystem.v1"),
        None
    );

    let edits = MonetaryEdits::default();
    let account = |key: &str| world.state.main_token_balances.get(key);
    let treasury = |key: &str| world.state.main_token_treasury_balances.get(key).copied();
    let (fee_ev, fee_delta) = evaluate_endogenous_fee_settlement(
        MonetaryRead {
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
            expected_chain_id: world.bound_main_token_chain_id(),
            committed_at_unix_ms: Some(1_700_000_005_000),
            enforce_public_chain_guards: true,
        },
        MainTokenFeeKind::GasBaseFee,
        10_000_000,
    )
    .unwrap();
    let DomainEvent::MainTokenFeeSettled {
        amount,
        burn_amount,
        treasury_amount,
        ..
    } = fee_ev
    else {
        panic!("expected MainTokenFeeSettled");
    };
    assert_eq!(amount, 10_000_000);
    assert_eq!(burn_amount + treasury_amount, amount);
    let next_supply = fee_delta.supply.unwrap();
    assert_eq!(
        next_supply.circulating_supply,
        world.state.main_token_supply.circulating_supply - amount
    );
    assert_eq!(
        next_supply.total_supply,
        world.state.main_token_supply.total_supply - burn_amount
    );
}

#[test]
fn endogenous_epoch_issuance_rejects_future_epoch_and_is_idempotent_per_epoch() {
    let mut world = World::new();
    let mut cfg = production_hardened_main_token_config();
    cfg.inflation_policy.epochs_per_year = 10;
    world.set_main_token_config(cfg);

    // Before genesis initialization, endogenous hook is a clean no-op.
    assert!(
        world
            .apply_endogenous_main_token_epoch_issuance(0, 5_000)
            .unwrap()
            .is_none()
    );

    let mut allocations = core_tests::frozen_supply_genesis_sheet_fixture();
    allocations[4].recipient = "treasury:ecosystem_pool".to_string();
    allocations[4].cliff_epochs = 0;
    allocations[4].linear_unlock_epochs = 0;
    world.submit_action(Action::InitializeMainTokenGenesis { allocations });
    world.step().unwrap();
    assert!(
        world
            .main_token_genesis_bucket("ecosystem_governance_reserve")
            .is_some()
    );
    world.state.main_token_supply.circulating_supply = 1_000_000_000_000_000_000;
    world.state.time = world
        .governance_execution_policy()
        .epoch_length_ticks
        .max(1);
    let target_epoch = world.current_governance_epoch();
    assert_eq!(target_epoch, 1);

    // Future epoch (> current governance epoch) must be rejected.
    let future_err = world
        .apply_endogenous_main_token_epoch_issuance(target_epoch + 5, 3_000)
        .unwrap_err();
    assert!(
        format!("{future_err:?}").contains("cannot target future epoch"),
        "{future_err:?}"
    );

    // Current epoch succeeds once, then becomes idempotent (Ok(None)).
    let first = world
        .apply_endogenous_main_token_epoch_issuance(target_epoch, 3_000)
        .unwrap();
    assert!(first.is_some());
    let record = world
        .main_token_epoch_issuance_record(target_epoch)
        .expect("epoch issuance record committed");
    assert!(record.issued_amount > 0);
    assert_eq!(
        record.staking_reward_amount
            + record.node_service_reward_amount
            + record.ecosystem_pool_amount
            + record.security_reserve_amount,
        record.issued_amount
    );
    let duplicate = world
        .apply_endogenous_main_token_epoch_issuance(target_epoch, 3_000)
        .unwrap();
    assert!(duplicate.is_none());
}

#[test]
fn fee_paying_transfer_preserves_unrelated_treasuries_and_uses_governance_epoch_for_scheduled_fee_policy()
 {
    let sender = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
    let recipient = "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";
    let mut world = World::new();
    world.set_chain_id_for_tests("oasis7-mainnet-1");
    let mut base_cfg = production_hardened_main_token_config();
    base_cfg.tx_base_fee = Some(1_000_000);
    base_cfg.min_account_existential_deposit = Some(10_000_000);
    world.set_main_token_config(base_cfg.clone());
    world.state.main_token_treasury_balances.insert(
        MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
        777_000_000,
    );
    world.state.main_token_treasury_balances.insert(
        MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD.to_string(),
        333_000_000,
    );
    world.state.main_token_balances.insert(
        sender.to_string(),
        MainTokenAccountBalance {
            account_id: sender.to_string(),
            liquid_balance: 100_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        },
    );
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: 1_210_000_000,
        circulating_supply: 100_000_000,
        total_issued: 0,
        total_burned: 0,
    };

    // Schedule a higher tx_base_fee (5_000_000) for governance epoch 3.
    let mut future_cfg = base_cfg;
    future_cfg.tx_base_fee = Some(5_000_000);
    world.state.main_token_scheduled_policy_updates.insert(
        3,
        MainTokenScheduledPolicyUpdate {
            proposal_id: 99,
            effective_epoch: 3,
            next_config: future_cfg,
        },
    );

    // Advance world.state.time to tick 120 (epoch 1 when default epoch_length_ticks >= 100, still < epoch 3).
    let epoch_len = world
        .governance_execution_policy()
        .epoch_length_ticks
        .max(100);
    world.state.time = epoch_len;
    assert_eq!(world.current_governance_epoch(), 1);

    // A transfer offering max_fee = 1_000_000 must succeed at tick = epoch_len (epoch 1 < 3)
    // and must NOT erase unrelated ecosystem/staking treasury buckets.
    world.submit_action(Action::TransferMainToken {
        from_account_id: sender.to_string(),
        to_account_id: recipient.to_string(),
        amount: 20_000_000,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-mainnet-1".to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: Some(1_000_000),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    });
    world.step().expect("transfer at epoch 1");

    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        777_000_000
    );
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_STAKING_REWARD),
        333_000_000
    );
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        700_000
    );
    assert_eq!(world.main_token_supply().total_burned, 300_000);
    assert_eq!(world.main_token_liquid_balance(sender), 79_000_000);
    assert_eq!(world.main_token_liquid_balance(recipient), 20_000_000);
}

#[test]
fn hardened_cutover_enforces_real_fees_existential_deposit_pruning_and_snapshot_replay_parity() {
    let sender = "oc:pk:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    let dust_target = "oc:pk:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    let recipient = "oc:pk:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    let mut world = World::new();
    world.set_chain_id_for_tests("oasis7-mainnet-1");
    world.set_main_token_config(production_hardened_main_token_config());
    world.state.main_token_balances.insert(
        sender.to_string(),
        MainTokenAccountBalance {
            account_id: sender.to_string(),
            liquid_balance: 30_000_000,
            vested_balance: 0,
            restricted_starter_claim_balance: 0,
            restricted_fee_grant_balance: 0,
        },
    );
    world.state.main_token_supply = MainTokenSupplyState {
        total_supply: 30_000_000,
        circulating_supply: 30_000_000,
        total_issued: 0,
        total_burned: 0,
    };
    let baseline = world.snapshot();

    // 1) Dust account creation (1 atomic unit < 10_000_000) is rejected with 0 state tree growth.
    world.submit_action(Action::TransferMainToken {
        from_account_id: sender.to_string(),
        to_account_id: dust_target.to_string(),
        amount: 1,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-mainnet-1".to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: Some(1_000_000),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    });
    // 2) Under-fee transfer (max_fee < base_fee + priority_tip) is rejected.
    world.submit_action(Action::TransferMainToken {
        from_account_id: sender.to_string(),
        to_account_id: recipient.to_string(),
        amount: 15_000_000,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-mainnet-1".to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: Some(1_100_000),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: Some(250_000),
    });
    world.step().expect("reject dust and under-fee transfers");
    assert!(!world.state.main_token_balances.contains_key(dust_target));
    assert!(!world.state.main_token_balances.contains_key(recipient));
    assert_eq!(world.main_token_liquid_balance(sender), 30_000_000);

    // 3) Valid new-account transfer (15_000_000 >= 10_000_000) + priority_tip = 250_000:
    //    required_fee = 1_250_000, burned = 300_000 (30% of 1_000_000 base_fee), gas_fee_treasury = 950_000.
    world.submit_action(Action::TransferMainToken {
        from_account_id: sender.to_string(),
        to_account_id: recipient.to_string(),
        amount: 15_000_000,
        nonce: 1,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-mainnet-1".to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: Some(1_500_000),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: Some(250_000),
    });
    world
        .step()
        .expect("apply fee-bearing new-account transfer");
    assert_eq!(world.main_token_liquid_balance(sender), 13_750_000);
    assert_eq!(world.main_token_liquid_balance(recipient), 15_000_000);
    assert_eq!(world.main_token_supply().total_burned, 300_000);
    assert_eq!(world.main_token_supply().total_supply, 29_700_000);
    assert_eq!(world.main_token_supply().circulating_supply, 28_750_000);
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        950_000
    );

    // 4) Small transfer (1 atomic unit) into already-active recipient succeeds; then draining sender
    //    to exact 0 prunes sender from main_token_balances while preserving main_token_transfer_nonces.
    world.submit_action(Action::TransferMainToken {
        from_account_id: sender.to_string(),
        to_account_id: recipient.to_string(),
        amount: 1,
        nonce: 2,
        asset_id: Some("main_token".to_string()),
        memo: None,
        chain_id: Some("oasis7-mainnet-1".to_string()),
        network_id: Some("mainnet".to_string()),
        tx_version: Some(2),
        tx_type: Some("asset_transfer".to_string()),
        valid_until_unix_ms: None,
        max_fee: Some(1_000_000),
        fee_asset_id: Some("main_token".to_string()),
        application_payload_hash: None,
        client_request_id: None,
        priority_tip: None,
    });
    world.submit_action(Action::FundMainTokenTreasury {
        funding_id: "drain-sender-1".to_string(),
        funder_account_id: sender.to_string(),
        target_bucket_id: MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
        amount: 11_749_999,
        nonce: 3,
        memo: None,
        priority_tip: None,
        max_fee: Some(1_000_000),
    });
    world.step().expect("small top-up and exact-zero pruning");

    assert!(!world.state.main_token_balances.contains_key(sender));
    assert_eq!(world.main_token_last_transfer_nonce(sender), Some(3));
    assert_eq!(world.main_token_liquid_balance(recipient), 15_000_001);
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL),
        11_749_999
    );
    assert_eq!(
        world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        2_350_000
    );
    assert_eq!(world.main_token_supply().total_burned, 900_000);
    assert_eq!(
        world.main_token_supply().circulating_supply
            + world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL)
            + world.main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_GAS_FEE),
        world.main_token_supply().total_supply
    );

    // 5) Snapshot + Journal replay produces bit-identical state and state root hash.
    let replayed = World::from_snapshot(baseline, world.journal().clone()).expect("replay journal");
    assert_eq!(replayed.snapshot(), world.snapshot());
    assert_eq!(
        replayed.current_state_root_hash().unwrap(),
        world.current_state_root_hash().unwrap()
    );
}
