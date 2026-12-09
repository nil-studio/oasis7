use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{DomainEvent, RejectReason, WorldEventBody, agent_cell::AgentCell, world::World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::agent_state::AgentState;
use std::cell::Cell;

const ALICE: &str = "alice";
const BOB: &str = "bob";
const CAROL: &str = "carol";
const MAX: usize = 1 << 20;
const AWARD: u64 = STARTER_OC_CLAIM_AMOUNT;

fn claim(agent: &str, player: &str, key: Option<&str>) -> Action {
    Action::ClaimStarterOc {
        agent_id: agent.into(),
        player_id: player.into(),
        public_key: key.map(str::to_owned),
    }
}

fn fixture(treasury: bool) -> World {
    let mut world = World::new();
    for id in [ALICE, BOB, CAROL] {
        world.state.agents.insert(
            id.into(),
            AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0),
        );
    }
    world.state.main_token_supply = MainTokenSupplyState::default();
    world.state.main_token_treasury_balances.clear();
    if treasury {
        world.state.main_token_supply = MainTokenSupplyState {
            total_supply: AWARD * 8,
            total_issued: AWARD * 8,
            circulating_supply: AWARD,
            total_burned: 0,
        };
        world
            .state
            .main_token_treasury_balances
            .insert(ECOSYSTEM.into(), AWARD * 2);
    }
    world.state.main_token_balances.insert(
        ALICE.into(),
        MainTokenAccountBalance {
            account_id: ALICE.into(),
            liquid_balance: 0,
            vested_balance: if treasury { 5 } else { 0 },
            restricted_starter_claim_balance: if treasury { 3 } else { 0 },
        },
    );
    world.state.materials.insert("legacy-ore".into(), 3);
    world
}

#[test]
fn paid_starter_uses_latest_treasury_supply_account_and_player_key_rows() {
    let mut source = fixture(true);
    source.chain_resource_manifest.world_id = "starter-world".into();
    source.chain_resource_manifest.chain_id = "starter-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    for action in [
        claim(" ", "", None),
        claim("unknown", "", None),
        claim(" alice ", " player-a ", Some(" key-a ")),
        claim(ALICE, "another", None),
        claim(BOB, "player-a", None),
        claim(BOB, "player-b", Some("key-a")),
        claim(BOB, "player-b", Some("  ")),
        claim(CAROL, "player-c", None),
    ] {
        source.submit_action(action);
    }
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            for index in 0..8 {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let bought = frame
                    .contribute_starter_claim(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(bought.value().clone()));
                match (index, bought.value()) {
                    (
                        2 | 6,
                        DomainEvent::StarterOcClaimed {
                            source_treasury_bucket_id: Some(bucket),
                            amount,
                            ..
                        },
                    ) => {
                        assert_eq!(bucket, ECOSYSTEM);
                        assert_eq!(*amount, AWARD);
                        hot.state.apply_domain_event(bought.value(), now).unwrap();
                    }
                    (
                        1,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::AgentNotFound { agent_id },
                            ..
                        },
                    ) => assert_eq!(agent_id, "unknown"),
                    (
                        _,
                        DomainEvent::ActionRejected {
                            reason: RejectReason::RuleDenied { notes },
                            ..
                        },
                    ) => {
                        let expected = match index {
                            0 => "agent_id cannot be empty",
                            3 => "already has liquid OC",
                            4 => "player already claimed",
                            5 => "public key already claimed",
                            7 => "ecosystem pool has insufficient OC",
                            _ => panic!("unexpected ordinary refusal"),
                        };
                        assert!(notes[0].contains(expected));
                    }
                    _ => panic!("unexpected starter outcome at {index}"),
                }
            }
            frame
                .contribute(|ctx| {
                    for id in [ALICE, BOB] {
                        let (key, row) = frame.starter_claims.accepted_raw(id, ctx)?.unwrap();
                        assert_eq!(key, id);
                        assert_eq!(row, &hot.state.starter_oc_claims[id]);
                        assert_eq!(
                            frame.starter_claims.account(id, ctx)?.unwrap(),
                            &hot.state.main_token_balances[id]
                        );
                        assert_eq!(frame.agents.read(id, ctx)?.unwrap().last_active(), now);
                    }
                    assert_eq!(
                        frame
                            .starter_claims
                            .account(ALICE, ctx)?
                            .unwrap()
                            .vested_balance,
                        5
                    );
                    assert_eq!(
                        frame
                            .starter_claims
                            .account(ALICE, ctx)?
                            .unwrap()
                            .restricted_starter_claim_balance,
                        3
                    );
                    assert_eq!(frame.starter_claims.treasury(ECOSYSTEM, ctx)?, 0);
                    assert_eq!(
                        frame.starter_claims.supply(ctx)?,
                        &hot.state.main_token_supply
                    );
                    let (compatibility, world) = frame
                        .materials
                        .projection(ctx)?
                        .expect("normalized accepted World");
                    assert_eq!(compatibility, &hot.state.materials);
                    assert_eq!(
                        Some(world),
                        hot.state.material_ledgers.get(&MaterialLedgerId::World)
                    );
                    assert_eq!(
                        frame
                            .materials
                            .raw_balance(&MaterialLedgerId::World, "legacy-ore", ctx)?,
                        3
                    );
                    assert!(frame.starter_claims.accepted_raw(CAROL, ctx)?.is_none());
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                &*frame.prefix_state_root(8 << 20).unwrap(),
                &hot.current_state_root_hash().unwrap()
            );
        },
    );
}

#[test]
fn zero_supply_mints_once_and_corrupt_accounts_keep_exact_native_replay_failure() {
    for fault in [
        None,
        Some("account key mismatch"),
        Some("circulating overflow"),
    ] {
        let overflows = fault == Some("circulating overflow");
        let mut source = fixture(overflows);
        if fault.is_some() {
            source
                .state
                .main_token_balances
                .get_mut(ALICE)
                .unwrap()
                .account_id = "wrong-key".into();
        }
        if overflows {
            source.state.main_token_supply.total_supply = u64::MAX;
            source.state.main_token_supply.circulating_supply = u64::MAX;
        }
        source.submit_action(claim(ALICE, "player", None));
        source.submit_action(claim(BOB, "other-player", None));
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let now = frame.clock.time();
                hot.state.time = now;
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let WorldEventBody::Domain(expected) =
                    hot.action_to_event(&front.original).unwrap()
                else {
                    panic!("expected domain event");
                };
                let result = frame.contribute_starter_claim(&front, MAX, |_, _| {
                    assert!(fault.is_none(), "malformed replay reached acceptance");
                    Ok(true)
                });
                if let Some(failure) = fault {
                    let error = hot.state.apply_domain_event(&expected, now).unwrap_err();
                    let WorldError::ResourceBalanceInvalid { reason } = error else {
                        panic!("unexpected native error");
                    };
                    assert!(reason.contains(failure));
                    let paid = result.err().expect("malformed replay");
                    assert!(format!("{paid:?}").contains(&reason));
                    assert!(frame.starter_claims.rows.is_empty());
                    return;
                }
                let event = result.unwrap().unwrap();
                assert_eq!(event.value(), &expected);
                assert!(matches!(
                    &expected,
                    DomainEvent::StarterOcClaimed {
                        source_treasury_bucket_id: None,
                        ..
                    }
                ));
                hot.state.apply_domain_event(&expected, now).unwrap();
                let second = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let event = frame
                    .contribute_starter_claim(&second, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    hot.action_to_event(&second.original).unwrap(),
                    WorldEventBody::Domain(event.value().clone()),
                );
                assert!(matches!(event.value(), DomainEvent::ActionRejected { .. }));
                frame
                    .contribute(|ctx| {
                        let supply = frame.starter_claims.supply(ctx)?;
                        assert_eq!(supply, &hot.state.main_token_supply);
                        assert_eq!(
                            (
                                supply.total_supply,
                                supply.total_issued,
                                supply.circulating_supply
                            ),
                            (AWARD, AWARD, AWARD)
                        );
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}

#[test]
fn one_short_or_late_refusal_or_cancel_keeps_all_starter_writes_detached() {
    let exercise = |available: Option<usize>, cancel: bool| {
        let mut source = fixture(true);
        source.submit_action(claim(ALICE, "player", Some("public")));
        let cancelled = Cell::new(false);
        with_frame(
            source,
            || cancelled.get(),
            |frame, memory| {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let _filler = available.map(|available| {
                    memory
                        .reserve(POOL_SIZE - memory.used() - available, MemoryClass::Ordinary)
                        .unwrap()
                });
                let before = memory.used();
                let mut at_gate = 0;
                let result = frame.contribute_starter_claim(&front, MAX, |event, ctx| {
                    assert!(matches!(
                        event.value(),
                        DomainEvent::StarterOcClaimed { .. }
                    ));
                    at_gate = ctx.memory_budget().used() - before;
                    cancelled.set(cancel);
                    Ok(cancel)
                });
                assert_eq!(memory.used(), before);
                assert!(frame.starter_claims.rows.is_empty());
                assert!(frame.starter_claims.supply.is_none());
                assert!(frame.starter_claims.ecosystem_treasury.is_none());
                (result.is_ok(), at_gate)
            },
        )
    };
    let (ok, paid) = exercise(None, false);
    assert!(ok && paid > 0);
    assert_eq!(exercise(Some(paid - 1), false), (false, 0));
    assert_eq!(exercise(None, true), (false, paid));
}

#[test]
fn collect_data_binding_uses_retained_and_newly_accepted_claim_owners() {
    let mut source = fixture(true);
    for id in [ALICE, CAROL] {
        source.state.starter_oc_claims.insert(id.into(), StarterOcClaimState {
            agent_id: id.into(),
            player_id: "old-player".into(),
            public_key: Some("old-key".into()),
            amount: AWARD,
            claimed_at: 0,
            source_treasury_bucket_id: None,
        });
    }
    source.submit_action(claim(BOB, "new-player", Some("new-key")));
    with_frame(source, || false, |frame, _| {
        frame.contribute(|ctx| {
            assert_eq!(frame.starter_claims.collect_data_binding("old-player", "old-key", ALICE, ctx)?, (2, false));
            assert_eq!(frame.starter_claims.collect_data_binding("new-player", "new-key", BOB, ctx)?, (0, false));
            Ok(())
        }).unwrap();
        let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
        let event = frame.contribute_starter_claim(&front, MAX, |_, _| Ok(true)).unwrap().unwrap();
        assert!(matches!(event.value(), DomainEvent::StarterOcClaimed { .. }));
        frame.contribute(|ctx| {
            assert_eq!(frame.starter_claims.collect_data_binding("new-player", "new-key", BOB, ctx)?, (1, true));
            assert_eq!(frame.starter_claims.collect_data_binding("new-player", "new-key", ALICE, ctx)?, (1, false));
            assert_eq!(frame.starter_claims.collect_data_binding("old-player", "new-key", ALICE, ctx)?, (0, false));
            Ok(())
        }).unwrap();
    });
}
