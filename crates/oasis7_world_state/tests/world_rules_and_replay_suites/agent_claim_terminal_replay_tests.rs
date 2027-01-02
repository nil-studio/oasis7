use crate::{AgentCell, MaterialLedgerId, WorldError, WorldState, agent_state::AgentState};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::main_token::{
    MAIN_TOKEN_TREASURY_BUCKET_ECOSYSTEM_POOL as ECOSYSTEM,
    MAIN_TOKEN_TREASURY_BUCKET_SLASH as SLASH, RestrictedStarterClaimGrantStatus,
    RestrictedStarterClaimRefundSink as Sink,
};
use oasis7_world_state::world::agent_claim_terminal_replay::*;
use oasis7_world_state::world::*;
use oasis7_world_state::{
    DomainEvent, MainTokenAccountBalance, MainTokenSupplyState, RestrictedStarterClaimGrantState,
};
use std::convert::Infallible;

const ACTOR: &str = "claim-owner";
const TARGET: &str = "stored-target-key";
const EMBEDDED: &str = "embedded-target-id";
const LEGACY_BUCKET: &str = "retained-claim-funding";

fn fixture() -> WorldState {
    let mut state = WorldState::default();
    state.agents.insert(
        ACTOR.into(),
        AgentCell::new(AgentState::new(ACTOR, GeoPos::new(0, 0, 0)), 2),
    );
    let row: AgentClaimState = serde_json::from_value(serde_json::json!({
        "target_agent_id": EMBEDDED,
        "claim_owner_id": ACTOR,
        "locked_bond_amount": 200,
        "claim_bond_locked_restricted_amount": 150,
        "claim_bond_locked_liquid_amount": 50,
        "forced_reclaim_penalty_bps": 2_000,
        "claim_bond_restricted_source_treasury_bucket_id": LEGACY_BUCKET
    }))
    .unwrap();
    state.agent_claims.insert(TARGET.into(), row.clone());
    state.agent_claims.insert(EMBEDDED.into(), row);
    state
        .agent_claim_acquisition_sequences
        .insert(TARGET.into(), 2);
    state.agent_claim_last_processed_epoch = 5;
    state.main_token_supply = MainTokenSupplyState {
        total_supply: 1_000,
        circulating_supply: 100,
        total_burned: 9,
        total_issued: 1_009,
    };
    state.main_token_balances.insert(
        ACTOR.into(),
        MainTokenAccountBalance {
            account_id: "retained-account-alias".into(),
            liquid_balance: 60,
            vested_balance: 7,
            restricted_starter_claim_balance: 8,
            restricted_fee_grant_balance: 9,
        },
    );
    state
        .main_token_treasury_balances
        .insert(ECOSYSTEM.into(), 30);
    state.main_token_treasury_balances.insert(SLASH.into(), 50);
    state
        .main_token_treasury_balances
        .insert(LEGACY_BUCKET.into(), 70);
    state.materials.insert("legacy-ore".into(), 3);
    state
}

fn read(state: &WorldState) -> ClaimTerminalRead<'_> {
    ClaimTerminalRead {
        claim: state.agent_claims.get(TARGET),
        account: state.main_token_balances.get(ACTOR),
        supply: &state.main_token_supply,
        grant: state.restricted_starter_claim_grants.get(ACTOR),
    }
}

fn reclaim(bucket: &str) -> DomainEvent {
    DomainEvent::AgentClaimReclaimed {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        reclaimed_at_epoch: 7,
        reason: "upkeep_delinquent".into(),
        upkeep_arrears_amount: 20,
        collected_upkeep_amount: 20,
        penalty_amount: 36,
        refunded_bond_amount: 144,
        refunded_bond_restricted_amount: 94,
        refunded_bond_liquid_amount: 50,
        refunded_bond_restricted_sink: Sink::SourceTreasuryBucket,
        refunded_bond_restricted_sink_bucket_id: bucket.into(),
    }
}

fn release(bucket: Option<&str>, restricted: u128, liquid: u128) -> DomainEvent {
    DomainEvent::AgentClaimReleased {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        released_at_epoch: 7,
        refunded_bond_amount: restricted.saturating_add(liquid),
        refunded_bond_restricted_amount: restricted,
        refunded_bond_liquid_amount: liquid,
        refunded_bond_restricted_sink: match bucket {
            Some(_) => Sink::SourceTreasuryBucket,
            None => Sink::BeneficiaryRestrictedBalance,
        },
        refunded_bond_restricted_sink_bucket_id: bucket.unwrap_or_default().into(),
    }
}

#[test]
fn reclaim_rolls_forward_each_unique_bucket_and_native_install_matches() {
    let base_state = fixture();
    for bucket in [ECOSYSTEM, SLASH, LEGACY_BUCKET, ""] {
        let mut state = base_state.clone();
        state
            .agent_claims
            .get_mut(TARGET)
            .unwrap()
            .claim_bond_restricted_source_treasury_bucket_id = Some(bucket.into());
        let event = reclaim(bucket);
        let replay = AgentClaimTerminalEvent::from_domain_event(&event).unwrap();
        assert_eq!(replay.publication(), (ACTOR, TARGET, 7));
        let mut reads = Vec::new();
        let plan = replay
            .prepare(read(&state), |key| {
                reads.push(key.to_owned());
                Ok::<_, Infallible>(
                    state
                        .main_token_treasury_balances
                        .get(key)
                        .copied()
                        .unwrap_or_default(),
                )
            })
            .unwrap();
        let (eco, slash) = (
            50 + u128::from(bucket == ECOSYSTEM) * 94,
            86 + u128::from(bucket == SLASH) * 94,
        );
        let extra = (bucket != ECOSYSTEM && bucket != SLASH).then(|| {
            (
                bucket,
                state
                    .main_token_treasury_balances
                    .get(bucket)
                    .copied()
                    .unwrap_or_default()
                    + 94,
            )
        });
        assert_eq!(
            plan.treasury,
            [Some((ECOSYSTEM, eco)), Some((SLASH, slash)), extra]
        );
        assert_eq!(
            reads,
            [Some(ECOSYSTEM), Some(SLASH), extra.map(|(key, _)| key)]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
        );
        let account = plan.account.as_ref().unwrap();
        assert_eq!(
            (
                account.account_id,
                account.liquid,
                account.vested,
                account.restricted
            ),
            ("retained-account-alias", 110, 7, 8)
        );
        assert_eq!(plan.supply.circulating_supply, 150);
        let expected_supply = plan.supply.clone();
        let expected_account = MainTokenAccountBalance {
            account_id: account.account_id.into(),
            liquid_balance: account.liquid,
            vested_balance: account.vested,
            restricted_starter_claim_balance: account.restricted,
            restricted_fee_grant_balance: account.fee_grant,
        };
        state.apply_domain_event(&event, 11).unwrap();
        assert!(!state.agent_claims.contains_key(TARGET));
        assert!(state.agent_claims.contains_key(EMBEDDED));
        assert_eq!(state.agent_claim_acquisition_sequences[TARGET], 2);
        assert_eq!(state.agent_claim_last_processed_epoch, 7);
        assert_eq!(state.agents[ACTOR].last_active, 11);
        assert_eq!(
            state.material_ledgers[&MaterialLedgerId::World],
            state.materials
        );
        assert_eq!(state.main_token_balances[ACTOR], expected_account);
        assert_eq!(state.main_token_supply, expected_supply);
        assert_eq!(state.main_token_treasury_balances[ECOSYSTEM], eco);
        assert_eq!(state.main_token_treasury_balances[SLASH], slash);
        if let Some((key, value)) = extra {
            assert_eq!(state.main_token_treasury_balances[key], value);
        }
    }
}

#[test]
fn release_consumes_actual_grant_only_when_bond_has_no_source() {
    let base_state = fixture();
    for status in [
        RestrictedStarterClaimGrantStatus::Issued,
        RestrictedStarterClaimGrantStatus::Expired,
        RestrictedStarterClaimGrantStatus::Revoked,
    ] {
        let mut state = base_state.clone();
        let grant = RestrictedStarterClaimGrantState {
            source_treasury_bucket_id: SLASH.into(),
            status,
            ..Default::default()
        };
        state
            .restricted_starter_claim_grants
            .insert(ACTOR.into(), grant);
        let source = read(&state);
        assert_eq!(
            claim_terminal_refund_source(source.claim.unwrap(), source.grant),
            (Sink::SourceTreasuryBucket, Some(LEGACY_BUCKET))
        );
        state
            .agent_claims
            .get_mut(TARGET)
            .unwrap()
            .claim_bond_restricted_source_treasury_bucket_id = None;
        let to_treasury = status != RestrictedStarterClaimGrantStatus::Issued;
        let event = release(to_treasury.then_some(SLASH), 150, 50);
        state.apply_domain_event(&event, 11).unwrap();
        let row = &state.main_token_balances[ACTOR];
        assert_eq!(
            row.restricted_starter_claim_balance,
            if to_treasury { 8 } else { 158 }
        );
        assert_eq!(row.liquid_balance, 110);
        assert_eq!(
            state.main_token_treasury_balances[SLASH],
            if to_treasury { 200 } else { 50 }
        );
        assert_eq!(
            state.main_token_supply.circulating_supply,
            if to_treasury { 150 } else { 300 }
        );
    }
}

#[test]
fn historical_zero_release_writes_zero_while_zero_reclaim_skips_refund() {
    let mut state = fixture();
    state.main_token_balances.remove(ACTOR);
    state.main_token_treasury_balances.remove(LEGACY_BUCKET);
    let claim = state.agent_claims.get_mut(TARGET).unwrap();
    claim.locked_bond_amount = 0;
    claim.claim_bond_locked_restricted_amount = 0;
    claim.claim_bond_locked_liquid_amount = 0;
    let mut released = state.clone();
    let event = release(Some(LEGACY_BUCKET), 0, 0);
    let replay = AgentClaimTerminalEvent::from_domain_event(&event).unwrap();
    let plan = replay
        .prepare(read(&released), |_| Ok::<_, Infallible>(0))
        .unwrap();
    assert_eq!(plan.treasury, [Some((LEGACY_BUCKET, 0)), None, None]);
    assert_eq!(plan.account.unwrap().account_id, ACTOR);
    released.apply_domain_event(&event, 11).unwrap();
    assert_eq!(released.main_token_balances[ACTOR].account_id, ACTOR);
    assert_eq!(
        released.main_token_treasury_balances.get(LEGACY_BUCKET),
        Some(&0)
    );
    let event = DomainEvent::AgentClaimReclaimed {
        claimer_agent_id: ACTOR.into(),
        target_agent_id: TARGET.into(),
        reclaimed_at_epoch: 7,
        reason: "idle_timeout".into(),
        upkeep_arrears_amount: 0,
        collected_upkeep_amount: 0,
        penalty_amount: 0,
        refunded_bond_amount: 0,
        refunded_bond_restricted_amount: 0,
        refunded_bond_liquid_amount: 0,
        refunded_bond_restricted_sink: Sink::SourceTreasuryBucket,
        refunded_bond_restricted_sink_bucket_id: LEGACY_BUCKET.into(),
    };
    let replay = AgentClaimTerminalEvent::from_domain_event(&event).unwrap();
    let plan = replay
        .prepare(read(&state), |_| -> Result<u128, Infallible> {
            panic!("zero reclaim does not read refund bucket")
        })
        .unwrap();
    assert_eq!(plan.treasury, [None; 3]);
    assert!(plan.account.is_none());
    state.apply_domain_event(&event, 11).unwrap();
    assert!(!state.main_token_balances.contains_key(ACTOR));
    assert!(
        !state
            .main_token_treasury_balances
            .contains_key(LEGACY_BUCKET)
    );
}

#[test]
fn late_source_error_and_native_overflow_publish_no_partial_refund() {
    let mut state = fixture();
    let event = reclaim(LEGACY_BUCKET);
    let replay = AgentClaimTerminalEvent::from_domain_event(&event).unwrap();
    let mut reads = Vec::new();
    let failed = replay.prepare(read(&state), |key| {
        reads.push(key.to_owned());
        if key == LEGACY_BUCKET {
            Err("cancelled")
        } else {
            Ok(state.main_token_treasury_balances[key])
        }
    });
    assert!(matches!(
        failed,
        Err(AgentClaimTerminalReplayError::Source("cancelled"))
    ));
    assert_eq!(reads, [ECOSYSTEM, SLASH, LEGACY_BUCKET]);
    state
        .main_token_treasury_balances
        .insert(LEGACY_BUCKET.into(), u128::MAX);
    state
        .main_token_balances
        .get_mut(ACTOR)
        .unwrap()
        .liquid_balance = u128::MAX;
    let before = state.clone();
    let expected = format!("main token treasury overflow: bucket={LEGACY_BUCKET} amount=94");
    let failed = replay.prepare(read(&state), |key| {
        Ok::<_, Infallible>(state.main_token_treasury_balances[key])
    });
    assert!(
        matches!(failed, Err(AgentClaimTerminalReplayError::Rule(reason)) if reason.to_string() == expected)
    );
    assert!(
        matches!(state.apply_domain_event(&event, 11), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == expected)
    );
    assert_eq!(state.agent_claims, before.agent_claims);
    assert_eq!(
        state.main_token_treasury_balances,
        before.main_token_treasury_balances
    );
    assert_eq!(state.main_token_balances, before.main_token_balances);
    assert_eq!(state.main_token_supply, before.main_token_supply);
    assert_eq!(state.material_ledgers, before.material_ledgers);
    assert_eq!(
        state.agent_claim_last_processed_epoch,
        before.agent_claim_last_processed_epoch
    );
    assert_eq!(
        state.agents[ACTOR].last_active,
        before.agents[ACTOR].last_active
    );
}

#[test]
fn corrupt_provenance_rejects_before_looking_up_any_treasury() {
    let mut state = fixture();
    let event = reclaim("wrong-reported-source");
    state
        .agent_claims
        .get_mut(TARGET)
        .unwrap()
        .claim_bond_locked_restricted_amount = u128::MAX;
    let replay = AgentClaimTerminalEvent::from_domain_event(&event).unwrap();
    let failed = replay.prepare(read(&state), |_| -> Result<u128, Infallible> {
        panic!("refund must be validated before treasury planning")
    });
    let expected = format!(
        "agent claim bond provenance overflow: restricted={} liquid=50",
        u128::MAX
    );
    assert!(
        matches!(failed, Err(AgentClaimTerminalReplayError::Rule(reason)) if reason.to_string() == expected)
    );
    assert!(
        matches!(state.apply_domain_event(&event, 11), Err(WorldError::ResourceBalanceInvalid { reason }) if reason == expected)
    );
}
