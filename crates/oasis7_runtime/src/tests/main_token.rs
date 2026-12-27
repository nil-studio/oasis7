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
    let request = world.submit_action(Action::ClaimAgent {
        claimer_agent_id: "claimer".into(),
        target_agent_id: "target".into(),
    });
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

    w.submit_action(Action::ClaimStarterOc {
        agent_id: "c".into(),
        player_id: "p1".into(),
        public_key: Some("k1".into()),
    });
    w.step()
        .expect("claim starter from the initialized treasury");
    assert_eq!(w.main_token_liquid_balance("c"), STARTER);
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
    assert!(STARTER < crate::agent_claims::AGENT_CLAIM_BASE_UPKEEP_PER_EPOCH);
    let rejected_claim = w.submit_action(Action::ClaimAgent {
        claimer_agent_id: "c".into(),
        target_agent_id: "t".into(),
    });
    w.step().expect("reject the unaffordable claim");
    assert!(w.agent_claim("t").is_none());
    assert_eq!(w.main_token_liquid_balance("c"), STARTER);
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
    for allocation in allocations
        .iter()
        .filter(|a| a.recipient != "treasury:ecosystem_pool")
    {
        let expected = FROZEN_MAIN_TOKEN_INITIAL_SUPPLY * u128::from(allocation.ratio_bps) / 10_000;
        w.submit_action(Action::ClaimMainTokenVesting {
            bucket_id: allocation.bucket_id.clone(),
            beneficiary: allocation.recipient.clone(),
            nonce: 1,
        });
        w.step()
            .expect("release fixture allocation into circulation");
        assert_eq!(w.main_token_liquid_balance(&allocation.recipient), expected);
        assert_eq!(
            w.main_token_genesis_bucket(&allocation.bucket_id)
                .expect("genesis bucket")
                .claimed_amount,
            expected
        );
    }
    let circulation = FROZEN_MAIN_TOKEN_INITIAL_SUPPLY - ECOSYSTEM + STARTER;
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
    for e in 1..=13 {
        let before = buckets.map(|bucket| w.main_token_treasury_balance(bucket));
        w.submit_action(Action::ApplyMainTokenEpochIssuance {
            epoch_index: e,
            actual_stake_ratio_bps: 0,
        });
        w.step().expect("apply epoch issuance");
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
        assert_eq!(s.total_burned, 0);
        assert_eq!(s.total_supply, FROZEN_MAIN_TOKEN_INITIAL_SUPPLY + issued);
        assert_eq!(s.circulating_supply, circulation);
    }
    assert!(w.main_token_supply().total_supply > u128::from(u64::MAX));
}
