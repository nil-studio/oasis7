use super::gameplay_has_tick_subscription;
use super::tests::{activate_module, manifest};
use crate::world::module_tick_runtime::module_has_tick_subscription_with_work;
use crate::{ModuleRole, ModuleSubscription, ModuleSubscriptionStage, World};

fn subscription(stage: ModuleSubscriptionStage) -> ModuleSubscription {
    ModuleSubscription {
        event_kinds: Vec::new(),
        action_kinds: Vec::new(),
        stage: Some(stage),
        filters: None,
    }
}

#[test]
fn gameplay_tick_selection_preserves_host_specific_work_and_first_match() {
    use ModuleSubscriptionStage::{PostEvent, Tick};
    for (role, stages, expected, visits, schedule_hit) in [
        (ModuleRole::Domain, vec![Tick], false, 0, true),
        (ModuleRole::Gameplay, vec![], false, 0, false),
        (ModuleRole::Gameplay, vec![PostEvent], false, 1, false),
        (ModuleRole::Gameplay, vec![Tick, PostEvent], true, 1, true),
        (
            ModuleRole::Gameplay,
            vec![PostEvent, Tick, Tick],
            true,
            2,
            true,
        ),
    ] {
        let mut row = manifest("m.selection", role);
        row.subscriptions = stages.into_iter().map(subscription).collect();
        let mut visited = 0;
        let result = gameplay_has_tick_subscription(&row, || {
            visited += 1;
            Ok::<_, ()>(())
        });
        assert_eq!((result, visited), (Ok(expected), visits));

        let mut work = Vec::new();
        let scheduled = module_has_tick_subscription_with_work(&row, &mut |units, bytes| {
            work.push((units, bytes));
            Ok::<_, ()>(())
        });
        assert_eq!(scheduled, Ok(schedule_hit));
        let bytes = (size_of::<Option<ModuleSubscriptionStage>>() + size_of::<usize>()) as u64;
        let inspected = if role == ModuleRole::Domain {
            1
        } else {
            visits
        };
        let mut expected_work = [(1, 0), (3, bytes)].repeat(inspected);
        if !schedule_hit {
            expected_work.push((1, 0));
        }
        assert_eq!(work, expected_work);

        let mut world = World::new();
        activate_module(&mut world, row);
        assert_eq!(world.has_active_gameplay_tick_modules().unwrap(), expected);
    }
}

#[test]
fn gameplay_tick_selection_rejects_unpaid_matching_subscription() {
    let mut row = manifest("m.limit", ModuleRole::Gameplay);
    row.subscriptions = vec![
        subscription(ModuleSubscriptionStage::PostEvent),
        subscription(ModuleSubscriptionStage::Tick),
    ];
    let mut visits = 0;
    let result = gameplay_has_tick_subscription(&row, || {
        visits += 1;
        if visits == 2 { Err("stop") } else { Ok(()) }
    });
    assert_eq!(result, Err("stop"));
    assert_eq!(visits, 2);
}
