use super::super::build_factory::tests::{POOL_SIZE, with_frame};
use super::*;
use crate::{DomainEvent, RejectReason, WorldEventBody, agent_cell::AgentCell, world::World};
use oasis7_agent_api::world_action::GeoPos;
use oasis7_world_state::agent_state::AgentState;
use std::cell::Cell;

const ALICE: &str = "alice";
const BOB: &str = "bob";
const CAROL: &str = "carol";
const ALICE_PK: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const ALICE_ACCT: &str = "oc:pk:1111111111111111111111111111111111111111111111111111111111111111";
const BOB_PK: &str = "2222222222222222222222222222222222222222222222222222222222222222";
const BOB_ACCT: &str = "oc:pk:2222222222222222222222222222222222222222222222222222222222222222";
const CAROL_PK: &str = "3333333333333333333333333333333333333333333333333333333333333333";
const OLD_PK: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const NEW_PK: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const MAX: usize = 1 << 20;
const AWARD: u128 = STARTER_OC_CLAIM_AMOUNT;

fn claim(agent: &str, player: &str, key: Option<&str>) -> Action {
    Action::ClaimStarterOc {
        agent_id: agent.into(),
        player_id: player.into(),
        public_key: key.map(str::to_owned),
        sybil_attestation: None,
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
        ALICE_ACCT.into(),
        MainTokenAccountBalance {
            account_id: ALICE_ACCT.into(),
            liquid_balance: 0,
            vested_balance: if treasury { 5 } else { 0 },
            restricted_starter_claim_balance: if treasury { 3 } else { 0 },
            restricted_fee_grant_balance: 0,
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
    let alice_padded = format!(" {ALICE_PK} ");
    let bob_padded = format!("  {BOB_PK}  ");
    for action in [
        claim(" ", "", None),
        claim("unknown", "", None),
        claim(" alice ", " player-a ", Some(alice_padded.as_str())),
        claim(ALICE, "another", Some(ALICE_PK)),
        claim(BOB, "player-a", Some(BOB_PK)),
        claim(BOB, "player-b", Some(ALICE_PK)),
        claim(BOB, "player-b", Some(bob_padded.as_str())),
        claim(CAROL, "player-c", Some(CAROL_PK)),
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
                        assert_eq!(u128::try_from(*amount).unwrap(), AWARD);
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
                            3 | 5 => "already has liquid OC",
                            4 => "player already claimed",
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
                    for (id, acct) in [(ALICE, ALICE_ACCT), (BOB, BOB_ACCT)] {
                        let (key, row) = frame.starter_claims.accepted_raw(id, ctx)?.unwrap();
                        assert_eq!(key, id);
                        assert_eq!(row, &hot.state.starter_oc_claims[id]);
                        assert_eq!(
                            frame.starter_claims.account(acct, ctx)?.unwrap(),
                            &hot.state.main_token_balances[acct]
                        );
                        assert_eq!(frame.agents.read(id, ctx)?.unwrap().last_active(), now);
                    }
                    assert_eq!(
                        frame
                            .starter_claims
                            .account(ALICE_ACCT, ctx)?
                            .unwrap()
                            .vested_balance,
                        5
                    );
                    assert_eq!(
                        frame
                            .starter_claims
                            .account(ALICE_ACCT, ctx)?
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
fn selected_starter_claim_publishes_native_results_and_its_token_state() {
    use super::super::rule_frame::TickRulePrefix;
    use crate::CausedBy;
    use crate::world::capability_authorization_command_stage::RawCommandWorker;
    use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
    use std::{path::Path, sync::atomic::AtomicBool};

    let mut source = fixture(true);
    source.chain_resource_manifest.world_id = "starter-dispatch-world".into();
    source.chain_resource_manifest.chain_id = "starter-dispatch-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("a".repeat(64));
    source.submit_action(claim(ALICE, "first-player", Some(ALICE_PK)));
    source.submit_action(claim(ALICE, "another-player", Some(BOB_PK)));
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-starter-claim-rule")),
                limits: WorkerLimitsV1 {
                    address_space_bytes: MAX as u64,
                    max_request_bytes: MAX as u64,
                    max_output_bytes: MAX as u64,
                    wall_time_ms: 1000,
                },
                cancelled: &cancelled,
                maximum_owned: MAX,
            };
            let no_reducer = |_: &str, _: &mut ControlPageContext<'_, _>| Ok(None);
            let prefix = || TickRulePrefix {
                treasury: &treasury,
                read_reducer_state: &no_reducer,
            };
            for first in [true, false] {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(&front, prefix(), &mut worker, &[], MAX)
                    .unwrap_or_else(|_| panic!("native starter Claim Rule admission"));
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let expected = hot.action_to_event(selected).unwrap();
                assert_eq!(
                    matches!(
                        &expected,
                        WorldEventBody::Domain(DomainEvent::StarterOcClaimed { .. })
                    ),
                    first
                );
                hot.preflight_domain_event(&expected).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let id = hot
                    .append_event(expected, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let mut published = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(published.result().id, id);
                assert_eq!(published.result().index + 1, hot.journal.events.len());
                assert!(pending.is_none());
                let stage = frame.commands.stage.as_ref().unwrap();
                assert_eq!(stage.private_event_count(), hot.journal.events.len());
                for (index, expected) in hot.journal.events.iter().enumerate() {
                    let actual = stage
                        .clone_private_tick_event(frame.control, index, MAX)
                        .unwrap();
                    assert_eq!(actual.value(), expected);
                }
                assert_eq!(
                    frame
                        .run_settled_pre_post_events(
                            &front,
                            &mut published,
                            prefix(),
                            &mut worker,
                            MAX
                        )
                        .unwrap_or_else(|_| panic!("native starter Claim PostEvent")),
                    0
                );
                assert_eq!(
                    frame
                        .run_settled_post_action(&front, published, prefix(), &mut worker, MAX)
                        .unwrap_or_else(|_| panic!("native starter Claim PostAction")),
                    0
                );
            }
            frame
                .contribute(|ctx| {
                    let actor = frame.agents.read(ALICE, ctx)?.unwrap();
                    let expected = &hot.state.agents[ALICE].mailbox;
                    assert_eq!(actor.mailbox().len(ctx)?, expected.len());
                    for (index, event) in expected.iter().enumerate() {
                        assert_eq!(actor.mailbox().get(index, ctx)?, Some(event));
                    }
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
                .get_mut(ALICE_ACCT)
                .unwrap()
                .account_id = "wrong-key".into();
        }
        if overflows {
            source.state.main_token_supply.total_supply = u128::MAX;
            source.state.main_token_supply.circulating_supply = u128::MAX;
        }
        source.submit_action(claim(ALICE, "player", Some(ALICE_PK)));
        source.submit_action(claim(BOB, "other-player", Some(BOB_PK)));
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
        source.submit_action(claim(ALICE, "player", Some(ALICE_PK)));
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
        source.state.starter_oc_claims.insert(
            id.into(),
            StarterOcClaimState {
                agent_id: id.into(),
                player_id: "old-player".into(),
                public_key: Some(OLD_PK.into()),
                amount: AWARD,
                claimed_at: 0,
                source_treasury_bucket_id: None,
            },
        );
    }
    source.submit_action(claim(BOB, "new-player", Some(NEW_PK)));
    with_frame(
        source,
        || false,
        |frame, _| {
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.starter_claims.collect_data_binding(
                            "old-player",
                            OLD_PK,
                            ALICE,
                            ctx
                        )?,
                        (2, false)
                    );
                    assert_eq!(
                        frame.starter_claims.collect_data_binding(
                            "new-player",
                            NEW_PK,
                            BOB,
                            ctx
                        )?,
                        (0, false)
                    );
                    Ok(())
                })
                .unwrap();
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let event = frame
                .contribute_starter_claim(&front, MAX, |_, _| Ok(true))
                .unwrap()
                .unwrap();
            assert!(matches!(
                event.value(),
                DomainEvent::StarterOcClaimed { .. }
            ));
            frame
                .contribute(|ctx| {
                    assert_eq!(
                        frame.starter_claims.collect_data_binding(
                            "new-player",
                            NEW_PK,
                            BOB,
                            ctx
                        )?,
                        (1, true)
                    );
                    assert_eq!(
                        frame.starter_claims.collect_data_binding(
                            "new-player",
                            NEW_PK,
                            ALICE,
                            ctx
                        )?,
                        (1, false)
                    );
                    assert_eq!(
                        frame.starter_claims.collect_data_binding(
                            "old-player",
                            NEW_PK,
                            ALICE,
                            ctx
                        )?,
                        (0, false)
                    );
                    Ok(())
                })
                .unwrap();
        },
    );
}
