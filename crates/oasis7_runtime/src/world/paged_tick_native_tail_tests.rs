use super::super::super::super::{
    economic_contracts::tests as contracts, recipe::tests::recipe_fifo_source,
};
use super::*;

pub(super) fn compare(source: World, check: impl FnOnce(&World, &[crate::WorldEvent])) {
    let begin = source.journal.events.len();
    let mut hot = source.clone();
    hot.step_with_modules(&mut NoModule).unwrap();
    let expected = &hot.journal.events[begin..];
    check(&hot, expected);
    let root = hot.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let fifo = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("fifo"));
        let economy = fifo
            .settle_economy(worker, MAX, |_| Ok(()))
            .unwrap_or_else(|_| panic!("economy"));
        let mut count = economy.economy + economy.transits;
        let rules = economy
            .settle_world_rules(worker, MAX)
            .unwrap_or_else(|_| panic!("system WorldRule"));
        count += rules.emitted;
        let gameplay = rules
            .settle_builtin_gameplay(worker, MAX)
            .unwrap_or_else(|_| panic!("gameplay"));
        count += gameplay.emitted;
        let org = gameplay
            .settle_organization(worker, MAX)
            .unwrap_or_else(|e| match e {
                super::super::epochs::TailError::Organization(error) => {
                    panic!("organization {error:?}")
                }
                super::super::epochs::TailError::Route(_) => panic!("organization post event"),
            });
        count += org.closes + org.continuity;
        assert!(count <= expected.len());
        super::super::super::super::state_root::EXPECTED_PREFIX.with(|v| {
            v.replace(Some(serde_json::to_vec(&hot.state).unwrap()));
        });
        let mut done = org.settle_epochs(worker, MAX).unwrap_or_else(|e| match e {
            EventRouteFailure::Fatal(error) => panic!("epoch projection: {error:?}"),
            _ => panic!("epoch event routing"),
        });
        assert_eq!(&*done.consensus, hot.tick_consensus_records.last().unwrap());
        let frame = &mut done.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), expected.len());
        for (index, event) in expected.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}
#[test]
fn paid_deadline_preserves_latest_counterparty_and_debits_reputation_once() {
    let accepted_cases: &[bool] = if cfg!(feature = "test_tier_full") {
        &[false, true]
    } else {
        &[true]
    };
    for &accepted in accepted_cases {
        let kind = ResourceKind::Electricity;
        let mut world = contracts::world(kind);
        world.submit_action(contracts::open(kind));
        world.step_with_modules(&mut NoModule).unwrap();
        assert_eq!(world.state.economic_contracts.len(), 1);
        world.state.time = 14;
        if accepted {
            world.submit_action(contracts::accept());
        }
        compare(world, |w, events| {
            let receipts = events
                .iter()
                .filter(|e| {
                    matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::EconomicContractExpired { .. })
                    )
                })
                .count();
            assert_eq!(receipts, 1);
            assert!(
                w.state
                    .economic_contracts
                    .values()
                    .all(|row| row.status == crate::EconomicContractStatus::Expired)
            );
        });
    }
}

#[test]
fn due_recipe_settles_once_and_keeps_history_across_ticks() {
    let (mut world, _, _, [_, start, _]) = recipe_fifo_source();
    world.state.world_rules = None;
    let id = world.submit_action(start);
    world.step_with_modules(&mut NoModule).unwrap();
    world.state.time = world.state.pending_recipe_jobs[&id].ready_at - 1;
    assert!(world.state.world_rules.is_none());
    if cfg!(feature = "test_tier_full") {
        let mut with_rules = world.clone();
        with_rules.state.world_rules = Some(Default::default());
        compare(with_rules, |hot, _| {
            assert!(hot.state.world_rules.is_some());
            assert!(hot.state.settled_recipe_job_ids.contains(&id));
        });
    }
    compare(world.clone(), |hot, _| {
        assert!(hot.state.world_rules.is_none());
        assert!(hot.state.settled_recipe_job_ids.contains(&id));
        assert!(!hot.state.pending_recipe_jobs.contains_key(&id));
        assert!(hot.state.recipe_completion_receipts.contains_key(&id));
    });
    world.step_with_modules(&mut NoModule).unwrap();
    let history = world.state.industry_settlement_orders.clone();
    compare(world, |hot, _| {
        assert_eq!(hot.state.industry_settlement_orders, history)
    });
}

#[test]
fn system_order_progress_uses_same_tick_reservation() {
    use crate::world_rules::tests::industrial_fixture::industrial_fixture;
    use oasis7_agent_api::world_action::WorldRuleCommandV1 as Cmd;
    let mut source = World::new_with_state(industrial_fixture());
    source.chain_resource_manifest.world_id = "assembly".into();
    source.chain_resource_manifest.chain_id = "native".into();
    source.chain_resource_manifest.genesis_ref = Some("genesis".into());
    source.state.time = 9;
    let binding = source.world_rule_binding().unwrap();
    let quote = source
        .state
        .agent_manufacturing_quote_with_binding("owner", "assembly", 10, Some(&binding))
        .unwrap();
    source.submit_action(Action::WorldRule {
        actor_id: "owner".into(),
        request_id: "reserve".into(),
        command: Cmd::ConfirmAgentOrder {
            factory_id: "assembly".into(),
            quoted_at: 10,
            quote_digest: quote.quote_digest,
        },
    });
    compare(source, |_, events| {
        assert!(events.iter().any(|e| matches!(
            &e.body,
            WorldEventBody::Domain(DomainEvent::WorldRuleCommitted {
                action_id: 0,
                command: Cmd::AdvanceAgentOrder { .. },
                ..
            })
        )))
    });
}
#[test]
fn short_settlement_capacity_never_exposes_a_later_phase() {
    let (mut world, _, _, [_, start, _]) = recipe_fifo_source();
    let id = world.submit_action(start);
    world.step_with_modules(&mut NoModule).unwrap();
    world.state.time = world.state.pending_recipe_jobs[&id].ready_at - 1;
    with_phase(world, no_stop, |phase, worker| {
        let fifo = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("fifo"));
        assert!(fifo.settle_economy(worker, 1, |_| Ok(())).is_err());
    });
}

#[test]
fn due_material_arrival_normalizes_legacy_balances_before_consensus() {
    use super::super::super::super::material_transit::tests::{fixture, transfer};
    let mut world = fixture();
    let id = world.submit_action(transfer(
        MaterialLedgerId::site("target"),
        100,
        Some("a-route"),
        false,
    ));
    world.step_with_modules(&mut NoModule).unwrap();
    world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    world.state.materials.insert("legacy".into(), 37);
    world.state.time = world.state.pending_material_transits[&id].ready_at - 1;
    compare(world, |hot, _| {
        assert_eq!(
            hot.state.material_ledgers[&MaterialLedgerId::World]["legacy"],
            37
        );
        assert!(hot.state.logistics_settlement_receipts.contains_key(&id));
        assert!(!hot.state.pending_material_transits.contains_key(&id));
        assert_eq!(
            hot.state.material_ledgers[&MaterialLedgerId::World],
            hot.state.materials
        );
    });
}

#[cfg(all(feature = "wasmtime", feature = "test_tier_full"))]
#[test]
fn observation_hashes_the_current_private_prefix_and_escrow_closes_passively() {
    let (mut world, authorize) = crate::world_rules::emergency_authorize_fixture();
    world.state.time = 899;
    let supply = &world.state.world_rules.as_ref().unwrap().emergency_supply;
    let count = supply.observations.len();
    let power = world
        .agent_resource_balance("owner", ResourceKind::Electricity)
        .unwrap();
    world.submit_action(authorize);
    compare(world.clone(), |hot, _| {
        let supply = &hot.state.world_rules.as_ref().unwrap().emergency_supply;
        assert_eq!(supply.observations.len(), count + 1);
        assert_eq!(
            hot.agent_resource_balance("owner", ResourceKind::Electricity)
                .unwrap(),
            power - 9
        );
    });
    world.step_with_modules(&mut NoModule).unwrap();
    let active = world.state.agents["owner"].last_active;
    world.state.time = 1499;
    compare(world, |hot, _| {
        assert!(
            hot.state
                .world_rules
                .as_ref()
                .unwrap()
                .emergency_supply
                .authorizations
                .values()
                .all(|a| !a.active)
        );
        assert_eq!(hot.state.agents["owner"].last_active, active);
        assert_eq!(
            hot.agent_resource_balance("owner", ResourceKind::Electricity)
                .unwrap(),
            power
        );
    });
}

#[test]
fn emergency_power_is_bound_to_the_completion_world_even_after_restore() {
    let (mut world, _, _, [_, start, _]) = recipe_fifo_source();
    world.chain_resource_manifest.world_id = "recipe".into();
    world.chain_resource_manifest.chain_id = "native".into();
    world.chain_resource_manifest.genesis_ref = Some("original".into());
    let id = world.submit_action(start);
    world.step_with_modules(&mut NoModule).unwrap();
    let binding = world.world_rule_binding().unwrap();
    let job = world.state.pending_recipe_jobs.get_mut(&id).unwrap();
    job.emergency_power_world_binding = Some(binding);
    world.state.time = job.ready_at - 1;
    compare(world.clone(), |hot, _| {
        assert!(hot.state.settled_recipe_job_ids.contains(&id))
    });
    for genesis in [None, Some("rebound".to_owned())] {
        world.chain_resource_manifest.genesis_ref = genesis;
        let mut hot = world.clone();
        let expected = hot.step_with_modules(&mut NoModule).unwrap_err();
        assert_eq!(
            expected,
            crate::world_rules::invalid("essential_recipe_world_binding_mismatch")
        );
        assert_eq!(hot.state, world.state);
        assert_eq!(hot.journal, world.journal);
        with_phase(world.clone(), no_stop, |phase, worker| {
            let control = phase.frame.control;
            let fifo = phase
                .drain_native_fifo(worker, MAX)
                .unwrap_or_else(|_| panic!("fifo"));
            match fifo.settle_economy(worker, MAX, |_| Ok(())) {
                Err(NativeBuildFifoFailure::Event(EventRouteFailure::Fatal(
                    PagedActionError::Effects(error),
                ))) => assert_eq!(error.world_error(), Some(&expected)),
                _ => panic!("expected world binding failure"),
            }
            assert_aborted(control);
        });
    }
}

#[test]
fn paid_tick_matches_hot_for_site_beacon_fifo_expiry_and_governed_conflict_war() {
    use oasis7_agent_api::conflict_logistics::ConflictSettlementProfileV1;
    use oasis7_agent_api::spatial_beacon::{
        CrisisInstanceV2, CrisisRuleModifier, EscrowBeaconSide, EscrowSettlementCurrency,
        FragmentMaterialKind, SiteBeaconCommandV1, SiteFragmentEnvironmentBindingV1,
        SpatialCrisisAnchor, encode_site_beacon_body_action,
    };
    use oasis7_agent_api::world_action::{
        AgentLocationAuthorityV1, FactorySiteAuthorityV1, GeoPos, LocationAnchorV1,
    };
    use oasis7_agent_api::world_geometry::ChunkCoord;

    let mut world = World::new();
    for id in ["maker", "taker", "def"] {
        world.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    world.step_with_modules(&mut NoModule).unwrap();
    for id in ["maker", "taker", "def"] {
        world
            .set_agent_resource_balance(id, ResourceKind::Electricity, 200)
            .unwrap();
        world
            .set_agent_resource_balance(id, ResourceKind::Data, 100)
            .unwrap();
        world
            .state
            .apply_domain_event(
                &DomainEvent::AgentLocationAuthorityUpdated {
                    authority: AgentLocationAuthorityV1 {
                        agent_id: id.into(),
                        location_id: "loc-depot".into(),
                        active: true,
                        authority_revision: 1,
                        effective_at: 0,
                        source_module_id: None,
                    },
                },
                world.state.time,
            )
            .unwrap();
    }
    world
        .state
        .apply_domain_event(
            &DomainEvent::LocationAnchorUpdated {
                anchor: LocationAnchorV1 {
                    location_id: "loc-depot".into(),
                    anchor_pos: Some(GeoPos::new(0, 0, 0)),
                    active: true,
                    authority_revision: 1,
                    effective_at: 0,
                    source_module_id: None,
                },
            },
            world.state.time,
        )
        .unwrap();
    world
        .state
        .apply_domain_event(
            &DomainEvent::FactorySiteAuthorityUpdated {
                authority: FactorySiteAuthorityV1 {
                    site_id: "site-depot".into(),
                    location_id: "loc-depot".into(),
                    owner_agent_id: "maker".into(),
                    authorized_agent_ids: vec!["taker".into(), "def".into()],
                    chunk_ready: true,
                    active: true,
                    authority_revision: 1,
                    registered_at: 0,
                    source_module_id: None,
                },
            },
            world.state.time,
        )
        .unwrap();
    world
        .bind_site_fragment_environment(SiteFragmentEnvironmentBindingV1 {
            site_id: "site-depot".into(),
            location_id: "loc-depot".into(),
            chunk_coord: ChunkCoord { x: 0, y: 0, z: 0 },
            material: FragmentMaterialKind::Metal,
            fragment_id: None,
            is_micro_depot: true,
            manifest_version: 1,
        })
        .unwrap();
    let depot = MaterialLedgerId::site("site-depot");
    world
        .set_ledger_material_balance(depot.clone(), "hardware_part", 20)
        .unwrap();
    let now = world.state.time;
    world
        .register_spatial_crisis_v2(
            CrisisInstanceV2::new_checked(
                "crisis-paid-tail",
                "solar_storm",
                2,
                SpatialCrisisAnchor::Chunk(ChunkCoord { x: 0, y: 0, z: 0 }),
                now,
                1,
                now + 1,
                now + 4,
                CrisisRuleModifier::default(),
                now,
            )
            .unwrap(),
        )
        .unwrap();

    // Step 1: Paid FIFO PostSiteBeacon x2 (one to fulfill, one to expire)
    world.submit_action(
        encode_site_beacon_body_action(
            "maker",
            &SiteBeaconCommandV1::PostSiteBeacon {
                request_id: "req-post-1".into(),
                beacon_id: "b-fill".into(),
                site_id: "site-depot".into(),
                maker_material_ledger: depot.clone(),
                side: EscrowBeaconSide::SellMaterial,
                material_kind: "hardware_part".into(),
                qty: 4,
                settlement_currency: EscrowSettlementCurrency::Electricity,
                unit_price_electricity_or_oc: 5,
                expires_at_tick: now + 5,
            },
        )
        .unwrap(),
    );
    world.submit_action(
        encode_site_beacon_body_action(
            "maker",
            &SiteBeaconCommandV1::PostSiteBeacon {
                request_id: "req-post-2".into(),
                beacon_id: "b-exp".into(),
                site_id: "site-depot".into(),
                maker_material_ledger: depot.clone(),
                side: EscrowBeaconSide::SellMaterial,
                material_kind: "hardware_part".into(),
                qty: 3,
                settlement_currency: EscrowSettlementCurrency::Electricity,
                unit_price_electricity_or_oc: 5,
                expires_at_tick: now + 2,
            },
        )
        .unwrap(),
    );
    compare(world.clone(), |hot, _| {
        assert_eq!(hot.ledger_material_balance(&depot, "hardware_part"), 13);
        assert_eq!(
            hot.state.spatial_beacon_registry().unwrap().crises["crisis-paid-tail"].status,
            oasis7_agent_api::spatial_beacon::SpatialCrisisStatus::Active
        );
    });
    world.step_with_modules(&mut NoModule).unwrap();

    // Step 2: Paid FIFO FulfillSiteBeacon + Paid Tick expire_due_site_beacons at now + 2
    world.submit_action(
        encode_site_beacon_body_action(
            "taker",
            &SiteBeaconCommandV1::FulfillSiteBeacon {
                request_id: "req-fill-1".into(),
                site_id: "site-depot".into(),
                beacon_id: "b-fill".into(),
                expected_revision: 1,
                taker_material_ledger: depot.clone(),
            },
        )
        .unwrap(),
    );
    compare(world.clone(), |hot, _| {
        assert_eq!(
            hot.site_beacon_fulfilled_receipts_for_party("taker").len(),
            1
        );
        assert_eq!(hot.ledger_material_balance(&depot, "hardware_part"), 20);
        assert!(
            hot.state
                .spatial_beacon_registry()
                .unwrap()
                .site_beacons
                .get("site-depot")
                .is_none_or(Vec::is_empty)
        );
    });
    world.step_with_modules(&mut NoModule).unwrap();

    // Step 3: Paid Tick governed conflict war settlement (supply-starved aggressor loses despite larger roster)
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "maker".into(),
        alliance_id: "agg".into(),
        members: vec!["maker".into(), "taker".into()],
        charter: "agg".into(),
    });
    world.submit_action(Action::FormAlliance {
        proposer_agent_id: "def".into(),
        alliance_id: "def-all".into(),
        members: vec!["def".into()],
        charter: "def".into(),
    });
    world.step_with_modules(&mut NoModule).unwrap();
    world.submit_action(Action::DeclareWar {
        initiator_agent_id: "maker".into(),
        war_id: "war-gov-paid".into(),
        aggressor_alliance_id: "agg".into(),
        defender_alliance_id: "def-all".into(),
        objective: "checkpoint".into(),
        intensity: 1,
    });
    world.step_with_modules(&mut NoModule).unwrap();
    world
        .set_versioned_conflict_settlement_profile(
            ConflictSettlementProfileV1::CheckpointLogisticsV1,
        )
        .unwrap();
    world
        .open_governed_conflict_for_war(
            "war-gov-paid",
            "branch-main",
            1,
            &["site-depot".to_string()],
            10,
        )
        .unwrap();
    let due_tick = world.state.wars["war-gov-paid"].declared_at
        + world.state.wars["war-gov-paid"].max_duration_ticks;
    world.state.time = due_tick - 1;
    compare(world, |hot, events| {
        assert!(events.iter().any(|ev| matches!(
            &ev.body,
            WorldEventBody::Domain(DomainEvent::WarConcluded {
                war_id,
                winner_alliance_id,
                summary,
                ..
            }) if war_id == "war-gov-paid"
                && winner_alliance_id == "def-all"
                && summary.contains("defender_holds_status_quo")
        )));
        assert!(!hot.state.wars["war-gov-paid"].active);
    });
}
