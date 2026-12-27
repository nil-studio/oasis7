use super::super::super::super::claim_acquisition::tests::fixture;
use super::industry_fifo::compare;
use super::*;
use crate::world::claim_acquisition_admission::LIVEOPS;
use crate::{
    GovernanceMainTokenControllerRegistry, GovernanceThresholdSignerPolicy,
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL,
};
use std::collections::{BTreeMap, BTreeSet};
fn configure_restricted_grant_registry(
    world: &mut World,
    policy_account_ids: &[&str],
    admin_account_ids: &[&str],
) {
    let mut controller_signer_policies = BTreeMap::from([(
        "msig.genesis.v1".to_string(),
        GovernanceThresholdSignerPolicy {
            threshold: 1,
            allowed_public_keys: BTreeSet::from([
                "6249e5a58278dbc4e629a16b5d33f6b84c39e3ceeb10e963bb9ef64ea4daac30".to_string(),
            ]),
        },
    )]);
    let mut all_policy_account_ids = policy_account_ids
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect::<BTreeSet<_>>();
    for account_id in admin_account_ids {
        let account_id = account_id.trim();
        if !account_id.is_empty() {
            all_policy_account_ids.insert(account_id.to_string());
        }
    }
    for (index, account_id) in all_policy_account_ids.into_iter().enumerate() {
        controller_signer_policies.insert(
            account_id,
            GovernanceThresholdSignerPolicy {
                threshold: 1,
                allowed_public_keys: BTreeSet::from([format!("{:064x}", index + 3)]),
            },
        );
    }
    world
        .set_governance_main_token_controller_registry(GovernanceMainTokenControllerRegistry {
            genesis_controller_account_id: "msig.genesis.v1".to_string(),
            treasury_bucket_controller_slots: BTreeMap::from([(
                MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL.to_string(),
                policy_account_ids
                    .first()
                    .copied()
                    .unwrap_or("msig.ecosystem_governance.v1")
                    .to_string(),
            )]),
            restricted_starter_claim_admin_account_ids: admin_account_ids
                .iter()
                .map(|value| (*value).to_string())
                .collect(),
            controller_signer_policies,
        })
        .expect("set restricted grant admin registry");
}
fn admin(enable: bool) -> Action {
    Action::UpdateRestrictedStarterClaimAdminRegistry {
        controller_account_id: "liveops".into(),
        next_admin_account_ids: if enable {
            vec![" liveops ".into(), "liveops".into()]
        } else {
            vec![]
        },
    }
}
const OC: u128 = 1_000_000_000;
fn topup() -> Action {
    Action::TopUpRestrictedStarterClaimLiveopsPool {
        controller_account_id: "liveops".into(),
        top_up_id: " pool-1 ".into(),
        amount: 800 * OC,
    }
}
fn issue(amount: u128) -> Action {
    Action::IssueRestrictedStarterClaimGrant {
        issuer_account_id: "liveops".into(),
        beneficiary_account_id: " owner ".into(),
        amount,
        issuance_reason: " test ".into(),
        expires_at_epoch: 10,
    }
}
fn revoke() -> Action {
    Action::RevokeRestrictedStarterClaimGrant {
        issuer_account_id: "liveops".into(),
        beneficiary_account_id: "owner".into(),
        revoke_reason: " end ".into(),
    }
}
fn ready() -> World {
    let mut w = fixture(0, 0);
    configure_restricted_grant_registry(&mut w, &["liveops"], &[]);
    w.state.main_token_supply.total_supply = 2000 * OC;
    w.set_main_token_treasury_balance(MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL, 2000 * OC)
        .unwrap();
    w
}
#[test]
fn controller_topup_replay_revoke_and_reissue_follow_fifo() {
    let mut w = ready();
    for action in [
        issue(1),
        admin(true),
        topup(),
        topup(),
        issue(400 * OC),
        issue(200 * OC),
        revoke(),
        issue(250 * OC),
        admin(false),
    ] {
        w.submit_action(action);
    }
    let last = w.submit_action(revoke());
    compare(w, last, |prefix, events| {
        let s = &prefix.state;
        assert_eq!(
            s.main_token_treasury_balances[MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL],
            1200 * OC
        );
        assert_eq!(s.main_token_treasury_balances[LIVEOPS], 550 * OC);
        assert_eq!(
            s.main_token_balances["owner"].restricted_starter_claim_balance,
            250 * OC
        );
        assert_eq!(
            s.restricted_starter_claim_grants["owner"].issued_amount,
            250 * OC
        );
        assert_eq!(
            s.restricted_starter_claim_liveops_pool_top_up_records.len(),
            1
        );
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            4
        );
    });
}
#[test]
fn newly_issued_grant_funds_slot_one_and_locked_bond_prevents_reissue() {
    let mut w = ready();
    for action in [
        admin(true),
        topup(),
        issue(700 * OC),
        Action::ClaimAgent {
            claimer_agent_id: "owner".into(),
            target_agent_id: "target".into(),
        },
        revoke(),
    ] {
        w.submit_action(action);
    }
    let last = w.submit_action(issue(50 * OC));
    compare(w, last, |prefix, events| {
        assert!(prefix.agent_claim("target").is_some());
        assert_eq!(
            prefix.state.restricted_starter_claim_grants["owner"].issued_amount,
            700 * OC
        );
        assert!(matches!(
            events.last().unwrap().body,
            WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
        ));
    });
}

#[test]
fn grant_expiry_flows_into_the_claim_epoch_and_consensus() {
    let mut world = ready();
    for action in [admin(true), topup(), issue(400 * OC)] {
        world.submit_action(action);
    }
    world.step_with_modules(&mut NoModule).unwrap();
    assert_eq!(
        world.state.restricted_starter_claim_grants["owner"].issued_amount,
        400 * OC
    );
    world.state.time = world.governance_execution_policy.epoch_length_ticks.max(1) * 10 - 1;
    super::tails::compare(world, |hot, events| {
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    e.body,
                    WorldEventBody::Domain(DomainEvent::RestrictedStarterClaimGrantExpired { .. })
                ))
                .count(),
            1
        );
        assert_eq!(
            hot.state.main_token_balances["owner"].restricted_starter_claim_balance,
            0
        );
        assert_eq!(hot.state.agent_claim_last_processed_epoch, 10);
    });
}
