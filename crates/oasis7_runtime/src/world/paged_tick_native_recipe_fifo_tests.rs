use super::super::super::super::recipe::tests::recipe_fifo_source;
use super::*;
use crate::FactoryProductionStatus;

#[test]
fn native_recipe_fifo_routes_block_resume_and_busy_rejection_against_hot_prefix() {
    for count in 1..=3 {
        let (mut source, factory, actor, actions) = recipe_fifo_source();
        let mut ids = Vec::new();
        for action in actions.into_iter().take(count) {
            ids.push(source.submit_action(action));
        }
        let mut hot = source.clone();
        let start = hot.journal.events.len();
        hot.step_with_modules(&mut NoModule).unwrap();
        let events = &hot.journal.events[start..];
        let end = events
            .iter()
            .rposition(|event| event.caused_by == Some(CausedBy::Action(ids[count - 1])))
            .unwrap()
            + 1;
        let expected = &events[..end];
        let results = expected
            .iter()
            .filter_map(|event| match &event.body {
                WorldEventBody::Domain(body)
                    if event.caused_by.is_some()
                        && !matches!(body, DomainEvent::ActionAccepted { .. }) =>
                {
                    Some(body)
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        assert!(matches!(results[0], DomainEvent::ActionRejected { .. }));
        assert!(
            matches!(results[1], DomainEvent::FactoryProductionBlocked {action_id, ..} if *action_id == ids[0])
        );
        if count > 1 {
            assert!(
                matches!(results[2], DomainEvent::RecipeStarted {job_id,..} if *job_id == ids[1])
            );
            assert!(
                matches!(results[3], DomainEvent::FactoryProductionResumed {job_id, previous_blocker_kind: Some(_), ..} if *job_id == ids[1])
            );
        }
        if count == 3 {
            assert!(matches!(results[4], DomainEvent::ActionRejected { .. }));
        }
        assert_eq!(results.len(), [2, 4, 5][count - 1]);
        let mut prefix = source.clone();
        prefix.state.time = events[0].time;
        for event in expected {
            assert_eq!(
                prefix
                    .append_event(event.body.clone(), event.caused_by.clone())
                    .unwrap(),
                event.id
            );
        }
        let root = prefix.current_state_root_hash().unwrap();
        with_phase(source, no_stop, |phase, worker| {
            let mut next = phase
                .drain_native_fifo(worker, MAX)
                .unwrap_or_else(|_| panic!("recipe FIFO {count}"));
            let frame = &mut next.frame;
            let stage = frame.commands.stage.as_ref().unwrap();
            assert_eq!(stage.private_event_count(), end);
            for (index, event) in expected.iter().enumerate() {
                let actual = stage
                    .clone_private_tick_event(frame.control, index, MAX)
                    .unwrap();
                assert_eq!(actual.value(), event);
            }
            frame
                .contribute(|ctx| {
                    let row = frame.factories.read(factory, ctx)?.unwrap();
                    assert_eq!(
                        row.production_status(),
                        if count == 1 {
                            FactoryProductionStatus::Blocked
                        } else {
                            FactoryProductionStatus::Running
                        }
                    );
                    assert_eq!(
                        frame.factories.recipes.activity(actor, ctx)?,
                        prefix.state.agents[actor].activity.as_ref()
                    );
                    assert_eq!(
                        frame.factories.recipes.pending_len(),
                        usize::from(count > 1)
                    );
                    Ok(())
                })
                .unwrap();
            assert_eq!(
                &*frame.prefix_state_root(MAX).unwrap(),
                &root,
                "recipe FIFO {count}"
            );
        });
    }
}

#[test]
fn paid_recipe_consumption_precedes_new_arrivals_on_the_retained_path() {
    let (mut source, _, actor, [_, start, _]) = recipe_fifo_source();
    let path = &source.state.completed_logistics_paths["path"];
    source.state.pending_material_transits.insert(
        200,
        crate::MaterialTransitJobState {
            job_id: 200,
            requester_agent_id: actor.into(),
            from_ledger: path.from_ledger.clone(),
            to_ledger: path.to_ledger.clone(),
            kind: path.kind.clone(),
            amount: 7,
            distance_km: 0,
            loss_bps: 0,
            priority: Default::default(),
            route_id: None,
            path_id: Some("path".into()),
            route_ids: path.route_ids.clone(),
            tariff_electricity_total: 0,
            reroute_count: 0,
            ready_at: 0,
        },
    );
    source.submit_action(start);
    let mut hot = source.clone();
    let offset = hot.journal.events.len();
    hot.step_with_modules(&mut NoModule).unwrap();
    let events = &hot.journal.events[offset..];
    let end = events
        .iter()
        .position(|e| {
            matches!(
                &e.body,
                WorldEventBody::Domain(DomainEvent::MaterialTransitCompleted { job_id: 200, .. })
            )
        })
        .unwrap()
        + 1;
    let mut prefix = source.clone();
    prefix.state.time = events[0].time;
    for event in &events[..end] {
        assert_eq!(
            prefix
                .append_event(event.body.clone(), event.caused_by.clone())
                .unwrap(),
            event.id
        );
    }
    let updated = &prefix.state.completed_logistics_paths["path"];
    assert_eq!(
        (updated.settled_amount, updated.remaining_recipe_amount),
        (10, 8)
    );
    with_phase(source, no_stop, |phase, worker| {
        let mut next = phase
            .drain_native_fifo(worker, MAX)
            .unwrap_or_else(|_| panic!("recipe FIFO"));
        let frame = &mut next.frame;
        assert_eq!(
            frame
                .run_due_material_transits(worker, MAX)
                .unwrap_or_else(|_| panic!("transit tail")),
            1
        );
        assert_eq!(
            frame
                .commands
                .stage
                .as_ref()
                .unwrap()
                .indexed_lifecycle_fields_for_test()
                .2,
            &events[..end]
        );
        assert_eq!(
            &*frame.prefix_state_root(MAX).unwrap(),
            &prefix.current_state_root_hash().unwrap()
        );
    });
}
