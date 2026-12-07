use super::*;

fn fixture() -> (World, String, String, oasis7_wasm_abi::FactoryModuleSpec) {
    let mut world = World::new();
    let builder = "candidate-builder".to_owned();
    let site = "candidate-site".to_owned();
    world.submit_action(Action::RegisterAgent {
        agent_id: builder.clone(),
        pos: pos(0, 0),
    });
    world.step().unwrap();
    let spec = factory_spec("candidate-factory", 1, 1);
    authorize_factory_build(&mut world, &builder, &site, &spec.factory_id);
    (world, builder, site, spec)
}

#[test]
fn factory_candidate_power_matches_canonical_resource_change_without_installing_it() {
    let (world, builder, site, spec) = fixture();
    for balance in [0, 9, 10, 23] {
        // The oracle is the existing Hot entry with the resource change
        // actually installed in its isolated World, not a reported phase flag.
        let mut oracle = world.clone();
        oracle
            .set_agent_resource_balance(&builder, ResourceKind::Electricity, balance)
            .unwrap();
        let expected = oracle
            .build_factory_to_event(19, &builder, &site, &spec, false)
            .unwrap();
        let calls = std::cell::Cell::new(0);
        let actual = world
            .build_factory_to_event_with_power_source(19, &builder, &site, &spec, false, |id| {
                assert_eq!(id, builder);
                calls.set(calls.get() + 1);
                Ok(balance)
            })
            .unwrap();
        assert_eq!(actual, expected);
        assert_eq!(calls.get(), 1);
        if balance < 10 {
            assert!(matches!(
                &actual,
                WorldEventBody::Domain(DomainEvent::ActionRejected {
                    reason: RejectReason::InsufficientResource {
                        kind: ResourceKind::Electricity,
                        requested: 10,
                        available,
                        ..
                    },
                    ..
                }) if *available == balance
            ));
        } else {
            let WorldEventBody::Domain(DomainEvent::FactoryBuildStarted {
                construction_power_obligation: Some(obligation),
                ..
            }) = &actual
            else {
                panic!("factory body after power admission")
            };
            assert_eq!(obligation.electricity_before, Some(balance));
            assert_eq!(obligation.electricity_after, Some(balance - 10));
        }
    }
    // The candidate source never installs into the parent.
    let original = world
        .build_factory_to_event(19, &builder, &site, &spec, false)
        .unwrap();
    let WorldEventBody::Domain(DomainEvent::FactoryBuildStarted {
        construction_power_obligation: Some(obligation),
        ..
    }) = original
    else {
        panic!("original factory body")
    };
    assert_eq!(obligation.electricity_before, Some(10));
    assert_eq!(obligation.electricity_after, Some(0));
}

#[test]
fn factory_candidate_power_is_not_read_before_original_profile_rejection() {
    let (world, builder, site, mut spec) = fixture();
    spec.factory_id = "unknown-factory".into();
    let expected = world
        .build_factory_to_event(19, &builder, &site, &spec, false)
        .unwrap();
    let actual = world
        .build_factory_to_event_with_power_source(19, &builder, &site, &spec, false, |_| {
            panic!("candidate read before profile rejection")
        })
        .unwrap();
    assert_eq!(actual, expected);
}
