use super::{ProductionQueuePriority::*, RecipeJobState, recipe_priority};
use crate::MaterialLedgerId;
use oasis7_agent_api::MaterialStack;

fn job() -> RecipeJobState {
    RecipeJobState {
        industrial_root_ref: None,
        emergency_power_world_binding: None,
        committed_recipe_origin: None,
        job_id: 7,
        requester_agent_id: "builder".into(),
        factory_id: "mill".into(),
        recipe_id: "outpost".into(),
        accepted_batches: 1,
        consume: vec![],
        produce: vec![
            MaterialStack::new("primary", 1),
            MaterialStack::new("absent", 1),
        ],
        byproducts: vec![MaterialStack::new("secondary", 1)],
        power_required: 0,
        power_owner_agent_id: None,
        duration_ticks: 1,
        consume_ledger: MaterialLedgerId::World,
        output_ledger: MaterialLedgerId::World,
        bottleneck_tags: vec!["iron_ingot".into(), "custom".into(), "unused".into()],
        logistics_route_ids: vec![],
        logistics_path_ids: vec![],
        ready_at: 1,
    }
}

#[test]
fn recipe_priority_combines_output_roles_and_stops_at_first_low_stock() {
    let mut reads = Vec::new();
    let priority = recipe_priority(
        &job(),
        &mut reads,
        |reads, kind| {
            reads.push(kind.to_owned());
            Ok::<_, ()>(match kind {
                "primary" => Some("scale"),
                "absent" => None,
                "secondary" => Some(" Energy "),
                _ => unreachable!(),
            })
        },
        |reads, tag| {
            reads.push(tag.to_owned());
            Ok(match tag {
                "iron_ingot" => 9,
                "custom" => 4,
                _ => panic!("read after first low stock"),
            })
        },
        || (100, 100),
    );
    assert_eq!(priority, Ok(Survival));
    assert_eq!(
        reads,
        ["primary", "absent", "secondary", "iron_ingot", "custom"]
    );
}

#[test]
fn recipe_priority_respects_stock_and_energy_boundaries_without_known_roles() {
    let mut job = job();
    job.bottleneck_tags.truncate(1);
    for (name, stock, electricity, expected) in [
        ("outpost", 9, 5, Expansion),
        ("outpost", 8, 5, Scale),
        ("energy", 9, 6, Energy),
        ("energy", 9, 5, Survival),
    ] {
        job.recipe_id = name.into();
        assert_eq!(
            recipe_priority(
                &job,
                &mut (),
                |_, _| Ok::<_, ()>(Some("other")),
                |_, _| Ok(stock),
                || (electricity, 100),
            ),
            Ok(expected)
        );
    }
}

#[test]
fn recipe_priority_propagates_first_read_failure_even_at_highest_rank() {
    for error in ["secondary", "iron_ingot"] {
        let result = recipe_priority(
            &job(),
            &mut (),
            |_, kind| {
                if kind == error {
                    Err(error)
                } else {
                    Ok(Some("survival"))
                }
            },
            |_, tag| {
                assert_eq!(tag, error);
                Err(error)
            },
            || panic!("read balances after failed input"),
        );
        assert_eq!(result, Err(error));
    }
}
