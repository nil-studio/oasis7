use super::*;
use oasis7_wasm_abi::{MaterialProfileV1, ProductProfileV1, RecipeProfileV1};

fn compare(source: World, last: crate::ActionId, check: impl FnOnce(&World, &[crate::WorldEvent])) {
    let mut hot = source.clone();
    let before = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[before..];
    let end = events
        .iter()
        .rposition(|e| e.caused_by == Some(CausedBy::Action(last)))
        .unwrap()
        + 1;
    let events = &events[..end];
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in events {
        let id = prefix
            .append_event(event.body.clone(), event.caused_by.clone())
            .unwrap();
        assert_eq!(id, event.id);
    }
    check(&prefix, events);
    let root = prefix.current_state_root_hash().unwrap();
    with_phase(source, no_stop, |phase, worker| {
        let mut drained = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("governance FIFO"));
        let frame = &mut drained.frame;
        let stage = frame.commands.stage.as_ref().unwrap();
        assert_eq!(stage.private_event_count(), events.len());
        for (index, event) in events.iter().enumerate() {
            let actual = stage
                .clone_private_tick_event(frame.control, index, MAX)
                .unwrap();
            assert_eq!(actual.value(), event);
        }
        assert_eq!(&*frame.prefix_state_root(MAX).unwrap(), &root);
    });
}

#[test]
fn governed_profiles_survive_conflict_and_authorize_later_build() {
    let (mut source, build) = funded_build();
    source.proposals.insert(
        17,
        crate::Proposal {
            id: 17,
            author: "alice".into(),
            base_manifest_hash: "base-hash".into(),
            manifest: oasis7_world_state::manifest::Manifest::default(),
            patch: None,
            queued_at_tick: None,
            not_before_tick: None,
            activate_epoch: None,
            timelock_ticks: 4,
            status: crate::ProposalStatus::Approved {
                manifest_hash: "approved-hash".into(),
                approver: "board".into(),
            },
        },
    );
    source.next_proposal_id = 18;
    let profile = source.state.factory_profiles.remove(FACTORY).unwrap();
    let govern = |profile| Action::GovernFactoryProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile,
    };
    source.submit_action(govern(profile.clone()));
    let mut conflict = profile.clone();
    conflict.tier += 1;
    let denied = source.submit_action(govern(conflict));
    source.submit_action(Action::GovernMaterialProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile: MaterialProfileV1 {
            kind: "ore".into(),
            tier: 1,
            category: "ore".into(),
            stack_limit: 100,
            transport_loss_class: Default::default(),
            decay_bps_per_tick: 0,
            default_priority: Default::default(),
        },
    });
    source.submit_action(Action::GovernProductProfile {
        operator_agent_id: BUILDER.into(),
        proposal_id: 17,
        profile: ProductProfileV1 {
            product_id: "plate".into(),
            role_tag: "metal".into(),
            maintenance_sink: vec![],
            tradable: true,
            unlock_stage: String::new(),
        },
    });
    for proposal_id in [0, 17] {
        source.submit_action(Action::GovernRecipeProfile {
            operator_agent_id: BUILDER.into(),
            proposal_id,
            profile: RecipeProfileV1 {
                recipe_id: "smelt".into(),
                substitution_rules: vec![],
                bottleneck_tags: vec![],
                stage_gate: String::new(),
                preferred_factory_tags: vec![],
            },
        });
    }
    let last = source.submit_action(build);
    compare(source, last, |world, events| {
        assert_eq!(world.state.factory_profiles[FACTORY], profile);
        assert!(world.state.material_profiles.contains_key("ore"));
        assert!(world.state.product_profiles.contains_key("plate"));
        assert!(world.state.recipe_profiles.contains_key("smelt"));
        assert!(
            events
                .iter()
                .any(|e| e.caused_by == Some(CausedBy::Action(denied))
                    && matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ))
        );
        assert!(events.iter().any(|e| matches!(
            e.body,
            WorldEventBody::Domain(DomainEvent::FactoryBuildStarted { .. })
        )));
    });
}

#[test]
fn newly_registered_route_can_toggle_and_reserve_in_one_tick() {
    use super::super::super::super::material_transit::tests::{OPERATOR, fixture, transfer};
    let mut source = fixture();
    source.state.logistics_routes.clear();
    let from = MaterialLedgerId::site("source");
    let to = MaterialLedgerId::site("target");
    let priority = crate::MaterialTransitPriority::Standard;
    let id = crate::world::logistics::logistics_route_id(&from, &to, "ore", 100, priority);
    let register = Action::RegisterLogisticsRoute {
        requester_agent_id: OPERATOR.into(),
        from_ledger: from,
        to_ledger: to.clone(),
        kind: " Ore ".into(),
        distance_km: 100,
        priority,
        capacity_units: 10,
        tariff_electricity_per_unit: 1,
    };
    source.submit_action(register.clone());
    let duplicate = source.submit_action(register);
    for available in [false, true] {
        source.submit_action(Action::SetLogisticsRouteAvailability {
            requester_agent_id: OPERATOR.into(),
            route_id: id.clone(),
            available,
        });
    }
    let last = source.submit_action(transfer(to, 100, Some(&id), false));
    compare(source, last, |world, events| {
        assert!(
            events
                .iter()
                .any(|e| e.caused_by == Some(CausedBy::Action(duplicate))
                    && matches!(
                        e.body,
                        WorldEventBody::Domain(DomainEvent::ActionRejected { .. })
                    ))
        );
        assert_eq!(world.state.logistics_routes[&id].reserved_capacity_units, 6);
    });
}
