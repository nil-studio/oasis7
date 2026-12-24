use super::*;

#[test]
fn schedule_recipe_does_not_fallback_to_world_material_for_site_shortages() {
    for (label, seeded_site_amount) in [("moderate", 6_i64), ("severe", 2_i64)] {
        let mut world = World::new();
        register_builder(&mut world, "builder-a");
        let factory_id = format!("factory.scarcity.{label}");
        let recipe_id = format!("recipe.scarcity.{label}");
        build_factory_ready(
            &mut world,
            "builder-a",
            "site-1",
            factory_spec(factory_id.as_str(), 1, 1, 1),
        );
        world
            .set_ledger_material_balance(
                MaterialLedgerId::site("site-1"),
                "iron_ingot",
                seeded_site_amount,
            )
            .expect("seed local site bottleneck");
        world
            .set_material_balance("iron_ingot", 20)
            .expect("seed world bottleneck");
        world
            .set_agent_resource_balance("builder-a", ResourceKind::Electricity, 20)
            .expect("seed builder electricity");
        world.set_resource_balance(ResourceKind::Electricity, 20);
        let site_ledger = MaterialLedgerId::site("site-1");
        let site_material_before = world.ledger_material_balance(&site_ledger, "iron_ingot");
        let world_material_before = world.material_balance("iron_ingot");
        let journal_start = world.journal().events.len();
        world.submit_action(Action::ScheduleRecipe {
            requester_agent_id: "builder-a".to_string(),
            factory_id,
            recipe_id,
            plan: RecipeExecutionPlan::accepted(
                1,
                vec![MaterialStack::new("iron_ingot", 10)],
                vec![MaterialStack::new("motor_mk1", 1)],
                Vec::new(),
                1,
                3,
            ),
            logistics_route_ids: Vec::new(),
            logistics_path_ids: Vec::new(),
        });
        world
            .step()
            .expect("site shortage should become a structured rejection");
        assert_eq!(world.pending_recipe_jobs_len(), 0);
        assert_eq!(
            world.ledger_material_balance(&site_ledger, "iron_ingot"),
            site_material_before,
            "{label} site shortage must not consume local material"
        );
        assert_eq!(
            world.material_balance("iron_ingot"),
            world_material_before,
            "{label} site shortage must not fall back to world material"
        );
        let rejection = world.journal().events[journal_start..]
            .iter()
            .find_map(|event| match &event.body {
                WorldEventBody::Domain(DomainEvent::ActionRejected { reason, .. }) => Some(reason),
                _ => None,
            })
            .expect("site shortage rejection event");
        match rejection {
            RejectReason::InsufficientMaterial {
                material_kind,
                requested,
                available,
            } => {
                assert_eq!(material_kind, "iron_ingot");
                assert_eq!(*requested, 10);
                assert_eq!(*available, seeded_site_amount);
            }
            other => panic!("expected site-bound material rejection for {label}, got {other:?}"),
        }
    }
}
