//! Hot vs Incremental Paged-Tick parity tests for batch duration ladder `D = ceil(b / K)`
//! and progressive `durability_ppm` thresholds (`Exhausted`, `CriticalWear`, `MildDegradation`).

use super::*;
use crate::RecipeProfileV1;
use oasis7_agent_api::world_quote::{
    BATCH_LADDER_ACTIVE_TAG, is_factory_durability_exhausted_rejection,
};

fn iron_schedule(batches: u32) -> Action {
    Action::ScheduleRecipe {
        requester_agent_id: BUILDER.into(),
        factory_id: FACTORY.into(),
        recipe_id: "recipe.smelter.iron_ingot".into(),
        plan: crate::builtin_recipe_plan("recipe.smelter.iron_ingot", batches).unwrap(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    }
}

#[test]
fn paged_tick_recipe_matches_hot_across_exhausted_durability_slot_clamp_and_batch_ladder() {
    // 1. Exhausted (0 ppm): both Hot and Paged-Tick reject with FactoryDurabilityExhausted
    //    before touching input materials or builder electricity.
    {
        let mut source = fixture();
        source
            .state
            .agents
            .get_mut(BUILDER)
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Electricity, 150)
            .unwrap();
        source.state.material_ledgers.insert(
            MaterialLedgerId::site("input"),
            BTreeMap::from([("iron_ore".into(), 60), ("carbon_fuel".into(), 20)]),
        );
        source
            .state
            .factories
            .get_mut(FACTORY)
            .unwrap()
            .durability_ppm = 0;
        source.submit_action(iron_schedule(2));

        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected = hot.action_to_event(&front.original).unwrap();
                let event = frame
                    .contribute_schedule_recipe(&front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(expected, WorldEventBody::Domain(event.value().clone()));
                match event.value() {
                    DomainEvent::ActionRejected { reason, .. } => {
                        assert_eq!(
                            is_factory_durability_exhausted_rejection(reason),
                            Some(FACTORY)
                        );
                    }
                    other => panic!("expected ActionRejected at 0 ppm, got {other:?}"),
                }
            },
        );
    }

    // 2. CriticalWear (199_999 ppm) + BATCH_LADDER_ACTIVE_TAG (K=2):
    //    - 1st job (b=6) freezes surcharged power `ceil(48 * 1.25) = 60` and `duration_ticks = 3`
    //    - 2nd concurrent job (b=2) rejects identically with `FactoryBusy { active_jobs: 1, recipe_slots: 1 }`!
    {
        let mut source = fixture();
        source
            .state
            .agents
            .get_mut(BUILDER)
            .unwrap()
            .state
            .resources
            .set(ResourceKind::Electricity, 150)
            .unwrap();
        source.state.material_ledgers.insert(
            MaterialLedgerId::site("input"),
            BTreeMap::from([("iron_ore".into(), 60), ("carbon_fuel".into(), 20)]),
        );
        source
            .state
            .factories
            .get_mut(FACTORY)
            .unwrap()
            .durability_ppm = 199_999;
        source.state.recipe_profiles.insert(
            "recipe.smelter.iron_ingot".into(),
            RecipeProfileV1 {
                recipe_id: "recipe.smelter.iron_ingot".into(),
                substitution_rules: Vec::new(),
                bottleneck_tags: vec![BATCH_LADDER_ACTIVE_TAG.to_string()],
                stage_gate: "bootstrap".into(),
                preferred_factory_tags: Vec::new(),
            },
        );
        source.submit_action(iron_schedule(6));
        source.submit_action(iron_schedule(2));

        let mut hot = source.clone();
        with_frame(
            source,
            || false,
            |frame, _| {
                hot.state.time = frame.clock.time();
                let first_front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected_first = hot.action_to_event(&first_front.original).unwrap();
                let first_event = frame
                    .contribute_schedule_recipe(&first_front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    expected_first,
                    WorldEventBody::Domain(first_event.value().clone())
                );
                let job_id = match first_event.value() {
                    DomainEvent::RecipeStarted {
                        job_id,
                        power_required,
                        duration_ticks,
                        ready_at,
                        ..
                    } => {
                        assert_eq!(*power_required, 60);
                        assert_eq!(*duration_ticks, 3);
                        assert_eq!(*ready_at, hot.state.time + 3);
                        *job_id
                    }
                    other => panic!("expected RecipeStarted, got {other:?}"),
                };
                hot.state
                    .apply_domain_event(first_event.value(), hot.state.time)
                    .unwrap();

                let second_front = frame.next_governance_front(MAX, MAX).unwrap().unwrap();
                let expected_second = hot.action_to_event(&second_front.original).unwrap();
                let second_event = frame
                    .contribute_schedule_recipe(&second_front, MAX, |_, _| Ok(true))
                    .unwrap()
                    .unwrap();
                assert_eq!(
                    expected_second,
                    WorldEventBody::Domain(second_event.value().clone())
                );
                assert!(matches!(
                    second_event.value(),
                    DomainEvent::ActionRejected {
                        reason: RejectReason::FactoryBusy {
                            factory_id,
                            active_jobs: 1,
                            recipe_slots: 1,
                        },
                        ..
                    } if factory_id == FACTORY
                ));
                hot.state
                    .apply_domain_event(second_event.value(), hot.state.time)
                    .unwrap();

                frame
                    .contribute(|ctx| {
                        assert_eq!(
                            frame.factories.recipes.pending(job_id, ctx)?.unwrap(),
                            &hot.state.pending_recipe_jobs[&job_id]
                        );
                        Ok(())
                    })
                    .unwrap();
            },
        );
    }
}

#[test]
fn emergency_power_flag_keeps_base_power_while_ordinary_admission_applies_durability_surcharge() {
    let mut world = fixture();
    world
        .state
        .factories
        .get_mut(FACTORY)
        .unwrap()
        .durability_ppm = 350_000;
    let action = iron_schedule(2);
    let req = crate::world::recipe_schedule_admission::RecipeRequest::from_action(&action).unwrap();
    let f = &world.state.factories[FACTORY];
    let gate = crate::world::recipe_schedule_admission::RecipeGate {
        factory: crate::world::recipe_schedule_admission::RecipeFactory {
            site_id: &f.site_id,
            builder: &f.builder_agent_id,
            slots: f.spec.recipe_slots,
            durability_ppm: f.durability_ppm,
            tags: &f.spec.tags,
            input: &f.input_ledger,
            output: &f.output_ledger,
        },
        profile: None,
        factory_profile: None,
    };
    let origin_ordinary = crate::world::recipe_schedule_admission::RecipeScheduleOrigin {
        is_emergency_power: false,
        from_module_resolution: false,
    };
    let origin_emergency = crate::world::recipe_schedule_admission::RecipeScheduleOrigin {
        is_emergency_power: true,
        from_module_resolution: false,
    };
    let origin_module = crate::world::recipe_schedule_admission::RecipeScheduleOrigin {
        is_emergency_power: false,
        from_module_resolution: true,
    };
    assert_eq!(
        crate::world::recipe_schedule_admission::effective_execution_terms(
            req,
            &gate,
            origin_ordinary
        ),
        (20, 1)
    );
    assert_eq!(
        crate::world::recipe_schedule_admission::effective_execution_terms(
            req,
            &gate,
            origin_emergency
        ),
        (16, 1)
    );

    // Module-produced 1-batch plan whose unsurcharged power_required (10) happens to collide
    // with ceil(8 * 1.25) = 10 must still receive the degraded surcharge ceil(10 * 1.25) = 13,
    // while a direct canonical paced plan (world_paced) is not double-surcharged.
    let mut module_colliding_plan =
        crate::builtin_recipe_plan("recipe.smelter.iron_ingot", 1).unwrap();
    module_colliding_plan.power_required = 10;
    let module_colliding_action = Action::ScheduleRecipe {
        requester_agent_id: BUILDER.to_string(),
        factory_id: FACTORY.to_string(),
        recipe_id: "recipe.smelter.iron_ingot".to_string(),
        plan: module_colliding_plan.clone(),
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    let colliding_req = crate::world::recipe_schedule_admission::RecipeRequest::from_action(
        &module_colliding_action,
    )
    .unwrap();
    assert_eq!(
        crate::world::recipe_schedule_admission::effective_execution_terms(
            colliding_req,
            &gate,
            origin_ordinary
        ),
        (10, 1)
    );
    assert_eq!(
        crate::world::recipe_schedule_admission::effective_execution_terms(
            colliding_req,
            &gate,
            origin_module
        ),
        (13, 1)
    );

    // Direct non-canonical custom plan with power_required == 10 and non-canonical consume stack
    // must also be surcharged to 13 rather than misidentified by power_required alone.
    let mut custom_stack_plan = module_colliding_plan;
    custom_stack_plan.consume[0].amount += 1;
    let custom_stack_action = Action::ScheduleRecipe {
        requester_agent_id: BUILDER.to_string(),
        factory_id: FACTORY.to_string(),
        recipe_id: "recipe.smelter.iron_ingot".to_string(),
        plan: custom_stack_plan,
        logistics_route_ids: Vec::new(),
        logistics_path_ids: Vec::new(),
    };
    let custom_req =
        crate::world::recipe_schedule_admission::RecipeRequest::from_action(&custom_stack_action)
            .unwrap();
    assert_eq!(
        crate::world::recipe_schedule_admission::effective_execution_terms(
            custom_req,
            &gate,
            origin_ordinary
        ),
        (13, 1)
    );
}
