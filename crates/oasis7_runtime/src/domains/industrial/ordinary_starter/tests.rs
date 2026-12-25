use super::*;
use crate::world::participant_tests::{fixture, policy, request};

fn participant() -> (World, oasis7_agent_api::game::GameParticipantReceiptV1) {
    let mut world = fixture();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (owner, admission) = request("ordinary-account", "participant-registration");
    let receipt = world
        .apply_participant_registration(&owner, &admission, "main", 0)
        .unwrap();
    (world, receipt)
}

fn claim_event(
    world: &World,
    receipt: &oasis7_agent_api::game::GameParticipantReceiptV1,
) -> DomainEvent {
    DomainEvent::WorldRuleCommitted {
        action_id: 1,
        actor_id: receipt.agent_id.clone(),
        request_id: "ordinary-claim".into(),
        command: WorldRuleCommandV1::OrdinaryStarter {
            command: Box::new(OrdinaryStarterCommandV1::Claim {
                offer_id: "finite-offer".into(),
                offer_revision: 1,
                slot_id: "slot".into(),
                offer_digest: "digest".into(),
                owner_binding: receipt.owner_binding.clone(),
                owner_generation: receipt.owner_generation.0,
            }),
        },
        governance_epoch: 0,
        world_binding: world.world_rule_binding(),
    }
}

#[test]
fn ordinary_starter_runtime_requires_canonical_participant_without_starter_oc() {
    let (world, receipt) = participant();
    assert!(world.state.starter_oc_claims.is_empty());
    assert_eq!(
        world.ordinary_starter_owner(&receipt.agent_id).unwrap(),
        (receipt.owner_binding.clone(), 1)
    );
    assert!(
        world
            .validate_ordinary_starter_event(&claim_event(&world, &receipt))
            .is_ok()
    );
    let status = world.ordinary_starter_status(Some(&receipt.agent_id));
    // An explicit industry read reports the blocker without changing the legacy
    // generic projection merely because a canonical participant has registered.
    assert!(
        world
            .world_rule_status(Some(&receipt.agent_id))
            .unwrap()
            .get("ordinary_starter")
            .is_none()
    );
    assert_eq!(status.owner_binding, Some(receipt.owner_binding));
    assert!(!status.eligible);
    assert_eq!(
        status.blocker.as_deref(),
        Some("ordinary_starter_supply_unavailable")
    );
    assert_ordinary_starter_err(
        &world.ordinary_starter_owner("unregistered-agent"),
        "world.ordinary_starter_owner(\"unregistered-agent\")",
    );
    assert!(world.ordinary_starter_status(None).owner_binding.is_none());
}

#[test]
fn ordinary_starter_runtime_rejects_forged_owner_generation_and_foreign_genesis() {
    let (world, receipt) = participant();
    let original = claim_event(&world, &receipt);
    for case in ["owner", "generation", "world", "system"] {
        let mut event = original.clone();
        let DomainEvent::WorldRuleCommitted {
            world_binding,
            action_id,
            command: WorldRuleCommandV1::OrdinaryStarter { command },
            ..
        } = &mut event
        else {
            unreachable!()
        };
        let OrdinaryStarterCommandV1::Claim {
            owner_binding,
            owner_generation,
            ..
        } = command.as_mut()
        else {
            unreachable!()
        };
        match case {
            "owner" => *owner_binding = "forged-owner".into(),
            "generation" => *owner_generation = 2,
            "world" => *world_binding = Some("other-genesis".into()),
            "system" => *action_id = 0,
            _ => unreachable!(),
        }
        assert_ordinary_starter_err(&world.validate_ordinary_starter_event(&event), case);
        assert_ordinary_starter_err(
            &world.prepare_world_rule_event(&event, world.state.time),
            case,
        );
    }
}

#[test]
fn ordinary_starter_runtime_changed_identity_cannot_read_or_reuse_participant_eligibility() {
    let (mut world, receipt) = participant();
    let event = claim_event(&world, &receipt);
    world
        .install_capability_agent_identity(&receipt.agent_id, &receipt.owner_binding, 2)
        .unwrap();
    assert_ordinary_starter_err(
        &world.validate_ordinary_starter_event(&event),
        "world.validate_ordinary_starter_event(&event)",
    );
    let status = world.ordinary_starter_status(Some(&receipt.agent_id));
    assert!(!status.eligible);
    assert!(status.owner_binding.is_none());
    assert!(status.claim.is_none());
}

#[test]
fn ordinary_starter_runtime_escrow_blocks_prebuild_exports_and_reclaims_after_300_ticks() {
    use crate::{
        FactoryConstructionPowerMode, FactoryConstructionPowerProfileV1, FactoryProfileV1,
        FactorySiteAuthorityV1, LocationAnchorV1,
    };
    use oasis7_agent_api::world_quote::builtin_factory_spec;

    let mut world = fixture();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (owner_a, adm_a) = request("pioneer-a", "reg-a");
    let rec_a = world
        .apply_participant_registration(&owner_a, &adm_a, "main", 0)
        .unwrap();
    let (owner_b, adm_b) = request("pioneer-b", "reg-b");
    let rec_b = world
        .apply_participant_registration(&owner_b, &adm_b, "main", 0)
        .unwrap();

    let sup = "starter-supplier-rt";
    world.submit_action(Action::RegisterAgent {
        agent_id: sup.into(),
        pos: GeoPos::new(0, 0, 0),
    });
    world.step().unwrap();
    world
        .set_location_anchor(LocationAnchorV1 {
            location_id: "yard-rt".into(),
            active: true,
            authority_revision: 1,
            effective_at: world.state.time,
        })
        .unwrap();

    let mut slots = Vec::new();
    for idx in [1_usize, 2] {
        let site_id = format!("site-rt-{idx}");
        let factory_id = format!("smelter-rt-{idx}");
        let extra_id = format!("other-smelter-rt-{idx}");
        world
            .set_factory_site_authority(FactorySiteAuthorityV1 {
                site_id: site_id.clone(),
                location_id: "yard-rt".into(),
                owner_agent_id: sup.into(),
                authorized_agent_ids: vec![sup.into()],
                chunk_ready: true,
                active: true,
                authority_revision: 1,
                registered_at: world.state.time,
            })
            .unwrap();
        for fid in [&factory_id, &extra_id] {
            let spec = builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, fid).unwrap();
            world
                .upsert_factory_profile(FactoryProfileV1 {
                    factory_id: fid.clone(),
                    tier: spec.tier,
                    recipe_slots: spec.recipe_slots,
                    tags: spec.tags,
                })
                .unwrap();
            world
                .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
                    factory_id: fid.clone(),
                    factory_kind: ORDINARY_STARTER_FACTORY_KIND.into(),
                    source_module_id: None,
                    electricity_amount: 10,
                    mode: FactoryConstructionPowerMode::StartOnlySink,
                    authority_revision: 1,
                    active: true,
                })
                .unwrap();
        }
        slots.push(OrdinaryStarterSlotInputV1 {
            slot_id: format!("slot-rt-{idx}"),
            site_id,
            factory_id,
        });
    }
    let (mats, pwr, _) = world.state.ordinary_starter_package_for_batches(5).unwrap();
    for (k, v) in &mats {
        world
            .set_ledger_material_balance(MaterialLedgerId::agent(sup), k, v * 2)
            .unwrap();
    }
    let total_sup_pwr = (pwr + 10) * 2;
    world
        .set_agent_resource_balance(sup, ResourceKind::Electricity, total_sup_pwr)
        .unwrap();
    let binding = world.world_rule_binding().unwrap();
    let offer = world
        .state
        .ordinary_starter_offer_with_batches(
            ORDINARY_STARTER_PROFILE_ID,
            sup,
            &binding,
            &slots,
            5,
            world.state.time,
        )
        .unwrap();
    let digest = ordinary_starter_offer_digest(&offer).unwrap();
    world.publish_ordinary_starter_offer(offer.clone()).unwrap();
    world.step().unwrap();

    // Both pioneers claim their respective slots (Pioneer A uses a starter-reclaim:* request_id
    // and submits a second same-tick WorldRule to verify request_id cannot bypass escrow).
    for (rec, slot_id) in [(&rec_a, "slot-rt-1"), (&rec_b, "slot-rt-2")] {
        world.submit_action(Action::WorldRule {
            actor_id: rec.agent_id.clone(),
            request_id: format!("starter-reclaim:user-{slot_id}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Claim {
                    offer_id: offer.offer_id.clone(),
                    offer_revision: offer.revision,
                    slot_id: slot_id.into(),
                    offer_digest: digest.clone(),
                    owner_binding: rec.owner_binding.clone(),
                    owner_generation: rec.owner_generation.0,
                }),
            },
        });
    }
    world.submit_action(Action::WorldRule {
        actor_id: rec_a.agent_id.clone(),
        request_id: "same-tick-second-rule".into(),
        command: WorldRuleCommandV1::ConfirmAgentOrder {
            factory_id: "smelter-rt-1".into(),
            quoted_at: world.state.time,
            quote_digest: "unused".into(),
        },
    });
    world.step().unwrap();
    assert!(
        !world.state.world_rules.as_ref().is_some_and(|r| {
            r.requests
                .values()
                .any(|row| row.request_id == "same-tick-second-rule")
        }),
        "same-tick WorldRule after starter-reclaim:* user claim must be rejected by escrow"
    );

    // Pioneer A attempts pre-build TransferMaterial, non-starter BuildFactory, CollectData,
    // EmitResourceTransfer, and OpenEconomicContract: ALL must be rejected so 50 Electricity
    // and 5-batch materials remain 100% conserved!
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: rec_a.agent_id.clone(),
        from_ledger: MaterialLedgerId::agent(&rec_a.agent_id),
        to_ledger: MaterialLedgerId::site("site-rt-1"),
        kind: "iron_ore".into(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    let wrong_spec =
        builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, "other-smelter-rt-1").unwrap();
    world.submit_action(Action::BuildFactory {
        builder_agent_id: rec_a.agent_id.clone(),
        site_id: "site-rt-1".into(),
        spec: wrong_spec,
    });
    world.submit_action(Action::CollectData {
        collector_agent_id: rec_a.agent_id.clone(),
        electricity_cost: 5,
        data_amount: 5,
    });
    world.submit_action(Action::EmitResourceTransfer {
        from_agent_id: rec_a.agent_id.clone(),
        to_agent_id: rec_b.agent_id.clone(),
        kind: ResourceKind::Electricity,
        amount: 10,
    });
    world.submit_action(Action::OpenEconomicContract {
        creator_agent_id: rec_a.agent_id.clone(),
        contract_id: "escrow-contract-1".into(),
        counterparty_agent_id: rec_b.agent_id.clone(),
        fulfillment_kind: crate::EconomicContractFulfillmentKind::AtomicExchange,
        settlement_kind: ResourceKind::Electricity,
        settlement_amount: 10,
        reputation_stake: 1,
        expires_at: world.state.time + 100,
        description: "escrow drain attempt".into(),
    });
    world.step().unwrap();
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-rt-1"), "iron_ore"),
        0
    );
    assert!(!world.state.factories.contains_key("other-smelter-rt-1"));
    assert!(
        !world
            .state
            .economic_contracts
            .contains_key("escrow-contract-1")
    );
    assert_eq!(
        world
            .agent_resource_balance(&rec_a.agent_id, ResourceKind::Electricity)
            .unwrap(),
        50
    );

    // Pioneer B builds their assigned starter Smelter -> tenure confirmed & TransferMaterial unlocks!
    let b_spec = builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, "smelter-rt-2").unwrap();
    let build_ticks = b_spec.build_time_ticks;
    world.submit_action(Action::BuildFactory {
        builder_agent_id: rec_b.agent_id.clone(),
        site_id: "site-rt-2".into(),
        spec: b_spec,
    });
    for _ in 0..=build_ticks {
        world.step().unwrap();
    }
    assert!(world.state.factories.contains_key("smelter-rt-2"));
    // Even if Pioneer B later recycles smelter-rt-2, tenure remains permanently confirmed!
    world.submit_action(Action::RecycleFactory {
        operator_agent_id: rec_b.agent_id.clone(),
        factory_id: "smelter-rt-2".into(),
    });
    world.step().unwrap();
    assert!(world.state.retired_factory_ids.contains("smelter-rt-2"));
    world.submit_action(Action::TransferMaterial {
        requester_agent_id: rec_b.agent_id.clone(),
        from_ledger: MaterialLedgerId::agent(&rec_b.agent_id),
        to_ledger: MaterialLedgerId::site("site-rt-2"),
        kind: "iron_ore".into(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    });
    world.step().unwrap();
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-rt-2"), "iron_ore"),
        4
    );

    // Rotate Pioneer A's owner generation AND place Pioneer A in blocked_agents before expiry:
    // system 300-tick reclamation must still reclaim slot-rt-1 cleanly!
    world
        .install_capability_agent_identity(&rec_a.agent_id, &rec_a.owner_binding, 2)
        .unwrap();
    world
        .state
        .gameplay_policy
        .blocked_agents
        .push(rec_a.agent_id.clone());

    // Advance past 300-tick lease deadline: Pioneer A's unbuilt slot-rt-1 is autonomously reclaimed,
    // while Pioneer B's built-then-recycled slot-rt-2 is preserved and never re-offered!
    for _ in 0..=ORDINARY_STARTER_PIONEER_LEASE_TICKS {
        world.step().unwrap();
    }
    let public_status = world.ordinary_starter_status(None);
    assert_eq!(
        public_status.offers[ORDINARY_STARTER_PROFILE_ID].available_slots,
        vec!["slot-rt-1".to_string()]
    );
    assert_eq!(
        world
            .agent_resource_balance(&rec_a.agent_id, ResourceKind::Electricity)
            .unwrap(),
        0
    );
    assert_eq!(
        world
            .agent_resource_balance(sup, ResourceKind::Electricity)
            .unwrap(),
        total_sup_pwr / 2
    );
    // Once Pioneer A's active participant generation is reconciled and block lifted,
    // their owner eligibility is restored and reclaimed claim is hidden.
    world
        .install_capability_agent_identity(&rec_a.agent_id, &rec_a.owner_binding, 1)
        .unwrap();
    world.state.gameplay_policy.blocked_agents.clear();
    let status_a = world.ordinary_starter_status(Some(&rec_a.agent_id));
    assert!(status_a.claim.is_none());
    assert!(status_a.eligible);
    let status_b = world.ordinary_starter_status(Some(&rec_b.agent_id));
    assert!(status_b.claim.is_some());
}

fn assert_ordinary_starter_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
