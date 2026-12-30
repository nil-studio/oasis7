use super::super::*;
use crate::world::participant_tests::{fixture, policy, request};
use crate::{
    EconomicContractFulfillmentKind::AtomicExchange, FactoryConstructionPowerMode::StartOnlySink,
    FactoryConstructionPowerProfileV1, FactoryProfileV1, FactorySiteAuthorityV1, LocationAnchorV1,
};
use oasis7_agent_api::world_quote::builtin_factory_spec;

#[test]
fn ordinary_starter_runtime_escrow_blocks_prebuild_exports_and_reclaims_after_300_ticks() {
    check_lease_reclamation(false);
}

#[test]
fn ordinary_starter_revoked_lease_releases_slot_after_300_ticks() {
    check_lease_reclamation(true);
}

// Each case advances a real world for the full lease. Running the two clocks
// serially in a single test can exceed the fast suite's per-test timeout.
fn check_lease_reclamation(revoked: bool) {
    let mut world = fixture();
    world
        .install_private_participant_fixture_policy(policy())
        .unwrap();
    let (oa, aa) = request("pioneer-a", "reg-a");
    let rec_a = world
        .apply_participant_registration(&oa, &aa, "main", 0)
        .unwrap();
    let (ob, ab) = request("pioneer-b", "reg-b");
    let rec_b = world
        .apply_participant_registration(&ob, &ab, "main", 0)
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
            let s = builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, fid).unwrap();
            world
                .upsert_factory_profile(FactoryProfileV1 {
                    factory_id: fid.clone(),
                    tier: s.tier,
                    recipe_slots: s.recipe_slots,
                    tags: s.tags,
                })
                .unwrap();
            world
                .set_factory_construction_power_profile(FactoryConstructionPowerProfileV1 {
                    factory_id: fid.clone(),
                    factory_kind: ORDINARY_STARTER_FACTORY_KIND.into(),
                    source_module_id: None,
                    electricity_amount: 10,
                    mode: StartOnlySink,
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

    for (rec, slot_id) in [(&rec_a, "slot-rt-1"), (&rec_b, "slot-rt-2")] {
        let cmd = OrdinaryStarterCommandV1::Claim {
            offer_id: offer.offer_id.clone(),
            offer_revision: offer.revision,
            slot_id: slot_id.into(),
            offer_digest: digest.clone(),
            owner_binding: rec.owner_binding.clone(),
            owner_generation: rec.owner_generation.0,
        };
        world.submit_action(Action::WorldRule {
            actor_id: rec.agent_id.clone(),
            request_id: format!("starter-reclaim:user-{slot_id}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(cmd),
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
    assert!(!world.state.world_rules.as_ref().is_some_and(|r| {
        r.requests
            .values()
            .any(|row| row.request_id == "same-tick-second-rule")
    }));

    let xfer = |actor: &str, site: &str| Action::TransferMaterial {
        requester_agent_id: actor.into(),
        from_ledger: MaterialLedgerId::agent(actor),
        to_ledger: MaterialLedgerId::site(site),
        kind: "iron_ore".into(),
        amount: 4,
        distance_km: 0,
        priority: None,
        route_id: None,
        route_ids: Vec::new(),
        auto_reroute: false,
    };
    let wrong_spec =
        builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, "other-smelter-rt-1").unwrap();
    for act in [
        xfer(&rec_a.agent_id, "site-rt-1"),
        Action::BuildFactory {
            builder_agent_id: rec_a.agent_id.clone(),
            site_id: "site-rt-1".into(),
            spec: wrong_spec,
        },
        Action::CollectData {
            collector_agent_id: rec_a.agent_id.clone(),
            electricity_cost: 5,
            data_amount: 5,
        },
        Action::EmitResourceTransfer {
            from_agent_id: rec_a.agent_id.clone(),
            to_agent_id: rec_b.agent_id.clone(),
            kind: ResourceKind::Electricity,
            amount: 10,
        },
        Action::OpenEconomicContract {
            creator_agent_id: rec_a.agent_id.clone(),
            contract_id: "escrow-contract-1".into(),
            counterparty_agent_id: rec_b.agent_id.clone(),
            fulfillment_kind: AtomicExchange,
            settlement_kind: ResourceKind::Electricity,
            settlement_amount: 10,
            reputation_stake: 1,
            expires_at: world.state.time + 100,
            description: "escrow drain attempt".into(),
        },
    ] {
        world.submit_action(act);
    }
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
    world.submit_action(Action::RecycleFactory {
        operator_agent_id: rec_b.agent_id.clone(),
        factory_id: "smelter-rt-2".into(),
    });
    world.step().unwrap();
    assert!(world.state.retired_factory_ids.contains("smelter-rt-2"));
    world.submit_action(xfer(&rec_b.agent_id, "site-rt-2"));
    world.step().unwrap();
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::site("site-rt-2"), "iron_ore"),
        4
    );

    if revoked {
        world
            .install_capability_agent_identity(&rec_a.agent_id, &rec_a.owner_binding, 2)
            .unwrap();
        world
            .state
            .gameplay_policy
            .blocked_agents
            .push(rec_a.agent_id.clone());
    }
    for _ in 0..=ORDINARY_STARTER_PIONEER_LEASE_TICKS {
        world.step().unwrap();
    }
    let pub_st = world.ordinary_starter_status(None);
    assert_eq!(
        pub_st.offers[ORDINARY_STARTER_PROFILE_ID].available_slots,
        vec!["slot-rt-1".to_string()]
    );
    if revoked {
        // A blocked participant need not be eligible for a new lease.
        return;
    }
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

    let status_a = world.ordinary_starter_status(Some(&rec_a.agent_id));
    assert!(status_a.claim.is_none() && status_a.eligible);
    assert!(
        world
            .ordinary_starter_status(Some(&rec_b.agent_id))
            .claim
            .is_some()
    );
}
