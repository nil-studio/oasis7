use super::*;
use crate::RecipeJobState;

fn job(id: ActionId, recipe: &str) -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id: id,
        requester_agent_id: BUILDER.into(),
        factory_id: "other".into(),
        recipe_id: recipe.into(),
        accepted_batches: 1,
        consume: Vec::new(),
        produce: Vec::new(),
        byproducts: Vec::new(),
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::World,
        output_ledger: MaterialLedgerId::World,
        bottleneck_tags: Vec::new(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
        ready_at: 1,
    }
}

#[test]
fn due_queue_tracks_fifo_consumption_and_leaves_the_new_job_pending() {
    let mut source = fixture();
    source.state.material_ledgers.insert(
        MaterialLedgerId::site("input"),
        BTreeMap::from([("ore".into(), 2)]),
    );
    for (id, name) in [
        (45, "outpost"),
        (31, "refine"),
        (19, "refine"),
        (32, "lift"),
        (28, "refine"),
        (81, "energy"),
    ] {
        let mut job = job(id, name);
        match id {
            31 => job.bottleneck_tags.push("ore".into()),
            32 => job.byproducts.push(MaterialStack::new("WATER", 1)),
            81 => job.ready_at = 2,
            28 => job.ready_at = 0,
            _ => {}
        }
        source.state.pending_recipe_jobs.insert(id, job);
    }
    source.submit_action(schedule(false, 1));
    let mut hot = source.clone();
    with_frame(
        source,
        || false,
        |frame, _| {
            hot.state.time = frame.clock.time();
            for after in [false, true] {
                if after {
                    let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                    let event = frame
                        .contribute_schedule_recipe(&front, MAX, |_, _| Ok(true))
                        .unwrap()
                        .unwrap();
                    assert!(matches!(event.value(), DomainEvent::RecipeStarted { .. }));
                    hot.state
                        .apply_domain_event(event.value(), hot.state.time)
                        .unwrap();
                }
                let mut expected = hot
                    .state
                    .pending_recipe_jobs
                    .values()
                    .filter(|j| j.ready_at <= hot.state.time)
                    .collect::<Vec<_>>();
                expected.sort_by_key(|j| {
                    (
                        hot.production_priority_for_recipe_job(j),
                        j.ready_at,
                        j.job_id,
                    )
                });
                let queue = frame.due_recipes(MAX).unwrap();
                let actual = queue.iter().map(|row| row.job_id).collect::<Vec<_>>();
                assert_eq!(
                    actual,
                    expected.iter().map(|j| j.job_id).collect::<Vec<_>>()
                );
                assert_eq!(
                    actual,
                    if after {
                        vec![32, 31, 28, 19, 45]
                    } else {
                        vec![32, 28, 19, 31, 45]
                    }
                );
            }
        },
    );
}

#[test]
fn due_queue_fails_before_dispatch_on_alias_or_insufficient_capacity() {
    for alias in [false, true] {
        let mut source = fixture();
        source
            .state
            .pending_recipe_jobs
            .insert(10, job(if alias { 11 } else { 10 }, "ore"));
        with_frame(
            source,
            || false,
            |frame, _| {
                assert!(frame.due_recipes(if alias { MAX } else { 1 }).is_err());
                assert!(frame.commands.stage.is_none());
            },
        );
    }
}
