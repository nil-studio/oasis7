use super::*;
#[test]
fn ordinary_starter_five_batch_survival_package_and_32_slot_completion_math() {
    let (_, leg) = fixture(32);
    assert_eq!([leg.input_batches as usize, leg.slots.len()], [2, 32]);
    assert_eq!(leg.recipe_electricity, 16);
    let (st, o) = fixture_with_batches(32, 5);
    for bad in [0, ORDINARY_STARTER_MAX_INPUT_BATCHES + 1] {
        assert_ordinary_starter_err(
            &st.ordinary_starter_package_for_batches(bad),
            "st.ordinary_starter_package_for_batches(bad)",
        );
    }
    assert_eq!([o.input_batches as i64, o.recipe_electricity], [5, 40]);
    assert_eq!(o.slots["slot-0"].construction_electricity, 10);
    let m = &o.materials;
    assert_eq!(
        [m["iron_ore"], m["carbon_fuel"], m["lubricant"]],
        [20, 5, 30]
    );

    let (mut d, ev) = completion_fixture_with_offer_batches(32, 5, 5);
    let bob_pwr = d.agents["bob"]
        .state
        .resources
        .get(ResourceKind::Electricity);
    assert_eq!(bob_pwr, 50);
    d.apply_domain_event(&ev, d.time).unwrap();
    d.route_domain_event(&ev);
    let key = ordinary_starter_owner_key(WORLD, "owner-alice").unwrap();
    let claims = &d.world_rules.as_ref().unwrap().ordinary_starter.claims;
    let first = claims[&key].first_production.as_ref().unwrap();
    assert_eq!(first.accepted_batches, 5);
    assert_eq!(first.produce, [MaterialStack::new("iron_ingot", 15)]);
    assert_eq!(
        d.material_ledgers[&MaterialLedgerId::agent("alice")]["iron_ingot"],
        15
    );
}

#[test]
fn ordinary_starter_rolling_frontier_rings_unlock_at_threshold_and_reject_locked_outer_rings() {
    let (mut state, offer) = fixture_with_batches(ORDINARY_STARTER_MAX_SLOTS, 5);
    let mut overflow = offer
        .slots
        .values()
        .map(|s| OrdinaryStarterSlotInputV1 {
            slot_id: s.slot_id.clone(),
            site_id: s.site_id.clone(),
            factory_id: s.factory_id.clone(),
        })
        .collect::<Vec<_>>();
    overflow.push(OrdinaryStarterSlotInputV1 {
        slot_id: "slot-128".into(),
        site_id: "site-0".into(),
        factory_id: "smelter-0".into(),
    });
    assert_ordinary_starter_err(
        &state.ordinary_starter_offer_with_batches("overflow", SUPPLIER, WORLD, &overflow, 5, 0),
        "129 slots must reject",
    );
    publish(&mut state, &offer);
    let status = &ordinary_starter_public_offers(&state, Some(WORLD), 1)["starter-v1"];
    assert_eq!([status.unlocked_ring, status.total_rings], [1, 4]);
    assert_eq!(
        status.pioneer_lease_ticks,
        ORDINARY_STARTER_PIONEER_LEASE_TICKS
    );
    assert_eq!(status.available_slots.len(), 32);
    assert!(!status.available_slots.iter().any(|id| id == "slot-32"));

    // Cannot cherry-pick Ring 2 while Ring 1 still has >= 4 slots.
    assert_ordinary_starter_err(
        &state.apply_domain_event(&claim(&offer, "alice", "owner-alice", 32, "early-r2"), 1),
        "locked outer ring",
    );

    for i in 0..28 {
        let actor = format!("pioneer-{i}");
        let owner = format!("owner-pioneer-{i}");
        state.agents.insert(
            actor.clone(),
            AgentCell::new(AgentState::new(&actor, GeoPos::new(0, 0, 0)), 0),
        );
        apply(
            &mut state,
            &claim(&offer, &actor, &owner, i, &format!("c-{i}")),
            2,
        );
    }
    let at_four = &ordinary_starter_public_offers(&state, Some(WORLD), 2)["starter-v1"];
    assert_eq!(
        [
            at_four.unlocked_ring as usize,
            at_four.available_slots.len()
        ],
        [1, 4]
    );

    // 29th claim leaves 3 (< 4) in Ring 1 -> Ring 2 unlocks automatically!
    apply(
        &mut state,
        &claim(&offer, "alice", "owner-alice", 28, "c-28"),
        3,
    );
    let unlocked_r2 = &ordinary_starter_public_offers(&state, Some(WORLD), 3)["starter-v1"];
    assert_eq!(
        [
            unlocked_r2.unlocked_ring as usize,
            unlocked_r2.available_slots.len()
        ],
        [2, 35]
    );
    assert!(unlocked_r2.available_slots.iter().any(|id| id == "slot-32"));

    // Ring 2 is now claimable, while Ring 3 remains locked.
    assert_ordinary_starter_err(
        &state.apply_domain_event(&claim(&offer, "bob", "owner-bob", 64, "early-r3"), 3),
        "ring 3 still locked",
    );
    apply(
        &mut state,
        &claim(&offer, "bob", "owner-bob", 32, "c-r2"),
        3,
    );
}

#[test]
fn ordinary_starter_300_tick_pioneer_lease_reclaims_unbuilt_stock_and_allows_reclaim() {
    let (mut state, offer) = fixture_with_batches(2, 5);
    publish(&mut state, &offer);
    let initial_supplier_mat = state.material_ledgers[&MaterialLedgerId::agent(SUPPLIER)].clone();
    let initial_supplier_pwr = state.agents[SUPPLIER]
        .state
        .resources
        .get(ResourceKind::Electricity);
    let initial_digest = ordinary_starter_offer_digest(&offer).unwrap();

    apply(
        &mut state,
        &claim(&offer, "alice", "owner-alice", 0, "claim-0"),
        10,
    );
    let key = ordinary_starter_owner_key(WORLD, "owner-alice").unwrap();
    let c = &state.world_rules.as_ref().unwrap().ordinary_starter.claims[&key];
    assert_eq!(
        c.lease_until_tick,
        Some(10 + ORDINARY_STARTER_PIONEER_LEASE_TICKS)
    );
    assert_eq!(c.reclaimed_at, None);
    assert!(state.has_unbuilt_pioneer_lease("alice"));

    // Non-system WorldRule and SiteBeacon are blocked while starter Smelter is unbuilt.
    let estate_ev = DomainEvent::WorldRuleCommitted {
        action_id: 101,
        actor_id: "alice".into(),
        request_id: "estate-drain".into(),
        command: WorldRuleCommandV1::DepositOrganizationEstate {
            organization_id: "org-1".into(),
            material: "iron_ore".into(),
            amount: 1,
            held_in_trust: false,
        },
        governance_epoch: 0,
        world_binding: Some(WORLD.into()),
    };
    assert_ordinary_starter_err(
        &PreparedWorldRule::prepare(&state, &estate_ev, 11),
        "escrow world_rule",
    );
    let beacon_cmd = oasis7_agent_api::spatial_beacon::SiteBeaconCommandV1::PostSiteBeacon {
        request_id: "b-req".into(),
        beacon_id: "b-1".into(),
        site_id: "site-0".into(),
        maker_material_ledger: MaterialLedgerId::agent("alice"),
        side: oasis7_agent_api::spatial_beacon::EscrowBeaconSide::SellMaterial,
        material_kind: "iron_ore".into(),
        qty: 4,
        settlement_currency:
            oasis7_agent_api::spatial_beacon::EscrowSettlementCurrency::Electricity,
        unit_price_electricity_or_oc: 1,
        expires_at_tick: 100,
    };
    assert_ordinary_starter_err(
        &state
            .clone()
            .execute_site_beacon_command(102, "alice", &beacon_cmd, 11),
        "escrow site_beacon",
    );

    let reclaim_ev = event(
        "alice",
        "starter-reclaim:alice:311",
        OrdinaryStarterCommandV1::Claim {
            offer_id: offer.offer_id.clone(),
            offer_revision: offer.revision,
            slot_id: "slot-0".into(),
            offer_digest: initial_digest.clone(),
            owner_binding: "owner-alice".into(),
            owner_generation: 1,
        },
        true,
    );
    // Boundary tick 310 (now == lease_until_tick) is not expired yet.
    assert_ordinary_starter_err(
        &PreparedWorldRule::prepare(&state, &reclaim_ev, 310),
        "not expired at boundary tick",
    );

    // At tick 311 (now > lease_until_tick), 100% conserved reclamation succeeds.
    apply(&mut state, &reclaim_ev, 311);
    assert!(!state.has_unbuilt_pioneer_lease("alice"));
    assert_eq!(
        state.material_ledgers[&MaterialLedgerId::agent(SUPPLIER)],
        initial_supplier_mat
    );
    assert_eq!(
        state.agents[SUPPLIER]
            .state
            .resources
            .get(ResourceKind::Electricity),
        initial_supplier_pwr
    );
    assert_eq!(
        state.agents["alice"]
            .state
            .resources
            .get(ResourceKind::Electricity),
        0
    );
    assert_eq!(
        state.factory_site_authorities["site-0"].owner_agent_id,
        SUPPLIER
    );
    assert_eq!(
        state.factory_site_authorities["site-0"].authority_revision,
        3
    );
    assert!(!state.agent_location_authorities["alice"].active);
    let reclaimed = &state.world_rules.as_ref().unwrap().ordinary_starter.claims[&key];
    assert_eq!(reclaimed.reclaimed_at, Some(311));

    let pub_after = &ordinary_starter_public_offers(&state, Some(WORLD), 311)["starter-v1"];
    assert_eq!(pub_after.offer_digest, initial_digest);
    assert_eq!(pub_after.available_slots, ["slot-0", "slot-1"]);

    // Returning owner-alice can claim again, and bob can claim the reclaimed slot-0.
    apply(
        &mut state,
        &claim(&offer, "bob", "owner-bob", 0, "bob-claim-reclaimed"),
        312,
    );
    apply(
        &mut state,
        &claim(&offer, "alice", "owner-alice", 1, "alice-reclaim-fresh"),
        312,
    );
}

#[test]
fn elastic_frontier_summary_tracks_multi_ring_threshold_past_128_and_pioneer_reclaim() {
    let (mut state, _) = fixture_with_batches(ORDINARY_STARTER_RING_SLOTS, 5);
    // Publish Ring 1..=5 (160 total parcels, surpassing legacy 128 ceiling).
    let mut ring_offers = Vec::new();
    for ring in 1..=5_u32 {
        let offer_id = ordinary_starter_ring_offer_id(ring).expect("ring offer id");
        let range = ordinary_starter_ring_slot_range(ring).expect("slot range");
        let mut inputs = Vec::with_capacity(ORDINARY_STARTER_RING_SLOTS);
        for idx in range {
            let site_id = format!("ordinary-starter-site-{idx}");
            let factory_id = format!("ordinary-starter-smelter-{idx}");
            state.factory_site_authorities.insert(
                site_id.clone(),
                crate::FactorySiteAuthorityV1 {
                    site_id: site_id.clone(),
                    location_id: "yard".into(),
                    owner_agent_id: SUPPLIER.into(),
                    authorized_agent_ids: vec![SUPPLIER.into()],
                    chunk_ready: true,
                    active: true,
                    authority_revision: 1,
                    registered_at: 0,
                },
            );
            let spec = builtin_factory_spec(ORDINARY_STARTER_FACTORY_KIND, &factory_id).unwrap();
            state.factory_profiles.insert(
                factory_id.clone(),
                FactoryProfileV1 {
                    factory_id: factory_id.clone(),
                    tier: spec.tier,
                    recipe_slots: spec.recipe_slots,
                    tags: spec.tags,
                },
            );
            state.factory_construction_power_profiles.insert(
                factory_id.clone(),
                crate::FactoryConstructionPowerProfileV1 {
                    factory_id: factory_id.clone(),
                    factory_kind: ORDINARY_STARTER_FACTORY_KIND.into(),
                    source_module_id: None,
                    electricity_amount: 10,
                    mode: crate::FactoryConstructionPowerMode::StartOnlySink,
                    authority_revision: 1,
                    active: true,
                },
            );
            inputs.push(OrdinaryStarterSlotInputV1 {
                slot_id: format!("ordinary-starter-slot-{idx}"),
                site_id,
                factory_id,
            });
        }
        let (mats, pwr, _) = state.ordinary_starter_package_for_batches(5).unwrap();
        let ledger = state
            .material_ledgers
            .entry(MaterialLedgerId::agent(SUPPLIER))
            .or_default();
        for (k, v) in &mats {
            *ledger.entry(k.clone()).or_default() += v * 32;
        }
        state
            .agents
            .get_mut(SUPPLIER)
            .unwrap()
            .state
            .resources
            .add(ResourceKind::Electricity, (pwr + 10) * 32)
            .unwrap();
        let ring_offer = state
            .ordinary_starter_offer_with_batches(&offer_id, SUPPLIER, WORLD, &inputs, 5, 0)
            .unwrap();
        publish(&mut state, &ring_offer);
        ring_offers.push(ring_offer);
    }

    let initial = inspect_elastic_frontier_rings(&state, Some(WORLD), 1).expect("summary");
    assert_eq!(initial.materialized_rings, 5);
    assert_eq!(initial.unlocked_ring, 1);
    assert_eq!(initial.ready_available_slots, 160);
    assert!(!initial.needs_next_ring);
    assert_eq!(initial.next_ring_to_materialize, None);

    // Claim 157 of 160 slots -> 3 (< 4) remaining triggers needs_next_ring = Ring 6!
    for claim_idx in 0..157_usize {
        let ring_zero = claim_idx / 32;
        let slot_num = claim_idx + 1;
        let actor = format!("pioneer-ef-{claim_idx}");
        let owner = format!("owner-ef-{claim_idx}");
        state.agents.insert(
            actor.clone(),
            AgentCell::new(AgentState::new(&actor, GeoPos::new(0, 0, 0)), 0),
        );
        let offer = &ring_offers[ring_zero];
        let digest = ordinary_starter_offer_digest(offer).unwrap();
        let ev = DomainEvent::WorldRuleCommitted {
            action_id: (claim_idx + 1) as u64,
            actor_id: actor,
            request_id: format!("req-ef-{claim_idx}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Claim {
                    offer_id: offer.offer_id.clone(),
                    offer_revision: offer.revision,
                    slot_id: format!("ordinary-starter-slot-{slot_num}"),
                    offer_digest: digest,
                    owner_binding: owner,
                    owner_generation: 1,
                }),
            },
            governance_epoch: 0,
            world_binding: Some(WORLD.into()),
        };
        apply(&mut state, &ev, 10);
    }

    let low = inspect_elastic_frontier_rings(&state, Some(WORLD), 10).expect("low summary");
    assert_eq!(low.ready_available_slots, 3);
    assert_eq!(low.unlocked_ring, 5);
    assert!(low.needs_next_ring);
    assert_eq!(low.next_ring_to_materialize, Some(6));

    // Reclaiming 2 expired Pioneer Leases restores ready_available_slots to 5 (>= 4), clearing needs_next_ring.
    for claim_idx in 0..2_usize {
        let slot_num = claim_idx + 1;
        let offer = &ring_offers[0];
        let digest = ordinary_starter_offer_digest(offer).unwrap();
        let reclaim = DomainEvent::WorldRuleCommitted {
            action_id: 0,
            actor_id: format!("pioneer-ef-{claim_idx}"),
            request_id: format!("reclaim-ef-{claim_idx}"),
            command: WorldRuleCommandV1::OrdinaryStarter {
                command: Box::new(OrdinaryStarterCommandV1::Claim {
                    offer_id: offer.offer_id.clone(),
                    offer_revision: offer.revision,
                    slot_id: format!("ordinary-starter-slot-{slot_num}"),
                    offer_digest: digest,
                    owner_binding: format!("owner-ef-{claim_idx}"),
                    owner_generation: 1,
                }),
            },
            governance_epoch: 0,
            world_binding: Some(WORLD.into()),
        };
        apply(&mut state, &reclaim, 320);
    }
    let after_reclaim =
        inspect_elastic_frontier_rings(&state, Some(WORLD), 320).expect("post-reclaim summary");
    assert_eq!(after_reclaim.ready_available_slots, 5);
    assert!(!after_reclaim.needs_next_ring);
    assert_eq!(after_reclaim.next_ring_to_materialize, None);
}

#[test]
fn journaled_frontier_ring_publish_projects_veins_profiles_and_rejects_ring_gap() {
    let mut state = WorldState::default();
    state.agents.insert(
        SUPPLIER.into(),
        AgentCell::new(AgentState::new(SUPPLIER, GeoPos::new(0, 0, 0)), 0),
    );
    state.location_anchors.insert(
        "yard".into(),
        crate::LocationAnchorV1 {
            location_id: "yard".into(),
            active: true,
            authority_revision: 1,
            effective_at: 0,
        },
    );
    let ring1 = state
        .build_frontier_ring_offer(1, SUPPLIER, "yard", WORLD, 2, 0)
        .expect("build Ring 1 offer");
    let ring1_digest = ordinary_starter_offer_digest(&ring1).expect("ring1 digest");
    let ring1_ev = event(
        SUPPLIER,
        &format!("{ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX}1:{ring1_digest}"),
        OrdinaryStarterCommandV1::Publish { offer: ring1 },
        true,
    );
    apply(&mut state, &ring1_ev, 0);
    assert!(
        state
            .factory_profiles
            .contains_key("ordinary-starter-smelter-32")
    );
    assert!(
        !state.material_ledgers[&MaterialLedgerId::site("ordinary-starter-site-32")].is_empty()
    );

    // Skipping Ring 2 and attempting Ring 3 must fail closed.
    let ring3 = state
        .build_frontier_ring_offer(3, SUPPLIER, "yard", WORLD, 2, 1)
        .expect("build Ring 3 offer");
    let ring3_digest = ordinary_starter_offer_digest(&ring3).expect("ring3 digest");
    let gap_ev = event(
        SUPPLIER,
        &format!("{ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX}3:{ring3_digest}"),
        OrdinaryStarterCommandV1::Publish { offer: ring3 },
        true,
    );
    reject_unchanged(
        &mut state,
        &gap_ev,
        "ordinary_starter_frontier_ring_predecessor_missing",
    );

    // Publishing Ring 2 in sequence projects identically through WorldStateProjection.
    let ring2 = state
        .build_frontier_ring_offer(2, SUPPLIER, "yard", WORLD, 2, 1)
        .expect("build Ring 2 offer");
    let ring2_digest = ordinary_starter_offer_digest(&ring2).expect("ring2 digest");
    let ring2_ev = event(
        SUPPLIER,
        &format!("{ORDINARY_STARTER_FRONTIER_RING_REQUEST_PREFIX}2:{ring2_digest}"),
        OrdinaryStarterCommandV1::Publish { offer: ring2 },
        true,
    );
    apply(&mut state, &ring2_ev, 1);
    assert_eq!(
        inspect_elastic_frontier_rings(&state, Some(WORLD), 1)
            .expect("2-ring summary")
            .materialized_rings,
        2
    );
}

pub(super) fn assert_ordinary_starter_err<T, E: std::fmt::Debug>(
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
