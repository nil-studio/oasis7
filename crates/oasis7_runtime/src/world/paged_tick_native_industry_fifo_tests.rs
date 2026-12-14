use super::*;
use oasis7_wasm_abi::{MaterialProfileV1, ProductProfileV1, RecipeProfileV1};

pub(super) fn compare(
    source: World,
    last: crate::ActionId,
    check: impl FnOnce(&World, &[crate::WorldEvent]),
) {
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
            .unwrap_or_else(|failure| match failure {
                NativeBuildFifoFailure::Control(error)
                | NativeBuildFifoFailure::Rule(RulePhaseFailure::Fatal(error))
                | NativeBuildFifoFailure::Event(EventRouteFailure::Fatal(error)) => {
                    panic!("industry FIFO ending at {last}: {error:?}")
                }
                NativeBuildFifoFailure::Rule(_) => panic!("industry FIFO rule ending at {last}"),
                NativeBuildFifoFailure::Event(_) => panic!("industry FIFO event ending at {last}"),
            });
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
    approve(&mut source);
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
    source.submit_action(material());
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

#[test]
fn validation_funds_variable_text_even_with_a_short_key() {
    let memory = MemoryBudget::new(1 << 20, 0).unwrap();
    for size in [8, 8192] {
        let mut q = quota();
        let mut allowance = work();
        allowance.bytes_remaining = 4096;
        let mut ctx =
            ControlPageContext::new(&memory, &mut q, allowance, 1_000_000, no_stop).unwrap();
        let event = DomainEvent::ProductProfileGoverned {
            operator_agent_id: BUILDER.into(),
            proposal_id: 17,
            profile: ProductProfileV1 {
                product_id: "x".into(),
                role_tag: "t".repeat(size),
                maintenance_sink: vec![],
                tradable: true,
                unlock_stage: String::new(),
            },
        };
        assert_eq!(
            ctx.charge_tick_profile_validation(&event).is_ok(),
            size == 8
        );
    }
}

pub(super) fn approve(source: &mut World) {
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
}

fn material() -> Action {
    Action::GovernMaterialProfile {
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
    }
}

#[test]
fn material_profile_alone_normalizes_legacy_balances() {
    let (mut source, _) = funded_build();
    approve(&mut source);
    source
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::world());
    source.state.materials.insert("legacy".into(), 12);
    let last = source.submit_action(material());
    compare(source, last, |world, _| {
        assert!(world.state.material_profiles.contains_key("ore"));
        assert_eq!(
            world.state.material_ledgers[&MaterialLedgerId::world()]["legacy"],
            12
        );
    });
}
