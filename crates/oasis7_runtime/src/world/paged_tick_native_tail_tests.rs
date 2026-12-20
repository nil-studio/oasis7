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

fn j<T: serde::de::DeserializeOwned>(s: &str) -> T {
    serde_json::from_str(s).unwrap()
}
#[test]
fn paid_tick_matches_hot_for_site_beacon_fifo_expiry_and_governed_conflict_war() {
    use oasis7_agent_api::spatial_beacon::*;
    let (mut w, el, da) = (World::new(), ResourceKind::Electricity, ResourceKind::Data);
    w.upsert_material_profile(j(r#"{"kind":"hardware_part","tier":2,"category":"component","stack_limit":500,"transport_loss_class":"low","decay_bps_per_tick":0,"default_priority":"standard"}"#)).unwrap();
    for id in ["maker", "taker", "def", "roam", "noanc"] {
        w.submit_action(j(&format!(r#"{{"type":"RegisterAgent","data":{{"agent_id":"{id}","pos":{{"x_cm":0,"y_cm":0,"z_cm":0}}}}}}"#)));
    }
    w.step_with_modules(&mut NoModule).unwrap();
    let anc =
        r#"{"location_id":"loc-depot","active":true,"authority_revision":1,"effective_at":0}"#;
    w.set_location_anchor(j(anc)).unwrap();
    for id in ["maker", "taker", "def"] {
        w.set_agent_resource_balance(id, el, 200).unwrap();
        w.set_agent_resource_balance(id, da, 100).unwrap();
        w.set_agent_location_authority(j(&format!(r#"{{"agent_id":"{id}","location_id":"loc-depot","active":true,"authority_revision":1,"effective_at":0}}"#))).unwrap();
    }
    w.set_factory_site_authority(j(r#"{"site_id":"site-depot","location_id":"loc-depot","owner_agent_id":"maker","authorized_agent_ids":[],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}"#)).unwrap();
    w.bind_site_fragment_environment(j(r#"{"site_id":"site-depot","location_id":"loc-depot","chunk_coord":{"x":0,"y":0,"z":0},"material":"metal","is_micro_depot":true,"manifest_version":1}"#)).unwrap();
    let (depot, now) = (MaterialLedgerId::site("site-depot"), w.state.time);
    w.set_ledger_material_balance(depot.clone(), "hardware_part", 20)
        .unwrap();
    w.register_spatial_crisis_v2(j(&format!(r#"{{"crisis_id":"c-paid","kind":"storm","severity":2,"anchor":{{"anchor_kind":"chunk","target":{{"x":0,"y":0,"z":0}}}},"forecast_tick":{now},"min_lead_ticks":1,"active_from_tick":{},"active_until_tick":{},"modifier":{{"route_loss_multiplier_bps":10000,"route_loss_surcharge_bps_per_km":0,"power_attenuation_bps":0,"ambient_wear_multiplier_bps":10000}},"status":"forecast"}}"#, now + 1, now + 4))).unwrap();
    let na = r#"{"agent_id":"noanc","location_id":"loc-missing","active":true,"authority_revision":1,"effective_at":0}"#;
    let ns = r#"{"site_id":"site-noanc","location_id":"loc-missing","owner_agent_id":"noanc","authorized_agent_ids":[],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}"#;
    w.state
        .agent_location_authorities
        .insert("noanc".into(), j(na));
    w.state
        .factory_site_authorities
        .insert("site-noanc".into(), j(ns));
    w.set_ledger_material_balance(MaterialLedgerId::site("site-noanc"), "hardware_part", 5)
        .unwrap();
    for (a, req, bid, s, qty, exp) in [
        ("maker", "rp1", "b-fill", "site-depot", 4, now + 5),
        ("maker", "rp2", "b-exp", "site-depot", 3, now + 2),
        ("noanc", "rp-na", "b-noanc", "site-noanc", 2, now + 5),
    ] {
        let cmd: SiteBeaconCommandV1 = j(&format!(
            r#"{{"op":"post_site_beacon","request_id":"{req}","beacon_id":"{bid}","site_id":"{s}","maker_material_ledger":"site:{s}","side":"sell_material","material_kind":"hardware_part","qty":{qty},"settlement_currency":"electricity","unit_price_electricity_or_oc":5,"expires_at_tick":{exp}}}"#
        ));
        w.submit_action(encode_site_beacon_body_action(a, &cmd));
    }
    compare(w.clone(), |hot, _| {
        let reg = hot.state.spatial_beacon_registry().unwrap();
        assert!(!reg.beacons_by_id.contains_key("b-noanc"));
        let dp = hot.ledger_material_balance(&depot, "hardware_part");
        let st = reg.spatial_crises_v2["c-paid"].status;
        assert_eq!((dp, st), (13, SpatialCrisisStatusV2::Active));
    });
    w.step_with_modules(&mut NoModule).unwrap();
    w.set_agent_resource_balance("roam", el, 200).unwrap();
    w.set_ledger_material_balance(MaterialLedgerId::agent("roam"), "hardware_part", 50)
        .unwrap();
    w.register_spatial_crisis_v2(j(r#"{"crisis_id":"c-mv","kind":"storm","severity":2,"anchor":{"anchor_kind":"chunk","target":{"x":3,"y":0,"z":0}},"forecast_tick":0,"min_lead_ticks":1,"active_from_tick":1,"active_until_tick":99,"modifier":{"route_loss_multiplier_bps":20000,"route_loss_surcharge_bps_per_km":150,"power_attenuation_bps":0,"ambient_wear_multiplier_bps":10000},"status":"active"}"#)).unwrap();
    let rx = 3 * oasis7_agent_api::world_geometry::CHUNK_SIZE_X_CM + 500;
    w.submit_action(j(&format!(r#"{{"type":"MoveAgent","data":{{"agent_id":"roam","to":{{"x_cm":{rx},"y_cm":0,"z_cm":0}}}}}}"#)));
    w.submit_action(j(r#"{"type":"TransferMaterial","data":{"requester_agent_id":"roam","from_ledger":"agent:roam","to_ledger":"agent:def","kind":"hardware_part","amount":50,"distance_km":10,"route_ids":[],"auto_reroute":false}}"#));
    let dup: SiteBeaconCommandV1 = j(&format!(
        r#"{{"op":"post_site_beacon","request_id":"rp1","beacon_id":"b-fill","site_id":"site-depot","maker_material_ledger":"site:site-depot","side":"sell_material","material_kind":"hardware_part","qty":4,"settlement_currency":"electricity","unit_price_electricity_or_oc":5,"expires_at_tick":{}}}"#,
        now + 5
    ));
    let cust = serde_json::to_string(&escrow_beacon_material_custody_ledger(
        "site-depot",
        "b-fill",
    ))
    .unwrap();
    w.submit_action(j(&format!(r#"{{"type":"TransferMaterial","data":{{"requester_agent_id":"maker","from_ledger":{cust},"to_ledger":"agent:maker","kind":"hardware_part","amount":2,"distance_km":0,"route_ids":[],"auto_reroute":false}}}}"#)));
    w.submit_action(encode_site_beacon_body_action("maker", &dup));
    for (actor, req) in [("taker", "rf1"), ("def", "rf-stale")] {
        let cmd: SiteBeaconCommandV1 = j(&format!(
            r#"{{"op":"fulfill_site_beacon","request_id":"{req}","site_id":"site-depot","beacon_id":"b-fill","taker_material_ledger":"agent:{actor}","expected_revision":1,"fill_qty":4}}"#
        ));
        w.submit_action(encode_site_beacon_body_action(actor, &cmd));
    }
    compare(w.clone(), |hot, _| {
        let fills = hot
            .state
            .site_beacon_fulfilled_receipts_for_party("taker")
            .len();
        let dp = hot.ledger_material_balance(&depot, "hardware_part");
        let tk = hot.ledger_material_balance(&MaterialLedgerId::agent("taker"), "hardware_part");
        let tr0 = hot.state.pending_material_transits.values().next().unwrap();
        let loss = tr0.loss_bps;
        let mk_bal =
            hot.ledger_material_balance(&MaterialLedgerId::agent("maker"), "hardware_part");
        assert!((fills, dp, tk, mk_bal) == (1, 16, 4, 0) && loss >= 150);
    });
}
#[test]
fn paid_tick_starter_claim_then_site_beacon_post_in_same_fifo_matches_hot() {
    use crate::{
        agent_cell::AgentCell,
        world::participant_tests::{fixture, policy, request},
    };
    use oasis7_agent_api::spatial_beacon::{SiteBeaconCommandV1, encode_site_beacon_body_action};
    use oasis7_agent_api::world_action::{
        GeoPos, ORDINARY_STARTER_FACTORY_KIND as KIND, OrdinaryStarterCommandV1 as Op,
        WorldRuleCommandV1 as Rule,
    };
    use oasis7_world_state::agent_state::AgentState;
    let mut w = fixture();
    let (owner, reg) = request("ordinary-account", "participant-registration");
    w.install_private_participant_fixture_policy(policy())
        .unwrap();
    let m = w
        .apply_participant_registration(&owner, &reg, "main", 0)
        .unwrap();
    let (a, pk) = (
        m.agent_id,
        serde_json::to_string(&m.owner_public_key).unwrap(),
    );
    let clm = format!(
        r#"{{"agent_id":"{a}","player_id":"{}","public_key":{pk},"amount":0,"claimed_at":0}}"#,
        m.owner_binding
    );
    w.state.starter_oc_claims.insert(a.clone(), j(&clm));
    for id in ["sup", "dst"] {
        let cell = AgentCell::new(AgentState::new(id, GeoPos::new(0, 0, 0)), 0);
        w.state.agents.insert(id.into(), cell);
    }
    let yard = r#"{"location_id":"yard","active":true,"authority_revision":1,"effective_at":0}"#;
    w.state.location_anchors.insert("yard".into(), j(yard));
    let spec = crate::builtin_factory_spec(KIND, "f0").unwrap();
    let tags = serde_json::to_string(&spec.tags).unwrap();
    let fp = format!(
        r#"{{"factory_id":"f0","tier":{},"recipe_slots":{},"tags":{tags}}}"#,
        spec.tier, spec.recipe_slots
    );
    w.state.factory_profiles.insert("f0".into(), j(&fp));
    w.state.factory_construction_power_profiles.insert("f0".into(), j(&format!(r#"{{"factory_id":"f0","factory_kind":"{KIND}","electricity_amount":10,"mode":"start_only_sink","authority_revision":1,"active":true}}"#)));
    w.state.factory_site_authorities.insert("site-0".into(), j(r#"{"site_id":"site-0","location_id":"yard","owner_agent_id":"sup","authorized_agent_ids":["sup"],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}"#));
    w.bind_site_fragment_environment(j(r#"{"site_id":"site-0","location_id":"yard","chunk_coord":{"x":5,"y":0,"z":0},"material":"metal","is_micro_depot":true,"manifest_version":1}"#)).unwrap();
    w.register_spatial_crisis_v2(j(r#"{"crisis_id":"c-clm","kind":"storm","severity":2,"anchor":{"anchor_kind":"chunk","target":{"x":5,"y":0,"z":0}},"forecast_tick":0,"min_lead_ticks":1,"active_from_tick":1,"active_until_tick":99,"modifier":{"route_loss_multiplier_bps":10000,"route_loss_surcharge_bps_per_km":200,"power_attenuation_bps":0,"ambient_wear_multiplier_bps":10000},"status":"forecast"}"#)).unwrap();
    let (mats, pwr, _) = w.state.ordinary_starter_package().unwrap();
    let mk = mats.keys().next().unwrap().clone();
    w.upsert_material_profile(j(&format!(r#"{{"kind":"{mk}","tier":1,"category":"component","stack_limit":1000,"transport_loss_class":"low","decay_bps_per_tick":0,"default_priority":"standard"}}"#))).unwrap();
    w.state
        .material_ledgers
        .insert(MaterialLedgerId::agent("sup"), mats);
    w.set_agent_resource_balance("sup", ResourceKind::Electricity, pwr + 10)
        .unwrap();
    w.set_agent_resource_balance(&a, ResourceKind::Electricity, 100)
        .unwrap();
    let bind = w.world_rule_binding().unwrap();
    let sl = [j(
        r#"{"slot_id":"s0","site_id":"site-0","factory_id":"f0"}"#,
    )];
    let offer = w
        .state
        .ordinary_starter_offer("starter-v1", "sup", &bind, &sl, 0)
        .unwrap();
    let od = oasis7_world_state::world_rules::ordinary_starter_offer_digest(&offer).unwrap();
    w.publish_ordinary_starter_offer(offer.clone()).unwrap();
    let op = Op::Claim {
        offer_id: offer.offer_id,
        offer_revision: offer.revision,
        slot_id: "s0".into(),
        offer_digest: od,
        owner_binding: m.owner_binding,
        owner_generation: m.owner_generation.0,
    };
    let command = Rule::OrdinaryStarter {
        command: Box::new(op),
    };
    w.submit_action(Action::WorldRule {
        actor_id: a.clone(),
        request_id: "c0".into(),
        command,
    });
    let cmd: SiteBeaconCommandV1 = j(&format!(
        r#"{{"op":"post_site_beacon","request_id":"rp-s","beacon_id":"b-same","site_id":"site-0","maker_material_ledger":"agent:{a}","side":"sell_material","material_kind":"{mk}","qty":1,"settlement_currency":"electricity","unit_price_electricity_or_oc":2,"expires_at_tick":10}}"#
    ));
    w.submit_action(encode_site_beacon_body_action(&a, &cmd));
    w.submit_action(j(&format!(r#"{{"type":"TransferMaterial","data":{{"requester_agent_id":"{a}","from_ledger":"agent:{a}","to_ledger":"agent:dst","kind":"{mk}","amount":1,"distance_km":2,"route_ids":[],"auto_reroute":false}}}}"#)));
    compare(w, |hot, _| {
        let reg = hot.state.spatial_beacon_registry().unwrap();
        let tr = hot.state.pending_material_transits.values().next().unwrap();
        assert!(reg.beacons_by_id.contains_key("b-same") && tr.loss_bps >= 200);
    });
}
#[test]
fn paid_tick_mining_admission_meters_registry_with_receipts_and_matches_hot() {
    use super::super::super::super::{
        build_factory::tests::with_frame, spatial_beacon::BudgetedSpatialPhysics as Phys,
    };
    use oasis7_agent_api::spatial_beacon::{
        M4_SPATIAL_BEACON_STATE_KEY as KEY, SiteBeaconPostedReceiptV1,
    };
    use std::cell::Cell;
    let put = |w: &mut World, b| _ = w.state.module_states.insert(KEY.into(), b);
    let (mut w, factory_id, builder_id, _) = recipe_fifo_source();
    let mut empty_reg = w.clone();
    put(&mut empty_reg, Vec::new());
    compare(empty_reg, |hot, _| {
        assert!(!hot.state.module_states[KEY].is_empty())
    });
    w.bind_site_fragment_environment(j(r#"{"site_id":"input","location_id":"loc-in","chunk_coord":{"x":0,"y":0,"z":0},"material":"metal","is_micro_depot":false,"manifest_version":1}"#)).unwrap();
    let mut reg = w.state.spatial_beacon_registry().unwrap();
    for i in 0..48 {
        let rcpt: SiteBeaconPostedReceiptV1 = j(&format!(
            r#"{{"receipt_id":"rcpt-{i}","request_id":"hist-{i}-{}","beacon_id":"bh-{i}","site_id":"s","location_id":"l","maker_owner_id":"m","maker_material_ledger":"site:s","side":"sell_material","material_kind":"hardware_part","posted_qty":2,"settlement_currency":"electricity","unit_price_electricity_or_oc":5,"locked_escrow_balance":2,"expires_at_tick":100,"revision":1,"posted_at_tick":0}}"#,
            "x".repeat(120)
        ));
        reg.post_receipts_by_request
            .insert(rcpt.request_id.clone(), rcpt);
    }
    put(&mut w, serde_cbor::to_vec(&reg).unwrap());
    let mut pw = w.clone();
    w.submit_action(j(&format!(r#"{{"type":"ScheduleRecipe","data":{{"requester_agent_id":"{builder_id}","factory_id":"{factory_id}","recipe_id":"miner.extract_iron_ore","plan":{{"accepted_batches":1,"consume":[{{"kind":"ore","amount":1}}],"produce":[{{"kind":"iron_ore","amount":100}}],"byproducts":[],"power_required":1,"duration_ticks":2}},"logistics_route_ids":[],"logistics_path_ids":[]}}}}"#)));
    compare(w.clone(), |_hot, events| {
        assert!(events.iter().any(|ev| matches!(&ev.body, crate::WorldEventBody::Domain(crate::DomainEvent::RecipeStarted { produce, .. }) if produce == &[crate::MaterialStack::new("iron_ore", 150)])));
    });
    let ps = &mut pw.state.factories.get_mut(factory_id).unwrap().spec;
    (ps.maintenance_per_tick, ps.tags) = (1, vec!["power".into(), "radiation".into()]);
    pw.register_spatial_crisis_v2(j(r#"{"crisis_id":"c-pwr","kind":"flare","severity":2,"anchor":{"anchor_kind":"chunk","target":{"x":0,"y":0,"z":0}},"forecast_tick":0,"min_lead_ticks":1,"active_from_tick":1,"active_until_tick":99,"modifier":{"route_loss_multiplier_bps":10000,"route_loss_surcharge_bps_per_km":0,"power_attenuation_bps":5000,"ambient_wear_multiplier_bps":10000},"status":"forecast"}"#)).unwrap();
    let stale = r#"{"crisis_id":"c-pwr","kind":"flare","severity":2,"anchor":{"anchor_kind":"chunk","target":{"x":0,"y":0,"z":0}},"forecast_tick":0,"min_lead_ticks":1,"active_from_tick":1,"active_until_tick":99,"modifier":{"route_loss_multiplier_bps":10000,"route_loss_surcharge_bps_per_km":0,"power_attenuation_bps":10000,"ambient_wear_multiplier_bps":10000},"status":"active"}"#;
    let mut pretty = serde_json::to_string_pretty(&pw.state.spatial_beacon_registry().unwrap())
        .unwrap()
        .replacen(r#""c-pwr":"#, &format!(r#""c-pwr": {stale}, "c-pwr":"#), 1);
    let uesc = |s: &str| s.bytes().map(|b| format!("\\u{b:04x}")).collect::<String>();
    for f in ["site_environments", "spatial_crises_v2"] {
        pretty = pretty.replacen(&format!("\"{f}\""), &format!("\"{}\"", uesc(f)), 1);
    }
    put(&mut pw, pretty.into_bytes());
    let el_k = ResourceKind::Electricity;
    pw.set_agent_resource_balance(builder_id, el_k, i64::MAX - 6)
        .unwrap();
    compare(pw, |hot, _| {
        assert_eq!(hot.agent_resource_balance(builder_id, el_k), Ok(i64::MAX))
    });
    let r0 = reg
        .post_receipts_by_request
        .values()
        .next()
        .unwrap()
        .clone();
    reg.post_receipts_by_request
        .insert(format!("hb-{}", "y".repeat(32_768)), r0);
    let mut icb = b"\xbf\x7f\x64site\x6d_environments\xff\xbf".to_vec();
    for (k, v) in &reg.site_environments {
        icb.extend(serde_cbor::to_vec(k).unwrap());
        icb.extend(serde_cbor::to_vec(v).unwrap());
    }
    icb.push(0xff);
    icb.extend(serde_cbor::to_vec(&"post_receipts_by_request").unwrap());
    icb.push(0xbf);
    for (k, v) in &reg.post_receipts_by_request {
        icb.extend(serde_cbor::to_vec(k).unwrap());
        icb.extend(serde_cbor::to_vec(v).unwrap());
    }
    icb.extend([0xff, 0xff]);
    for cb in [serde_cbor::to_vec(&reg).unwrap(), icb.clone()] {
        let mut hc = w.clone();
        put(&mut hc, cb);
        with_frame(hc, no_stop, |f, _| {
            let r = f.contribute(|c| Phys::decode_from_state(&f.base.state, false, 8_192, c));
            assert!(r.is_ok());
        });
    }
    let mut iw = w.clone();
    put(&mut iw, icb);
    compare(iw, |hot, _| {
        assert_eq!(
            hot.state
                .spatial_beacon_registry()
                .unwrap()
                .site_environments
                .len(),
            1
        )
    });
    let mut big = w.clone();
    big.bind_site_fragment_environment(j(&format!(r#"{{"site_id":"{}","location_id":"lb","chunk_coord":{{"x":1,"y":0,"z":0}},"material":"ice","is_micro_depot":false,"manifest_version":1}}"#, "s".repeat(20_000)))).unwrap();
    let (mut big_cb, breg) = (big.clone(), big.state.spatial_beacon_registry().unwrap());
    put(&mut big_cb, serde_cbor::to_vec(&breg).unwrap());
    let mut exp_many = w.clone();
    let mut mreg = exp_many.state.spatial_beacon_registry().unwrap();
    for i in 0..16 {
        mreg.beacons_by_id.insert(format!("be-{i}"), j(&format!(r#"{{"beacon_id":"be-{i}","site_id":"s-{i}","location_id":"l","maker_owner_id":"{builder_id}","maker_material_ledger":"site:input","side":"sell_material","material_kind":"iron_ore","initial_qty":1,"remaining_qty":1,"settlement_currency":"electricity","unit_price_electricity_or_oc":1,"locked_escrow_balance":0,"created_at_tick":0,"expires_at_tick":0,"revision":1,"status":"active"}}"#)));
    }
    put(&mut exp_many, mreg.encode_bytes());
    for (src, cap, lim, tail) in [
        (w.clone(), 256, usize::MAX, false),
        (w.clone(), MAX, 8, false),
        (big.clone(), 16_384, usize::MAX, false),
        (big_cb, 16_384, usize::MAX, false),
        (exp_many, MAX, 28, true),
        (big, 256, usize::MAX, true),
    ] {
        let (p, arm) = (Cell::new(0usize), Cell::new(false));
        let stop = || {
            arm.get() && {
                p.set(p.get() + 1);
                p.get() > lim
            }
        };
        with_frame(src, stop, |f, mem| {
            let (b, _) = (mem.used(), arm.set(true));
            let err = if tail {
                f.publish_spatial_beacon_tail(cap).is_err()
            } else {
                f.contribute(|c| Phys::decode_from_state(&f.base.state, false, cap, c))
                    .is_err()
            };
            assert!(err && mem.used() == b);
        });
    }
}

#[test]
fn paid_tick_governed_conflict_settlement_interleaves_with_legacy_wars_and_meters_cbor_and_cancels()
{
    use super::super::super::super::build_factory::tests::with_frame;
    use crate::world::spatial_beacon_conflict_runtime::CONFLICT_WINDOW_PROGRESS_STATE_KEY as PKEY;
    use oasis7_agent_api::{
        conflict_logistics::{
            CONFLICT_LOGISTICS_STATE_KEY as CKEY, ConflictSettlementProfileV1 as Prof,
        },
        world_action::GeoPos,
    };
    use std::{cell::Cell, collections::BTreeMap};

    let mut w = World::new();
    for id in ["a1", "a2", "d1", "d2", "l1", "l2"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    w.step_with_modules(&mut NoModule).unwrap();
    w.set_location_anchor(j(
        r#"{"location_id":"loc-cp","active":true,"authority_revision":1,"effective_at":0}"#,
    ))
    .unwrap();
    for id in ["a1", "a2", "d1", "d2", "l1", "l2"] {
        w.set_agent_resource_balance(id, ResourceKind::Electricity, 300)
            .unwrap();
        w.set_agent_resource_balance(id, ResourceKind::Data, 200)
            .unwrap();
        w.set_agent_location_authority(j(&format!(
            r#"{{"agent_id":"{id}","location_id":"loc-cp","active":true,"authority_revision":1,"effective_at":0}}"#
        )))
        .unwrap();
    }
    w.set_factory_site_authority(j(
        r#"{"site_id":"site-cp","location_id":"loc-cp","owner_agent_id":"d1","authorized_agent_ids":[],"chunk_ready":true,"active":true,"authority_revision":1,"registered_at":0}"#,
    ))
    .unwrap();
    for s in [
        r#"{"type":"FormAlliance","data":{"proposer_agent_id":"a1","alliance_id":"red","members":["a2"],"charter":"r"}}"#,
        r#"{"type":"FormAlliance","data":{"proposer_agent_id":"d1","alliance_id":"blue","members":["d2"],"charter":"b"}}"#,
        r#"{"type":"FormAlliance","data":{"proposer_agent_id":"l1","alliance_id":"leg","members":["l2"],"charter":"l"}}"#,
    ] {
        w.submit_action(j(s));
    }
    w.step_with_modules(&mut NoModule).unwrap();
    // Declare legacy war "war-a-legacy" (leg vs red) and governed war "war-b-gov" (red vs blue) on different alliances?
    // Wait: active war blocks overlapping alliances at DeclareWar admission, so use distinct 4th alliance "green" for war-a-legacy and also test war-0-gov < war-a-legacy!
    for id in ["g1", "g2"] {
        w.submit_action(Action::RegisterAgent {
            agent_id: id.into(),
            pos: GeoPos::new(0, 0, 0),
        });
    }
    w.step_with_modules(&mut NoModule).unwrap();
    for id in ["g1", "g2"] {
        w.set_agent_resource_balance(id, ResourceKind::Electricity, 300)
            .unwrap();
        w.set_agent_resource_balance(id, ResourceKind::Data, 200)
            .unwrap();
    }
    w.submit_action(j(
        r#"{"type":"FormAlliance","data":{"proposer_agent_id":"g1","alliance_id":"green","members":["g2"],"charter":"g"}}"#,
    ));
    w.step_with_modules(&mut NoModule).unwrap();
    w.submit_action(j(
        r#"{"type":"DeclareWar","data":{"initiator_agent_id":"l1","war_id":"war-a-legacy","aggressor_alliance_id":"leg","defender_alliance_id":"green","objective":"sec","intensity":1}}"#,
    ));
    w.submit_action(j(
        r#"{"type":"DeclareWar","data":{"initiator_agent_id":"a1","war_id":"war-b-gov","aggressor_alliance_id":"red","defender_alliance_id":"blue","objective":"cp","intensity":1}}"#,
    ));
    w.step_with_modules(&mut NoModule).unwrap();
    w.set_versioned_conflict_settlement_profile(Prof::CheckpointLogisticsV1)
        .unwrap();
    w.open_governed_conflict_for_war("war-b-gov", "branch-main", 1, &["site-cp".into()], 10)
        .unwrap();
    // Encode progress map as CBOR to prove CBOR parity across Hot and Paid-Tick.
    let mut pmap = BTreeMap::new();
    pmap.insert("war-b-gov".to_string(), w.state.time);
    w.state
        .module_states
        .insert(PKEY.into(), serde_cbor::to_vec(&pmap).unwrap());
    let due_time =
        w.state.wars["war-b-gov"].declared_at + w.state.wars["war-b-gov"].max_duration_ticks - 1;
    w.state.time = due_time;
    compare(w.clone(), |hot, events| {
        let concluded: Vec<&str> = events
            .iter()
            .filter_map(|ev| match &ev.body {
                WorldEventBody::Domain(DomainEvent::WarConcluded { war_id, .. }) => {
                    Some(war_id.as_str())
                }
                _ => None,
            })
            .collect();
        assert_eq!(concluded, vec!["war-a-legacy", "war-b-gov"]);
        assert_eq!(
            hot.state.wars["war-b-gov"].winner_alliance_id.as_deref(),
            Some("blue")
        );
    });
    // Malformed registry bytes must fall back to LegacyCoreDefer in both Hot and Paid-Tick.
    let mut malformed = w.clone();
    malformed
        .state
        .module_states
        .insert(CKEY.into(), b"{broken-json".to_vec());
    compare(malformed, |hot, _| {
        assert!(!hot.state.wars["war-b-gov"].active);
    });
    // Budget / cancellation check leaves zero leaked MemoryReservation.
    for (cap, lim) in [(256usize, usize::MAX), (MAX, 4usize)] {
        let (p, arm) = (Cell::new(0usize), Cell::new(false));
        let stop = || {
            arm.get() && {
                p.set(p.get() + 1);
                p.get() > lim
            }
        };
        with_frame(w.clone(), stop, |f, mem| {
            let b = mem.used();
            arm.set(true);
            assert!(f.publish_due_wars(cap).is_err() && mem.used() == b);
        });
    }
}
