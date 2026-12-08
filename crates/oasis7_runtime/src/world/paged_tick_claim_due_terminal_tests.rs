use super::*;
use crate::MAIN_TOKEN_TREASURY_BUCKET_SLASH as SLASH;
use oasis7_world_state::main_token::RestrictedStarterClaimGrantStatus;

fn release_fixture() -> World {
    let mut world = fixture(50);
    world.state.agent_claims.remove(SECOND);
    let row = world.state.agent_claims.get_mut(FIRST).unwrap();
    set_bond(row, Some(ECOSYSTEM));
    row.release_ready_at_epoch = Some(10);
    world
        .state
        .agent_claim_acquisition_sequences
        .insert(FIRST.into(), 7);
    world
}

fn set_bond(row: &mut AgentClaimState, bucket: Option<&str>) {
    row.locked_bond_amount = 60;
    row.claim_bond_locked_restricted_amount = 40;
    row.claim_bond_locked_liquid_amount = 20;
    row.claim_bond_restricted_source_treasury_bucket_id = bucket.map(str::to_owned);
    row.forced_reclaim_penalty_bps = 2_000;
}

fn matching_history(events: &PaidClaimDueEvents, hot: &[crate::WorldEvent]) {
    let bodies = std::iter::once(events.first.value())
        .chain(events.followup.iter().map(|event| event.value()));
    assert_eq!(hot.len(), bodies.clone().count());
    for (event, body) in hot.iter().zip(bodies) {
        assert_eq!(event.body, WorldEventBody::Domain(body.clone()));
    }
}

#[test]
fn upkeep_then_release_applies_net_account_eco_alias_and_raw_tombstone_together() {
    let world = release_fixture();
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let actual = hot.process_agent_claim_epochs().unwrap();
            assert_eq!(actual.len(), 2);
            let events = frame
                .contribute_claim_due(FIRST, &[], MAX, |events, _| {
                    assert!(matches!(
                        events.first.value(),
                        DomainEvent::AgentClaimUpkeepSettled { .. }
                    ));
                    assert!(matches!(
                        events.followup.as_ref().unwrap().value(),
                        DomainEvent::AgentClaimReleased { .. }
                    ));
                    Ok(true)
                })
                .unwrap()
                .unwrap();
            matching_history(&events, &actual);
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.latest(FIRST, ctx)?.is_none());
                    assert_eq!(frame.claims.sequence(FIRST, ctx)?, 7);
                    assert_eq!(
                        frame.claims.last_epoch(ctx)?,
                        hot.state.agent_claim_last_processed_epoch
                    );
                    assert_eq!(frame.starter_claims.treasury(ECOSYSTEM, ctx)?, 170);
                    assert_eq!(
                        frame.starter_claims.account(OWNER, ctx)?.unwrap(),
                        &hot.state.main_token_balances[OWNER]
                    );
                    assert_eq!(
                        frame.starter_claims.supply(ctx)?,
                        &hot.state.main_token_supply
                    );
                    assert_eq!(
                        frame.agents.read(OWNER, ctx)?.unwrap().last_active(),
                        hot.state.agents[OWNER].last_active
                    );
                    let (compatibility, world) = frame.materials.projection(ctx)?.unwrap();
                    assert_eq!(compatibility, &hot.state.materials);
                    assert_eq!(
                        Some(world),
                        hot.state.material_ledgers.get(&MaterialLedgerId::World)
                    );
                    let mut stages = Vec::with_capacity(frame.claims.claim_stage_count());
                    frame.claims.append_claim_stages(&mut stages, ctx)?;
                    assert_eq!(stages, [(FIRST, None)]);
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn terminal_alias_deletes_the_recorded_outer_target_and_keeps_the_upkeep_embedded_row() {
    const ROSTER: &str = "a-roster-slot";
    const SOURCE: &str = "b-quoted-claim";
    const REPLAY: &str = "c-terminal-outer";
    const KEEP: &str = "d-upkeep-embedded";
    let mut world = release_fixture();
    world.state.agent_claims.clear();
    for (key, embedded) in [(ROSTER, SOURCE), (SOURCE, REPLAY), (REPLAY, KEEP)] {
        let mut row = claim(embedded);
        set_bond(&mut row, Some(ECOSYSTEM));
        if key == SOURCE {
            row.release_ready_at_epoch = Some(10);
        }
        world.state.agent_claims.insert(key.into(), row);
    }
    world
        .state
        .agent_claim_acquisition_sequences
        .insert(REPLAY.into(), 8);
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let actual = hot.process_agent_claim_epochs().unwrap();
            let events = frame
                .contribute_claim_due(SOURCE, &[], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(
                matches!(events.followup.as_ref().unwrap().value(), DomainEvent::AgentClaimReleased { target_agent_id, .. } if target_agent_id == REPLAY)
            );
            matching_history(&events, &actual);
            frame
                .contribute(|ctx| {
                    assert!(frame.claims.latest(REPLAY, ctx)?.is_none());
                    assert_eq!(frame.claims.sequence(REPLAY, ctx)?, 8);
                    assert_eq!(
                        frame.claims.latest(SOURCE, ctx)?.unwrap(),
                        &hot.state.agent_claims[SOURCE]
                    );
                    let (key, row) = frame.claims.accepted_raw(KEEP, ctx)?.unwrap();
                    assert_eq!(key, KEEP);
                    assert_eq!(row, &hot.state.agent_claims[KEEP]);
                    assert_eq!(row.upkeep_paid_through_epoch, 10);
                    assert_eq!(
                        frame.starter_claims.treasury(ECOSYSTEM, ctx)?,
                        hot.state.main_token_treasury_balances[ECOSYSTEM]
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn latest_expired_grant_refunds_to_an_arbitrary_bucket_or_cumulative_slash() {
    for bucket in [SLASH, "older-grant-reserve"] {
        let mut world = release_fixture();
        let row = world.state.agent_claims.get_mut(FIRST).unwrap();
        set_bond(row, None);
        row.upkeep_paid_through_epoch = 10;
        row.release_ready_at_epoch = None;
        row.forced_idle_reclaim_epochs = 5;
        let grant = RestrictedStarterClaimGrantState {
            beneficiary_account_id: OWNER.into(),
            source_treasury_bucket_id: bucket.into(),
            status: RestrictedStarterClaimGrantStatus::Issued,
            ..Default::default()
        };
        world
            .state
            .restricted_starter_claim_grants
            .insert(OWNER.into(), grant.clone());
        world
            .state
            .main_token_treasury_balances
            .insert(SLASH.into(), 4);
        world
            .state
            .main_token_treasury_balances
            .insert(bucket.into(), 4);
        let expired = RestrictedStarterClaimGrantState {
            status: RestrictedStarterClaimGrantStatus::Expired,
            ..grant
        };
        let mut hot = world.clone();
        hot.state
            .restricted_starter_claim_grants
            .insert(OWNER.into(), expired.clone());
        with_frame(
            world,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let actual = hot.process_agent_claim_epochs().unwrap();
                let stages = [(OWNER, Some(&expired))];
                let events = frame
                    .contribute_claim_due(FIRST, &stages, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert!(
                    matches!(events.first.value(), DomainEvent::AgentClaimReclaimed { refunded_bond_restricted_sink_bucket_id, .. } if refunded_bond_restricted_sink_bucket_id == bucket)
                );
                matching_history(&events, &actual);
                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame.starter_claims.treasury(SLASH, ctx)?,
                            hot.state.main_token_treasury_balances[SLASH]
                        );
                        assert_eq!(
                            frame.starter_claims.treasury(bucket, ctx)?,
                            hot.state.main_token_treasury_balances[bucket]
                        );
                        assert_eq!(
                            frame.starter_claims.treasury(bucket, ctx)?,
                            if bucket == SLASH { 44 } else { 32 }
                        );
                        assert_eq!(
                            frame.starter_claims.account(OWNER, ctx)?.unwrap(),
                            &hot.state.main_token_balances[OWNER]
                        );
                        assert!(frame.claims.latest(FIRST, ctx)?.is_none());
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}

#[test]
fn zero_bond_still_creates_release_account_and_writes_present_arbitrary_zero() {
    const BUCKET: &str = "zero-provenance-bucket";
    let mut world = release_fixture();
    world.state.main_token_balances.remove(OWNER);
    let row = world.state.agent_claims.get_mut(FIRST).unwrap();
    row.upkeep_paid_through_epoch = 10;
    row.locked_bond_amount = 0;
    row.claim_bond_locked_restricted_amount = 0;
    row.claim_bond_locked_liquid_amount = 0;
    row.claim_bond_restricted_source_treasury_bucket_id = Some(BUCKET.into());
    let mut hot = world.clone();
    with_frame(
        world,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let actual = hot.process_agent_claim_epochs().unwrap();
            let events = frame
                .contribute_claim_due(FIRST, &[], MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            matching_history(&events, &actual);
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame
                            .starter_claims
                            .accepted_terminal_treasury(BUCKET, ctx)?,
                        Some(0)
                    );
                    assert_eq!(
                        frame.starter_claims.account(OWNER, ctx)?.unwrap(),
                        &hot.state.main_token_balances[OWNER]
                    );
                    assert_eq!(
                        frame.starter_claims.treasury(BUCKET, ctx)?,
                        hot.state.main_token_treasury_balances[BUCKET]
                    );
                    assert!(frame.claims.latest(FIRST, ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
        },
    );
}

#[test]
fn refusing_final_upkeep_and_terminal_gate_leaks_no_effects() {
    for cancel in [false, true] {
        let stopped = Cell::new(false);
        with_frame(
            release_fixture(),
            || stopped.get(),
            |frame, memory| {
                let before = memory.used();
                let result = frame.contribute_claim_due(FIRST, &[], MAX, |events, _| {
                    assert!(events.followup.is_some());
                    stopped.set(cancel);
                    Ok(cancel)
                });
                if cancel {
                    assert!(result.is_err());
                } else {
                    assert!(result.unwrap().is_none());
                }
                assert_eq!(memory.used(), before);
                stopped.set(false);
                frame
                    .contribute(|ctx| {
                        assert!(frame.claims.latest(FIRST, ctx)?.is_some());
                        assert!(frame.claims.accepted_raw(FIRST, ctx)?.is_none());
                        assert_eq!(frame.claims.sequence(FIRST, ctx)?, 7);
                        assert_eq!(frame.claims.last_epoch(ctx)?, 9);
                        assert!(frame.starter_claims.accepted_account(OWNER, ctx)?.is_none());
                        assert_eq!(
                            frame
                                .starter_claims
                                .accepted_terminal_treasury(ECOSYSTEM, ctx)?,
                            None
                        );
                        assert_eq!(frame.agents.read(OWNER, ctx)?.unwrap().last_active(), 7);
                        assert!(frame.materials.projection(ctx)?.is_none());
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}
