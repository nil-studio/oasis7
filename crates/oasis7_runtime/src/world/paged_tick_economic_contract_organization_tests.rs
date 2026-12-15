use super::super::super::{organization::OrganizationPreparation, rule_frame::TickRulePrefix};
use super::*;
use crate::world::capability_authorization_command_stage::RawCommandWorker;
use crate::{GovernanceProposalState, GovernanceProposalStatus};
use oasis7_agent_api::world_action::{
    OrganizationContinuityCommandV1, WorldRuleCommandV1, world_rule_proposal_description,
};
use oasis7_wasm_executor::bounded_worker::{WorkerExecutableV1, WorkerLimitsV1};
use oasis7_world_state::world_rules::economic_contract_terms_hash;
use std::{path::Path, sync::atomic::AtomicBool};

pub(in super::super::super) fn activity_registration() -> (World, WorldRuleCommandV1) {
    register_source(bound_source(false))
}

fn register_source(mut source: World) -> (World, WorldRuleCommandV1) {
    const APPROVAL: &str = "native-contract-registration-approval";

    let rules = source.state.world_rules.as_mut().unwrap();
    let registration = rules
        .organization_continuity
        .registrations
        .get_mut(ORG)
        .unwrap();
    let previous = registration.activity_sources.remove(ID).unwrap();
    registration
        .controller_bindings
        .insert(CREATOR.into(), previous.creator_binding);
    registration.activity_observation_started_at_world_tick = None;

    let command = WorldRuleCommandV1::OrganizationContinuity {
        command: OrganizationContinuityCommandV1::RegisterActivityContract {
            organization_id: ORG.into(),
            contract_id: ID.into(),
            expected_terms_hash: economic_contract_terms_hash(&source.state.economic_contracts[ID])
                .unwrap(),
            governance_proposal_key: APPROVAL.into(),
        },
    };
    source.state.governance_proposals.insert(
        APPROVAL.into(),
        GovernanceProposalState {
            proposal_key: APPROVAL.into(),
            proposer_agent_id: CREATOR.into(),
            title: "Register the existing atomic contract".into(),
            description: world_rule_proposal_description(&command).unwrap(),
            options: vec!["approve".into()],
            voting_window_ticks: 1,
            quorum_weight: 1,
            pass_threshold_bps: 5001,
            opened_at: 0,
            closes_at: 1,
            status: GovernanceProposalStatus::Passed,
            finalized_at: Some(1),
            winning_option: Some("approve".into()),
            winning_weight: 1,
            total_weight_at_finalize: 1,
            snapshot_at_tick: 0,
            vote_weight_snapshot: BTreeMap::new(),
        },
    );
    (source, command)
}

#[test]
fn selected_contract_settlement_consumes_an_actual_paid_activity_registration() {
    let (source, command) = activity_registration();
    let mut hot = source.clone();
    let mut missing_registration = source.clone();
    let treasury = source.state.resources.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            let now = frame.clock.time();
            hot.state.time = now;
            missing_registration.state.time = now;
            let registered = DomainEvent::WorldRuleCommitted {
                action_id: 0,
                actor_id: CREATOR.into(),
                request_id: "actual-atomic-source-registration".into(),
                command,
                governance_epoch: hot.current_governance_epoch(),
                world_binding: hot.world_rule_binding(),
            };
            hot.append_event(WorldEventBody::Domain(registered.clone()), None)
                .unwrap();
            frame
                .control
                .with_io(|tx, _, _, ctx| {
                    tx.contribute(|_| {
                        let OrganizationPreparation::Changed(original) =
                            frame.organization.prepare_with_actor_rows(
                                &registered,
                                now,
                                Some(&frame.agents),
                                MAX,
                                ctx,
                            )?
                        else {
                            panic!("expected the original paid Organization registration");
                        };
                        // This test injects a prepared registration directly.
                        // Mirror the normal dispatcher's paid mailbox route.
                        let mailbox = frame
                            .agents
                            .prepare_mailbox_data(CREATOR, &registered, MAX, ctx)?
                            .unwrap();
                        frame.organization.accept(*original, MAX, ctx)?;
                        mailbox.apply(&mut frame.agents);
                        Ok::<(), PagedActionError>(())
                    })
                })
                .unwrap();

            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new(
                    "no-contract-organization-rule",
                )),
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
            let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
            let settled = frame
                .run_and_settle_front_rule(
                    &front,
                    TickRulePrefix {
                        treasury: &treasury,
                        read_reducer_state: &no_reducer,
                    },
                    &mut worker,
                    &[],
                    MAX,
                )
                .unwrap_or_else(|_| panic!("native Contract Rule admission"));
            let selected = frame.admitted_rule_action(&front, &settled).unwrap();
            let expected_body = hot.action_to_event(selected).unwrap();
            missing_registration
                .append_event(
                    expected_body.clone(),
                    Some(CausedBy::Action(front.original.id)),
                )
                .unwrap();
            let unregistered = &missing_registration
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .organization_continuity;
            assert!(!unregistered.activity_receipts.contains_key(ORG));
            hot.append_action_accepted_event(&front.original).unwrap();
            hot.append_event(
                expected_body.clone(),
                Some(CausedBy::Action(front.original.id)),
            )
            .unwrap();
            let mut pending = Some(settled);
            let ordinary = frame
                .dispatch_settled_action(&front, &mut pending, MAX)
                .unwrap()
                .unwrap();
            assert!(pending.is_none());
            let output = frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_lifecycle_fields_for_test()
                .2;
            assert_eq!(output[ordinary.result().index].body, expected_body);
            assert_eq!(
                output[ordinary.result().index].caused_by,
                Some(CausedBy::Action(front.original.id))
            );
            frame
                .contribute(|ctx| {
                    let mut staged = frame.contracts.settled_stages(ID, ctx)?;
                    let Some(OrganizationActivityStage::EconomicContract { row, .. }) =
                        staged.next()
                    else {
                        panic!("the real economic contract must precede its evidence");
                    };
                    assert_eq!(row, &hot.state.economic_contracts[ID]);
                    let Some(OrganizationActivityStage::Settlement {
                        organization_id: ORG,
                        receipt: Some((key, row)),
                        paused_reason: None,
                    }) = staged.next()
                    else {
                        panic!("the newly registered source must issue the original receipt");
                    };
                    let continuity = &hot
                        .state
                        .world_rules
                        .as_ref()
                        .unwrap()
                        .organization_continuity;
                    assert_eq!(row, &continuity.activity_receipts[ORG][key]);
                    assert!(staged.next().is_none());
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

const EARLIER_KEY: &str = "a-lexically-earlier-contract";
fn paired_contracts() -> (World, Action) {
    use oasis7_world_state::world_rules::OrganizationControllerBindingV1;

    const OTHER_PEER: &str = "other-external-buyer";
    assert!(EARLIER_KEY < ID);
    let mut source = bound_source(false);
    source.state.agents.insert(
        OTHER_PEER.into(),
        AgentCell::new(AgentState::new(OTHER_PEER, GeoPos::new(0, 0, 0)), 0),
    );
    source.state.starter_oc_claims.insert(
        OTHER_PEER.into(),
        oasis7_world_state::StarterOcClaimState {
            agent_id: OTHER_PEER.into(),
            player_id: "independent-buyer-player".into(),
            claimed_at: 1,
            ..Default::default()
        },
    );
    let owner = source.state.resolved_agent_owner(OTHER_PEER).unwrap();
    let owner = OrganizationControllerBindingV1 {
        root_agent_id: owner.primary_agent_id,
        player_id: owner.player_id,
        source_id: owner.source_id,
        generation: owner.generation,
    };
    let mut second = source.state.economic_contracts[ID].clone();
    second.contract_id = EARLIER_KEY.into();
    second.counterparty_agent_id = OTHER_PEER.into();
    let terms = economic_contract_terms_hash(&second).unwrap();
    source
        .state
        .economic_contracts
        .insert(EARLIER_KEY.into(), second);
    let registrations = &mut source
        .state
        .world_rules
        .as_mut()
        .unwrap()
        .organization_continuity
        .registrations;
    let sources = &mut registrations.get_mut(ORG).unwrap().activity_sources;
    let mut registered = sources[ID].clone();
    registered.contract_id = EARLIER_KEY.into();
    registered.terms_hash = terms;
    registered.counterparty_binding = owner;
    sources.insert(EARLIER_KEY.into(), registered);
    let mut second = settle();
    let Action::SettleEconomicContract { contract_id, .. } = &mut second else {
        unreachable!();
    };
    *contract_id = EARLIER_KEY.into();

    (source, second)
}
pub(in super::super::super) fn paired_registration() -> (World, Action, Action, Action) {
    let (world, second) = paired_contracts();
    let (mut world, command) = register_source(world);
    world.pending_actions.clear();
    (
        world,
        Action::WorldRule {
            actor_id: CREATOR.into(),
            request_id: "two-activity-sources".into(),
            command,
        },
        settle(),
        second,
    )
}
#[test]
fn accepted_contract_observations_lend_the_actual_order_before_id_order() {
    let (mut source, second) = paired_contracts();
    source.submit_action(second);
    let treasury = source.state.resources.clone();
    let mut hot = source.clone();

    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-ordered-contract-rule")),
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
            let mut expected_keys = Vec::new();
            for action_contract in [ID, EARLIER_KEY] {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(
                        &front,
                        TickRulePrefix {
                            treasury: &treasury,
                            read_reducer_state: &no_reducer,
                        },
                        &mut worker,
                        &[],
                        MAX,
                    )
                    .unwrap_or_else(|_| panic!("native ordered Contract Rule"));
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(selected).unwrap();
                assert!(
                    matches!(&body, WorldEventBody::Domain(DomainEvent::EconomicContractSettled { contract_id, .. }) if contract_id == action_contract)
                );
                hot.append_action_accepted_event(&front.original).unwrap();
                let hot_id = hot
                    .append_event(body, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(actual.result().id, hot_id);
                let continuity = &hot
                    .state
                    .world_rules
                    .as_ref()
                    .unwrap()
                    .organization_continuity;
                let key = format!("economic-contract-settlement:{action_contract}");
                assert!(continuity.activity_receipts[ORG].contains_key(&key));
                expected_keys.push(key);
                frame
                    .contribute(|ctx| {
                        let prior = frame.contracts.prior_observations(MAX, ctx)?;
                        let actual = prior
                            .ordered()
                            .flat_map(|observation| observation.change().stages())
                            .map(|stage| {
                                let OrganizationActivityStage::Settlement {
                                    receipt: Some((key, _)),
                                    ..
                                } = stage
                                else {
                                    panic!("genuine accepted receipt required");
                                };
                                key
                            })
                            .collect::<Vec<_>>();
                        assert_eq!(
                            actual,
                            expected_keys.iter().map(String::as_str).collect::<Vec<_>>()
                        );
                        Ok(())
                    })
                    .unwrap();
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
        },
    );
}

#[test]
fn paid_settlement_uses_membership_at_the_contract_front() {
    for joined in [false, true] {
        let source = bound_source(false);
        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                let now = frame.clock.time();
                hot.state.time = now;
                if joined {
                    let join = DomainEvent::AllianceJoined {
                        alliance_id: ORG.into(),
                        operator_agent_id: CREATOR.into(),
                        member_agent_id: PEER.into(),
                    };
                    frame
                        .control
                        .with_io(|tx, _, _, ctx| {
                            tx.contribute(|_| {
                                frame.alliances.prepare_membership(&join, MAX, ctx)?.apply();
                                Ok::<_, PagedActionError>(())
                            })
                        })
                        .unwrap();
                    // Isolate the roster read from publication of membership history.
                    let members = &mut hot.state.alliances.get_mut(ORG).unwrap().members;
                    members.push(PEER.into());
                    members.sort();
                }
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let (event, writes) = frame
                    .prepare_contract_result(
                        &front.original,
                        ContractOrganizationSource::Current(&frame.organization, &frame.alliances),
                        None,
                        MAX,
                        |_, _| Ok(true),
                    )
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    hot.action_to_event(&front.original).unwrap(),
                    WorldEventBody::Domain(event.value().clone())
                );
                hot.state.apply_domain_event(event.value(), now).unwrap();
                frame.install_contract_settlement(writes.unwrap(), true);
                let continuity = &hot
                    .state
                    .world_rules
                    .as_ref()
                    .unwrap()
                    .organization_continuity;
                frame
                    .contribute(|ctx| {
                        let stages = frame.contracts.settled_stages(ID, ctx)?.collect::<Vec<_>>();
                        let [
                            OrganizationActivityStage::EconomicContract { .. },
                            OrganizationActivityStage::Settlement {
                                organization_id,
                                receipt,
                                paused_reason,
                            },
                        ] = stages.as_slice()
                        else {
                            panic!("missing settlement evidence")
                        };
                        assert_eq!(*organization_id, ORG);
                        assert_eq!(
                            *paused_reason,
                            continuity.registrations[ORG]
                                .activity_evidence_paused_reason
                                .as_deref()
                        );
                        if joined {
                            assert_eq!(*paused_reason, Some("activity_source_integrity_failed"));
                            assert!(receipt.is_none());
                        } else {
                            let (key, receipt) = receipt.unwrap();
                            assert_eq!(receipt, &continuity.activity_receipts[ORG][key]);
                        }
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}

#[test]
fn registered_join_then_settlement_matches_both_native_prefix_roots() {
    let source = bound_source_with_prefix(
        false,
        Some(Action::JoinAlliance {
            operator_agent_id: CREATOR.into(),
            alliance_id: ORG.into(),
            member_agent_id: PEER.into(),
        }),
    );
    let mut hot = source.clone();
    let treasury = source.state.resources.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            let cancelled = AtomicBool::new(false);
            let mut worker = RawCommandWorker {
                executable: WorkerExecutableV1::FixturePath(Path::new("no-ordered-contract-rule")),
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

            for joined in [true, false] {
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let settled = frame
                    .run_and_settle_front_rule(
                        &front,
                        TickRulePrefix {
                            treasury: &treasury,
                            read_reducer_state: &no_reducer,
                        },
                        &mut worker,
                        &[],
                        MAX,
                    )
                    .unwrap_or_else(|_| panic!("native ordered Contract Rule"));
                let selected = frame.admitted_rule_action(&front, &settled).unwrap();
                let body = hot.action_to_event(selected).unwrap();

                if joined {
                    assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::AllianceJoined { .. })
                    ));
                } else {
                    assert!(matches!(
                        &body,
                        WorldEventBody::Domain(DomainEvent::EconomicContractSettled { .. })
                    ));
                }
                hot.preflight_domain_event(&body).unwrap();
                hot.append_action_accepted_event(&front.original).unwrap();
                let hot_id = hot
                    .append_event(body, Some(CausedBy::Action(front.original.id)))
                    .unwrap();
                let mut pending = Some(settled);
                let actual = frame
                    .dispatch_settled_action(&front, &mut pending, MAX)
                    .unwrap()
                    .unwrap();
                assert_eq!(actual.result().id, hot_id);
                let continuity = &hot
                    .state
                    .world_rules
                    .as_ref()
                    .unwrap()
                    .organization_continuity;

                assert!(
                    continuity.registrations[ORG]
                        .membership_controller_bindings
                        .contains_key(PEER)
                );
                if !joined {
                    assert_eq!(
                        continuity.registrations[ORG]
                            .activity_evidence_paused_reason
                            .as_deref(),
                        Some("activity_source_integrity_failed")
                    );
                    assert!(!continuity.activity_receipts.contains_key(ORG));
                }
                assert_eq!(
                    &*frame.prefix_state_root(8 << 20).unwrap(),
                    &hot.current_state_root_hash().unwrap()
                );
            }
        },
    );
}
