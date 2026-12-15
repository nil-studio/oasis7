//! A terminal admission failure must also abandon the paid prefix.
use super::super::super::super::governance::tests::{proof, required_actions};
use super::*;

fn compare_abort(action: Action, signed: bool, late: bool) {
    let (mut world, build) = funded_build();
    if late {
        world.submit_action(build.clone());
    }
    if signed {
        world.submit_governance_action(action, proof());
    } else {
        world.submit_action(action);
    }
    if !late {
        world.submit_action(build);
    }
    let mut hot = world.clone();
    let expected = hot.step_with_modules(&mut NoModule).unwrap_err();
    assert_eq!(hot.state, world.state);
    assert_eq!(hot.journal, world.journal);
    with_phase(world, no_stop, |phase, worker| {
        let control = phase.frame.control;
        match phase.drain_native_fifo(worker, MAX) {
            Err(NativeBuildFifoFailure::Control(PagedActionError::Effects(error))) => {
                assert_eq!(
                    format!("{:?}", error.world_error().unwrap()),
                    format!("{expected:?}")
                );
            }
            _ => panic!("native FIFO did not preserve {expected:?}"),
        }
        assert_aborted(control);
    });
}
#[test]
fn ordinary_governance_aborts_before_changing_authority_or_installing_prefix() {
    for action in required_actions() {
        for signed in [false, true] {
            compare_abort(action.clone(), signed, true);
        }
    }
}
#[test]
fn service_intent_requires_driver_and_preserves_governance_error_priority() {
    for late in [false, true] {
        for signed in [false, true] {
            compare_abort(
                Action::WorldServiceIntent {
                    request: serde_json::json!({"request":"opaque"}),
                },
                signed,
                late,
            );
        }
    }
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_recipe_debits_only_restricted_interval_once() {
    let (mut world, mut action) = crate::world_rules::essential_recipe_fixture();
    let Action::ScheduleEssentialRecipe { batches, .. } = &mut action else {
        unreachable!()
    };
    *batches = 2;
    let key = oasis7_world_state::world_rules::need_key("minimum-primary", 960);
    let before = world
        .state
        .world_rules
        .as_ref()
        .unwrap()
        .emergency_supply
        .restricted_power[&key]
        .remaining;
    let stock = world
        .agent_resource_balance("primary", ResourceKind::Electricity)
        .unwrap();
    world.submit_action(action.clone());
    let last = world.submit_action(action);
    industry_fifo::compare(world, last, |prefix, events| {
        let mut power = Vec::new();
        for event in events {
            if let WorldEventBody::Domain(DomainEvent::RecipeStarted {
                power_required,
                emergency_power_obligation,
                ..
            }) = &event.body
            {
                assert_eq!(
                    emergency_power_obligation.as_deref(),
                    Some("minimum-primary")
                );
                power.push(*power_required);
            }
        }
        assert_eq!(power.len(), 1);
        assert_eq!(
            prefix
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .emergency_supply
                .restricted_power[&key]
                .remaining,
            before - power[0]
        );
        assert_eq!(
            prefix
                .agent_resource_balance("primary", ResourceKind::Electricity)
                .unwrap(),
            stock
        );
        assert!(events.iter().any(|event|matches!(&event.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}
#[test]
fn estate_receipts_and_latest_manifest_survive_retry_and_short_balance() {
    use super::super::super::super::organization_deposit_action::tests::{envelope, setup};
    let mut source = setup(crate::WorldState::default(), "owner", 7);
    for (request, amount) in [("first", 3), ("second", 4), ("first", 3)] {
        source.submit_action(envelope("owner", request, 0, amount).action);
    }
    let last = source.submit_action(envelope("owner", "short", 0, 1).action);
    industry_fifo::compare(source, last, |prefix, events| {
        assert_eq!(
            prefix
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .organization_estate
                .len(),
            2
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}
#[test]
fn retired_and_system_only_world_rules_keep_receipt_priority() {
    use super::super::super::super::organization_deposit_action::tests::{envelope, setup};
    use oasis7_agent_api::world_action::{
        OrganizationContinuityCommandV1 as Continuity, WorldRuleCommandV1 as Command,
    };
    let mut world = setup(crate::WorldState::default(), "owner", 7);
    let old = Command::OpenOrganizationProtection {
        organization_id: "estates".into(),
    };
    let rule = |id: &str, command| Action::WorldRule {
        actor_id: "owner".into(),
        request_id: id.into(),
        command,
    };
    world.submit_action(envelope("owner", "used", 0, 2).action);
    world.submit_action(rule("used", old.clone()));
    world.submit_action(rule("retired", old));
    let last = world.submit_action(rule(
        "observation",
        Command::OrganizationContinuity {
            command: Continuity::FinalizeAvailabilityUnknown {
                organization_id: "estates".into(),
                through_world_tick: 38,
            },
        },
    ));
    industry_fifo::compare(world, last, |_, events| {
        let errors = events
            .iter()
            .filter_map(|e| match &e.body {
                WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                    Some(format!("{reason:?}"))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert_eq!(errors.len(), 3);
        assert!(errors[0].contains("request_content_conflict"));
        assert!(errors[1].contains("organization_continuity_upgrade_required"));
        assert!(errors[2].contains("runtime_observation_is_system_only"));
    });
}

#[cfg(feature = "test_tier_full")]
#[test]
fn availability_signatures_use_latest_interval_after_estate_write() {
    use super::super::super::super::organization_deposit_action::tests::{envelope, setup};
    use crate::world_rules::tests::organization_continuity_tests::{
        availability_certificate, install_finality_registry,
    };
    use oasis7_agent_api::world_action::{
        OrganizationContinuityCommandV1 as Continuity, WorldRuleCommandV1 as Command,
    };
    let mut world = setup(crate::WorldState::default(), "owner", 7);
    let keys = install_finality_registry(&mut world.state);
    let binding = world.world_rule_binding().unwrap();
    let make = |id: &str, from, through| Action::WorldRule {
        actor_id: "owner".into(),
        request_id: id.into(),
        command: Command::OrganizationContinuity {
            command: Continuity::RecordAvailability {
                organization_id: "estates".into(),
                from_world_tick: from,
                through_world_tick: through,
                world_writes_available: true,
                notice_available: true,
                remedy_available: true,
                certificate: availability_certificate(
                    &world.state,
                    &keys,
                    "estates",
                    &binding,
                    from,
                    through,
                    true,
                    true,
                    true,
                ),
            },
        },
    };
    let first = make("first", 2, 7);
    let second = make("second", 8, 10);
    let stale = make("stale", 8, 10);
    world.submit_action(first.clone());
    world.submit_action(envelope("owner", "deposit", 0, 2).action);
    world.submit_action(second);
    world.submit_action(first);
    let last = world.submit_action(stale);
    industry_fifo::compare(world, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.organization_estate.len(), 1);
        assert_eq!(
            rules.organization_continuity.registrations["estates"].last_accounted_world_tick,
            10
        );
        assert_eq!(
            rules.organization_continuity.availability["estates"]
                .last()
                .unwrap()
                .through_world_tick,
            10
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}
#[test]
fn case_disposition_spends_custody_once_and_advances_latest_revision() {
    let (mut world, settle, advance) =
        super::super::super::super::organization::tests::custody_fixture();
    world.state.time = 4;
    let action = |event| {
        let DomainEvent::WorldRuleCommitted {
            actor_id,
            request_id,
            command,
            ..
        } = event
        else {
            unreachable!()
        };
        Action::WorldRule {
            actor_id,
            request_id,
            command,
        }
    };
    world.submit_action(action(settle.clone()));
    world.submit_action(action(settle));
    let last = world.submit_action(action(advance));
    industry_fifo::compare(world, last, |prefix, _| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(
            rules.organization_continuity.cases["outer-case"].revision,
            3
        );
        assert!(rules.organization_estate["outer-asset"].disposed);
        assert_eq!(
            prefix.state.material_ledgers[&MaterialLedgerId::agent("owner")]["ore"],
            19
        );
    });
}

#[test]
fn enables_organization_and_preserves_original_membership_on_retry() {
    for form in [false, true] {
        let (mut world, event) =
            super::super::super::super::organization::tests::enable_fixture(form);
        if form {
            use crate::{agent_cell::AgentCell, gameplay_state::StarterOcClaimState};
            use oasis7_world_state::agent_state::AgentState;
            let source = world.state.alliances.remove("org").unwrap();
            world.state.agents.insert(
                "member".into(),
                AgentCell::new(AgentState::new("member", GeoPos::new(0, 0, 0)), 1),
            );
            world.state.starter_oc_claims.insert(
                "member".into(),
                StarterOcClaimState {
                    agent_id: "member".into(),
                    player_id: "member-player".into(),
                    claimed_at: 1,
                    ..Default::default()
                },
            );
            for kind in [ResourceKind::Electricity, ResourceKind::Data] {
                world
                    .set_agent_resource_balance("owner", kind, 100)
                    .unwrap();
            }
            world.submit_action(Action::FormAlliance {
                proposer_agent_id: "owner".into(),
                alliance_id: "org".into(),
                members: vec!["member".into()],
                charter: source.charter,
            });
        }
        let DomainEvent::WorldRuleCommitted {
            actor_id,
            request_id,
            command,
            ..
        } = event
        else {
            unreachable!()
        };
        let action = Action::WorldRule {
            actor_id,
            request_id,
            command,
        };
        world.submit_action(action.clone());
        let last = world.submit_action(action);
        industry_fifo::compare(world, last, |prefix, _| {
            let rules = prefix.state.world_rules.as_ref().unwrap();
            assert!(
                rules
                    .organization_continuity
                    .registrations
                    .contains_key("org")
            );
            assert!(
                rules.organization_continuity.membership_history["org"]
                    .values()
                    .all(|history| history.len() == 1)
            );
            assert_eq!(rules.requests.len(), 1);
            assert_eq!(
                rules.organization_continuity.membership_history["org"].contains_key("member"),
                form
            );
        });
    }
}
#[test]
fn material_supply_preserves_policy_and_missing_dependency_order() {
    use super::super::super::super::organization_deposit_action::tests::setup;
    use oasis7_agent_api::world_action::WorldRuleCommandV1 as Command;
    let mut world = setup(crate::WorldState::default(), "owner", 7);
    let mut submit = |key: &str, command| {
        world.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: key.into(),
            command,
        })
    };
    for material in ["Electricity", "iron"] {
        submit(
            material,
            Command::AuthorizeSupply {
                proposal_key: "proposal".into(),
                crisis_id: "crisis".into(),
                material: material.into(),
                beneficiaries: Default::default(),
                budget: 5,
                expires_at: 42,
            },
        );
    }
    submit(
        "request",
        Command::RequestSupply {
            authorization_id: "auth".into(),
            cumulative_demand: 2,
        },
    );
    submit(
        "freeze",
        Command::FreezeSupply {
            authorization_id: "auth".into(),
        },
    );
    submit(
        "allocate",
        Command::AllocateSupply {
            batch_id: "batch".into(),
        },
    );
    let last = submit(
        "dispatch",
        Command::DispatchSupply {
            batch_id: "batch".into(),
            beneficiary_id: "owner".into(),
            amount: 1,
            route_id: "route".into(),
        },
    );
    industry_fifo::compare(world, last, |_, events| {
        let errors = events
            .iter()
            .filter_map(|e| match &e.body {
                WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => {
                    Some(format!("{reason:?}"))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        let expected = [
            "unsupported_resource_path",
            "scope_mismatch",
            "authorization_missing",
            "authorization_missing",
            "batch_missing",
            "batch_missing",
        ];
        assert_eq!(errors.len(), expected.len());
        for (reason, code) in errors.iter().zip(expected) {
            assert!(reason.contains(code), "{reason}");
        }
    });
}

#[test]
fn retained_supply_recovers_escrow_and_reconciles_the_latest_lineage_once() {
    use super::super::super::super::organization_deposit_action::tests::setup;
    use oasis7_agent_api::world_action::WorldRuleCommandV1 as Command;
    use oasis7_world_state::{
        LogisticsSettlementReceiptV1,
        gameplay_state::CrisisState,
        world_rules::{
            SupplyAuthorizationV1, SupplyBatchV1, SupplyLineageV1, SupplyShipmentV1, lineage,
        },
    };
    for close_first in [true, false] {
        let mut world = setup(crate::WorldState::default(), "owner", 7);
        let state = &mut world.state;
        state.settled_logistics_transit_ids.insert(87);
        state.logistics_settlement_receipts.insert(
            87,
            LogisticsSettlementReceiptV1 {
                job_id: 87,
                ..Default::default()
            },
        );
        let rules = state.world_rules.as_mut().unwrap();
        let auth = SupplyAuthorizationV1 {
            id: "inner".into(),
            provider_id: "owner".into(),
            crisis_id: "storm".into(),
            crisis_evidence: CrisisState::spawned("storm", "supply", 2, 80, 1),
            material: "ore".into(),
            beneficiaries: ["receiver".into()].into(),
            policy_version: 1,
            starts_at: 1,
            expires_at: 70,
            review_proposal: "vote".into(),
            remaining_escrow: 9,
            requests: Default::default(),
            revision: 1,
            active: true,
        };
        let key = lineage(&auth, "receiver");
        rules.supply_authorizations.insert("outer".into(), auth);
        rules.supply_batches.insert(
            "batch".into(),
            SupplyBatchV1 {
                id: "frozen".into(),
                authorization_id: "inner".into(),
                frozen_at: 11,
                authorization_revision: 1,
                frozen_escrow: 9,
                frozen_lineages: Default::default(),
                demands: Default::default(),
                allocation: [("receiver".into(), 3)].into(),
                allocated: true,
            },
        );
        rules.supply_lineages.insert(
            key.clone(),
            SupplyLineageV1 {
                target: 15,
                fulfilled: 2,
                reserved: 8,
            },
        );
        rules.supply_shipments.insert(
            87,
            SupplyShipmentV1 {
                authorization_id: "outer".into(),
                batch_id: "batch".into(),
                beneficiary_id: "receiver".into(),
                lineage_id: key.clone(),
                input_amount: 5,
                delivered_amount: 4,
                settled: false,
            },
        );
        let close = Command::CloseSupply {
            authorization_id: "outer".into(),
        };
        let settle = Command::SettleSupply { job_id: 87 };
        let (a, b) = if close_first {
            (close, settle)
        } else {
            (settle, close)
        };
        let mut submit = |request: &str, command| {
            world.submit_action(Action::WorldRule {
                actor_id: "owner".into(),
                request_id: request.into(),
                command,
            })
        };
        submit("a", a.clone());
        submit("b", b.clone());
        submit("a", a.clone());
        submit("again", a);
        let last = submit("repeat", b);
        industry_fifo::compare(world, last, |prefix, _| {
            let state = &prefix.state;
            let rules = state.world_rules.as_ref().unwrap();
            assert_eq!(
                state.material_ledgers[&MaterialLedgerId::agent("owner")]["ore"],
                16
            );
            assert!(!rules.supply_authorizations["outer"].active);
            assert_eq!(rules.supply_authorizations["outer"].remaining_escrow, 0);
            assert_eq!(rules.supply_batches["batch"].allocation["receiver"], 0);
            assert!(rules.supply_shipments[&87].settled);
            assert_eq!(rules.supply_lineages[&key].reserved, 0);
            assert_eq!(rules.supply_lineages[&key].fulfilled, 6);
            assert_eq!(rules.requests.len(), 2);
        });
    }
}

#[test]
fn activity_source_uses_the_accepted_contract_and_preserves_watermarks_on_retry() {
    use super::super::super::super::economic_contracts::tests::{
        CREATOR, organization_tests::activity_registration,
    };
    let (mut source, command) = activity_registration();
    source.pending_actions.clear();
    let action = Action::WorldRule {
        actor_id: CREATOR.into(),
        request_id: "register-atomic-source".into(),
        command,
    };
    source.submit_action(action.clone());
    let last = source.submit_action(action);
    industry_fifo::compare(source, last, |prefix, _| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        let row = &rules.organization_continuity.registrations["seller-alliance"];
        assert!(row.activity_sources.contains_key("contract.fixture"));
        assert_eq!(row.activity_observation_started_at_world_tick, Some(1));
        assert_eq!(row.activity_close_cursor_world_tick, 0);
        assert_eq!(rules.requests.len(), 1);
    });
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn certified_minimum_services_share_a_region_and_reject_duplicate_obligations() {
    use oasis7_agent_api::world_action::{MinimumServiceCommandV1, WorldRuleCommandV1};
    let (mut world, _) = crate::world_rules::essential_recipe_fixture();
    let retained = world.state.world_rules.replace(Default::default()).unwrap();
    world.state.time = 9;
    let action = |agent: &str, key: &str| {
        let row = &retained.emergency_supply.minimum_services[&format!("minimum-{agent}")];
        Action::WorldRule {
            actor_id: agent.into(),
            request_id: key.into(),
            command: WorldRuleCommandV1::MinimumService {
                command: MinimumServiceCommandV1::Register {
                    registration: row.registration.clone(),
                    region_budget_lineage: row.region_budget_lineage.clone(),
                    certificate: row.certificate.clone(),
                },
            },
        }
    };
    let mut bad = action("owner", "bad");
    if let Action::WorldRule {
        command:
            WorldRuleCommandV1::MinimumService {
                command: MinimumServiceCommandV1::Register { certificate, .. },
            },
        ..
    } = &mut bad
    {
        certificate.signatures.clear();
    }
    world.submit_action(bad);
    world.submit_action(action("owner", "one"));
    world.submit_action(action("owner", "one"));
    world.submit_action(action("primary", "two"));
    let last = world.submit_action(action("owner", "duplicate"));
    industry_fifo::compare(world, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.requests.len(), 2, "{events:?}");
        let supply = &rules.emergency_supply;
        assert_eq!(supply.minimum_services.len(), 2);
        assert_eq!(supply.region_lineages.len(), 1);
        assert_eq!(supply.world_id, retained.emergency_supply.world_id);
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(
                    &e.body,
                    WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                ))
                .count(),
            2
        );
    });
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_authorization_replay_debits_once_and_reserves_the_current_need() {
    use oasis7_agent_api::world_action::{
        EmergencyNeedV1, EmergencySupplyCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{need_key, request_key};
    let (mut source, action) = crate::world_rules::emergency_authorize_fixture();
    source.state.time = 899;
    let before = source
        .agent_resource_balance("owner", ResourceKind::Electricity)
        .unwrap();
    let transfer = |from: &str, to: &str| Action::TransferResource {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind: ResourceKind::Electricity,
        amount: 1,
    };
    source.submit_action(transfer("owner", "recipient"));
    source.submit_action(action.clone());
    source.submit_action(action.clone());
    let mut rebound = action;
    let Action::WorldRule { request_id, .. } = &mut rebound else {
        unreachable!()
    };
    *request_id = "reuse-approval".into();
    let rejected = source.submit_action(rebound);
    source.submit_action(transfer("recipient", "owner"));
    let id = request_key("owner", "fixture-auth");
    let last = source.submit_action(Action::WorldRule {
        actor_id: "primary".into(),
        request_id: "latest-need".into(),
        command: Rule::EmergencySupply {
            command: Op::Request {
                authorization_id: id.clone(),
                needs: vec![EmergencyNeedV1 {
                    obligation_id: "minimum-primary".into(),
                    interval_start: 960,
                }],
            },
        },
    });
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(
            prefix
                .agent_resource_balance("owner", ResourceKind::Electricity)
                .unwrap(),
            before - 9
        );
        assert_eq!(rules.governance_effects["fixture-auth"], id);
        assert!(
            rules.emergency_supply.authorizations[&id]
                .requested
                .contains(&need_key("minimum-primary", 960))
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
    });
}
#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn emergency_freeze_allocate_partial_delivery_and_overdraw_share_the_successor() {
    use oasis7_agent_api::world_action::{
        EmergencySupplyCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{need_key, request_key};
    let mut source = crate::world_rules::tests::freeze_fixture();
    let mut submit = |id: &str, command| {
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: id.into(),
            command: Rule::EmergencySupply { command },
        })
    };
    submit(
        "fixture-freeze",
        Op::Freeze {
            authorization_id: request_key("owner", "fixture-auth"),
        },
    );
    let batch_id = request_key("owner", "fixture-freeze");
    submit(
        "allocate",
        Op::Allocate {
            batch_id: batch_id.clone(),
        },
    );
    let need_id = need_key("minimum-primary", 960);
    let mut deliver = |id: &str, quantity| {
        submit(
            id,
            Op::Deliver {
                batch_id: batch_id.clone(),
                need_id: need_id.clone(),
                quantity,
            },
        )
    };
    deliver("part", 4);
    deliver("part", 4);
    deliver("rest", 5);
    let last = deliver("overdraw", 1);
    industry_fifo::compare(source, last, |prefix, events| {
        let supply = &prefix.state.world_rules.as_ref().unwrap().emergency_supply;
        assert_eq!(supply.restricted_power[&need_id].remaining, 9);
        assert_eq!(
            supply.authorizations[&request_key("owner", "fixture-auth")].remaining,
            0
        );
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

#[test]
fn certified_lot_escrow_and_release_share_one_material_cell_and_authority() {
    compare_lot(false);
    if cfg!(feature = "test_tier_full") {
        compare_lot(true);
    }
}
fn compare_lot(worn: bool) {
    use crate::world_rules::industrial_work_admission::tests::{certificate, facts, root_fixture};
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1 as Op, MaterialLedgerId, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::{
        industrial_work::industrial_ref, industrial_work_admission::industrial_import_manifest,
        request_key,
    };
    let (mut state, key, _) = root_fixture();
    let mut facts = facts(&state);
    if worn {
        let factory = state.factories.get_mut("smelter").unwrap();
        factory.durability_ppm = 1000;
        factory.spec.maintenance_per_tick = 1;
        factory.built_at = 0;
        state.factory_site_authorities.insert(
            "site".into(),
            FactorySiteAuthorityV1 {
                site_id: "site".into(),
                location_id: "yard".into(),
                owner_agent_id: "owner".into(),
                authorized_agent_ids: vec![],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: 0,
            },
        );
        facts.source_ledger = MaterialLedgerId::Factory("smelter".into());
        state.material_ledgers.insert(
            facts.source_ledger.clone(),
            [("iron_ore".into(), 20)].into(),
        );
    }
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "lot-world".into();
    source.chain_resource_manifest.chain_id = "lot-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    facts.world_binding = world.clone();
    facts.provenance_ref = industrial_ref(
        &world,
        "material",
        "qualification/v1",
        "source-lot",
        1,
        &"qualified",
    )
    .unwrap();
    let request = request_key("owner", "lot");
    let manifest = industrial_import_manifest(&world, "owner", &request, &facts).unwrap();
    let lot_id = format!(
        "lot:{}",
        crate::util::hash_json(&(&request, &facts)).unwrap()
    );
    let lot_ref = industrial_ref(
        &world,
        "industrial",
        "industrial-lot/v1",
        &lot_id,
        1,
        &facts,
    )
    .unwrap();
    let import = Op::ImportQualifiedLot {
        facts: Box::new(facts),
        certificate: certificate(manifest, &key),
    };
    let mut submit = |request: &str, command| {
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: request.into(),
            command: Rule::IndustrialWork {
                command: Box::new(command),
            },
        })
    };
    let bad = submit("wrong-key", import.clone());
    let first = submit("lot", import.clone());
    if worn {
        industry_fifo::compare(source, first, |prefix, events| {
            assert_eq!(prefix.state.factories["smelter"].durability_ppm, 0);
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::Factory("smelter".into())]["iron_ore"],
                20
            );
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==first)));
        });
        return;
    }
    submit("lot", import);
    let release = Op::ReleaseLot { lot_ref };
    submit("release", release.clone());
    let last = submit("empty", release);
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.industrial_work.lots[&lot_id].remaining, 0);
        assert_eq!(rules.requests.len(), 2);
        assert_eq!(
            prefix.state.material_ledgers[&MaterialLedgerId::agent("owner")]["iron_ore"],
            20
        );
        for rejected in [bad, last] {
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
        }
    });
}

#[test]
fn certified_root_reads_the_paid_world_digest_before_each_distinct_request() {
    use crate::world_rules::industrial_work_admission::{
        industrial_root_manifest,
        tests::{certificate, root_fixture},
    };
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1 as Op, WorldRuleCommandV1 as Rule,
    };
    let (mut state, key, mut op) = root_fixture();
    // The first accepted root must initialize rules before the next digest.
    state.world_rules = None;
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "root-world".into();
    source.chain_resource_manifest.chain_id = "root-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    let mut prologue = source.clone();
    prologue.state.time += 1;
    prologue.process_factory_depreciation().unwrap();
    let initial = prologue.state;
    let Op::AcceptRoot { authority, .. } = &mut op else {
        unreachable!()
    };
    authority.world_binding = world.clone();
    authority.quoted_at = initial.time;
    authority.expires_at = initial.time + 2;
    authority.state_digest = crate::util::hash_json(&initial).unwrap();
    let signed = |request: &str| {
        let mut cmd = op.clone();
        let k = oasis7_world_state::world_rules::request_key("owner", request);
        let manifest = industrial_root_manifest(&world, "owner", &k, &cmd, &initial).unwrap();
        let Op::AcceptRoot {
            certificate: proof, ..
        } = &mut cmd
        else {
            unreachable!()
        };
        *proof = certificate(manifest, &key);
        Action::WorldRule {
            actor_id: "owner".into(),
            request_id: request.into(),
            command: Rule::IndustrialWork {
                command: Box::new(cmd),
            },
        }
    };
    source.submit_action(signed("root"));
    source.submit_action(signed("root"));
    let last = source.submit_action(signed("stale"));
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.industrial_work.roots.len(), 1);
        assert_eq!(rules.requests.len(), 1);
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

#[test]
fn substitution_publication_binds_one_signed_authority_without_spending_its_costs() {
    use crate::world_rules::industrial_work_admission::tests::{certificate, root_fixture};
    use oasis7_agent_api::world_action::{
        IndustrialWorkCommandV1, RecipeSubstitutionCommandV1 as Op,
        SubstitutionExecutionAuthorityV1, SubstitutionSelectionV1, SubstitutionValuationV1,
        WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::world_rules::industrial_work::industrial_ref;
    let (state, key, op) = root_fixture();
    let mut source = World::new_with_state(state);
    source.chain_resource_manifest.world_id = "sub-world".into();
    source.chain_resource_manifest.chain_id = "sub-chain".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    let world = source.world_rule_binding().unwrap();
    let IndustrialWorkCommandV1::AcceptRoot { authority, .. } = op else {
        unreachable!()
    };
    let reference = |id: &str| {
        industrial_ref(&world, "industrial", "recipe-substitution/v1", id, 1, &id).unwrap()
    };
    let profile = authority.baseline_impacts.outputs.clone();
    let mut row = SubstitutionExecutionAuthorityV1 {
        authority_ref: reference("approved"),
        owner_id: "owner".into(),
        owner_binding_digest: authority.owner_binding_digest,
        factory_digest: crate::util::hash_json(&source.state.factories["smelter"]).unwrap(),
        root_ref: reference("root"),
        slot_id: "iron_ore".into(),
        expected_binding_revision: 1,
        profile_digest: authority.profile_digest,
        selection: SubstitutionSelectionV1::SameMaterialSource {
            source_lot: reference("lot"),
            source_material: profile.clone(),
        },
        target_recipe: "recipe.smelter.iron_ingot".into(),
        baseline_impacts: authority.baseline_impacts.clone(),
        candidate_impacts: authority.baseline_impacts,
        output_material: "iron_ore".into(),
        output_unit: "mass".into(),
        output_spec: "qualified".into(),
        output_quality: "qualified".into(),
        output_custody: "owner".into(),
        owner_ledger_path_policy: profile,
        input_state: "unused".into(),
        costs: [("iron_ore".into(), 2)].into(),
        power_cost: 4,
        duration_ticks: 1,
        terminal_capacity: 100,
        valid_until: 100,
        valuation: SubstitutionValuationV1 {
            unit: "material".into(),
            held: 2,
            consumed: 0,
            expected_output: 1,
        },
        risks: vec!["recheck site".into()],
        next_recheck: 10,
    };
    let materials = source.state.material_ledgers.clone();
    let mut publish = |id: &str, row: &SubstitutionExecutionAuthorityV1| {
        let digest =
            crate::util::hash_json(&("recipe-substitution-authority/v1", &world, row)).unwrap();
        let command = Op::PublishAuthority {
            authority: Box::new(row.clone()),
            consensus_height: 1,
            finality_certificate: certificate(digest, &key),
        };
        source.submit_action(Action::WorldRule {
            actor_id: "owner".into(),
            request_id: id.into(),
            command: Rule::RecipeSubstitution {
                command: Box::new(command),
            },
        })
    };
    publish("first", &row);
    publish("first", &row);
    publish("same", &row);
    row.power_cost += 1;
    let last = publish("conflict", &row);
    industry_fifo::compare(source, last, |prefix, events| {
        let rules = prefix.state.world_rules.as_ref().unwrap();
        assert_eq!(rules.substitution.authorities["approved"].power_cost, 4);
        assert_eq!(rules.requests.len(), 2);
        assert_eq!(prefix.state.material_ledgers, materials);
        assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==last)));
    });
}

const _: fn(&mut World, &str) -> Action = crate::world_rules::tests::starter_minimum;

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn starter_claim_uses_live_participant_and_spends_the_published_package_once() {
    use crate::agent_cell::AgentCell;
    use crate::world::participant_tests::{fixture as participant_world, policy, request};
    use oasis7_agent_api::world_action::{
        ORDINARY_STARTER_FACTORY_KIND as KIND, OrdinaryStarterCommandV1 as Op,
        OrdinaryStarterSlotInputV1, WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::agent_state::AgentState;
    let mut world = participant_world();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (owner, registration) = request("ordinary-account", "participant-registration");
    let member = world
        .apply_participant_registration(&owner, &registration, "main", 0)
        .unwrap();
    let actor = member.agent_id.clone();
    world.state.starter_oc_claims.insert(
        actor.clone(),
        crate::gameplay_state::StarterOcClaimState {
            agent_id: actor.clone(),
            player_id: member.owner_binding.clone(),
            public_key: Some(member.owner_public_key.clone()),
            claimed_at: 0,
            ..Default::default()
        },
    );
    let supplier = "public-supplier";
    let factory = "smelter-0";
    let site = "site-0";
    world.state.agents.insert(
        supplier.into(),
        AgentCell::new(AgentState::new(supplier, GeoPos::new(0, 0, 0)), 0),
    );
    world.state.location_anchors.insert(
        "yard".into(),
        LocationAnchorV1 {
            location_id: "yard".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    let spec = crate::builtin_factory_spec(KIND, factory).unwrap();
    world.state.factory_profiles.insert(
        factory.into(),
        FactoryProfileV1 {
            factory_id: factory.into(),
            tier: spec.tier,
            recipe_slots: spec.recipe_slots,
            tags: spec.tags,
        },
    );
    world.state.factory_construction_power_profiles.insert(
        factory.into(),
        FactoryConstructionPowerProfileV1 {
            factory_id: factory.into(),
            factory_kind: KIND.into(),
            electricity_amount: 10,
            authority_revision: 1,
            active: true,
            ..Default::default()
        },
    );
    world.state.factory_site_authorities.insert(
        site.into(),
        FactorySiteAuthorityV1 {
            site_id: site.into(),
            location_id: "yard".into(),
            owner_agent_id: supplier.into(),
            authorized_agent_ids: vec![supplier.into()],
            chunk_ready: true,
            active: true,
            authority_revision: 1,
            registered_at: 0,
        },
    );
    let (materials, power, _) = world.state.ordinary_starter_package().unwrap();
    world
        .state
        .material_ledgers
        .insert(MaterialLedgerId::agent(supplier), materials.clone());
    world
        .set_agent_resource_balance(supplier, ResourceKind::Electricity, power + 11)
        .unwrap();
    let before = world
        .agent_resource_balance(&actor, ResourceKind::Electricity)
        .unwrap();
    let offer = world
        .state
        .ordinary_starter_offer(
            "starter-v1",
            supplier,
            &world.world_rule_binding().unwrap(),
            &[OrdinaryStarterSlotInputV1 {
                slot_id: "slot".into(),
                site_id: site.into(),
                factory_id: factory.into(),
            }],
            world.state.time,
        )
        .unwrap();
    let digest = oasis7_world_state::world_rules::ordinary_starter_offer_digest(&offer).unwrap();
    world.publish_ordinary_starter_offer(offer.clone()).unwrap();
    let transfer = |from: &str, to: &str| Action::TransferResource {
        from_agent_id: from.into(),
        to_agent_id: to.into(),
        kind: ResourceKind::Electricity,
        amount: 1,
    };
    world.submit_action(transfer(supplier, &actor));
    let mut submit = |id: &str, op| {
        world.submit_action(Action::WorldRule {
            actor_id: actor.clone(),
            request_id: id.into(),
            command: Rule::OrdinaryStarter {
                command: Box::new(op),
            },
        })
    };
    let claim = |generation| Op::Claim {
        offer_id: offer.offer_id.clone(),
        offer_revision: offer.revision,
        slot_id: "slot".into(),
        offer_digest: digest.clone(),
        owner_binding: member.owner_binding.clone(),
        owner_generation: generation,
    };
    let forged = submit("forged", claim(member.owner_generation.0 + 1));
    submit("claim", claim(member.owner_generation.0));
    submit("claim", claim(member.owner_generation.0));
    let duplicate = submit("again", claim(member.owner_generation.0));
    world.submit_action(transfer(&actor, supplier));
    let register = crate::world_rules::tests::starter_minimum(&mut world, &actor);
    let last = world.submit_action(register);
    industry_fifo::compare(world, last, |prefix, events| {
        assert_eq!(
            prefix
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .ordinary_starter
                .claims
                .len(),
            1
        );
        assert_eq!(
            prefix.state.factory_site_authorities[site].owner_agent_id,
            actor
        );
        assert_eq!(
            prefix.state.agent_location_authorities[&actor].location_id,
            "yard"
        );
        assert_eq!(
            prefix
                .agent_resource_balance(&actor, ResourceKind::Electricity)
                .unwrap(),
            before + power + 10
        );
        assert_eq!(
            prefix
                .agent_resource_balance(supplier, ResourceKind::Electricity)
                .unwrap(),
            1
        );
        for (kind, amount) in &materials {
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::agent(supplier)][kind],
                0
            );
            assert_eq!(
                prefix.state.material_ledgers[&MaterialLedgerId::agent(&actor)][kind],
                *amount
            );
        }
        assert!(
            prefix
                .state
                .world_rules
                .as_ref()
                .unwrap()
                .emergency_supply
                .minimum_services
                .contains_key("starter-service")
        );
        for rejected in [forged, duplicate] {
            assert!(events.iter().any(|e|matches!(&e.body,WorldEventBody::Domain(DomainEvent::ActionRejected{action_id,..}) if *action_id==rejected)));
        }
    });
}
