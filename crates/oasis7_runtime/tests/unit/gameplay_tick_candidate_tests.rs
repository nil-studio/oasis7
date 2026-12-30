use super::super::tests::manifest;
use super::*;
use crate::world::module_tick_runtime::wake_after_directive;
use crate::{ModuleRole, ModuleSubscription, ModuleSubscriptionStage};
use oasis7_wasm_abi::ModuleTickLifecycleDirective::{Suspend, WakeAfterTicks};

fn subscribed(name: &str) -> ModuleManifest {
    let mut m = manifest(name, ModuleRole::Gameplay);
    m.subscriptions.push(ModuleSubscription {
        action_kinds: vec![],
        event_kinds: vec![],
        stage: Some(ModuleSubscriptionStage::Tick),
        filters: None,
    });
    m
}

fn owner<'a>(instance: &'a str, m: &'a ModuleManifest) -> Binding<'a> {
    Binding {
        instance,
        module: &m.module_id,
        version: &m.version,
        wasm_hash: &m.wasm_hash,
    }
}
fn active<'a>(instance: &'a str, manifest: &'a ModuleManifest, wake: Option<u64>) -> Active<'a> {
    Active {
        instance,
        manifest,
        wake,
    }
}
fn rules<'a>(first: Option<Binding<'a>>, second: Option<Binding<'a>>) -> [Rule<'a>; 2] {
    [
        Rule {
            id: "first",
            after: &[],
            owner: first,
        },
        Rule {
            id: "second",
            after: &["first"],
            owner: second,
        },
    ]
}
fn pay() -> Result<(), ()> {
    Ok(())
}

#[test]
fn tick_candidate_partial_activation_preserves_order_without_native_fallback() {
    use Source::*;
    let a = subscribed("module.a");
    let b = subscribed("module.b");
    let one = Some(owner("z", &a));
    let two = Some(owner("a", &b));
    let first = Wasm {
        instance: "z",
        due: true,
    };
    let second = Wasm {
        instance: "a",
        due: false,
    };
    assert_eq!(
        resolve(&rules(None, None), [], 10, pay),
        Ok([Native, Native])
    );
    assert_eq!(
        resolve(&rules(one, None), [active("z", &a, Some(10))], 10, pay),
        Ok([first, Native])
    );
    assert_eq!(
        resolve(&rules(None, two), [active("a", &b, None)], 10, pay),
        Ok([Native, second])
    );
    // Registry order is opposite the declared dependency order.
    assert_eq!(
        resolve(
            &rules(one, two),
            [active("a", &b, Some(11)), active("z", &a, Some(9))],
            10,
            pay
        ),
        Ok([first, second])
    );
    assert_eq!(
        resolve(&rules(one, None), [], 10, pay),
        Err(Error::MissingSubscriber(0))
    );
    assert_eq!(
        resolve(&rules(None, None), [active("z", &a, None)], 10, pay),
        Err(Error::UnexpectedSubscriber)
    );
    assert_eq!(
        resolve(
            &rules(one, None),
            [active("z", &a, None), active("z", &a, Some(10))],
            10,
            pay
        ),
        Err(Error::DuplicateSubscriber(0))
    );
}

#[test]
fn tick_candidate_suspension_and_reschedule_keep_the_same_owner() {
    let m = subscribed("module");
    let table = rules(Some(owner("inst", &m)), None);
    let next = wake_after_directive(10, Some(&WakeAfterTicks { ticks: 0 }));
    assert_eq!(next, Some(11));
    for (wake, now, due) in [
        (next, 10, false),
        (next, 11, true),
        (wake_after_directive(11, Some(&Suspend)), 12, false),
    ] {
        assert_eq!(
            resolve(&table, [active("inst", &m, wake)], now, pay),
            Ok([
                Source::Wasm {
                    instance: "inst",
                    due
                },
                Source::Native
            ])
        );
    }
}

#[test]
fn tick_candidate_rejects_ambiguous_or_stale_ownership_before_dispatch() {
    let m = subscribed("module");
    let binding = Some(owner("inst", &m));
    assert_eq!(
        resolve(&rules(binding, binding), [], 10, pay),
        Err(Error::InvalidBinding(1))
    );
    let mut table = rules(binding, None);
    table[1].id = "first";
    assert_eq!(resolve(&table, [], 10, pay), Err(Error::InvalidRule(1)));
    let mut table = rules(binding, None);
    table[0].after = &["second"];
    assert_eq!(
        resolve(&table, [], 10, pay),
        Err(Error::InvalidDependency(0))
    );
    let table = rules(binding, None);
    for field in 0..3 {
        let mut changed = m.clone();
        match field {
            0 => changed.module_id.push('x'),
            1 => changed.version.push('x'),
            _ => changed.wasm_hash.push('x'),
        }
        assert_eq!(
            resolve(&table, [active("inst", &changed, None)], 10, pay),
            Err(Error::InvalidBinding(0))
        );
    }
    let mut other = m.clone();
    other.role = ModuleRole::Domain;
    assert_eq!(
        resolve(&table, [active("inst", &other, Some(1))], 10, pay),
        Err(Error::MissingSubscriber(0))
    );
    let mut visits = 0;
    let rejected = resolve(&table, [active("inst", &m, Some(10))], 10, || {
        visits += 1;
        if visits == 4 {
            Err("subscription")
        } else {
            Ok(())
        }
    });
    assert_eq!(rejected, Err(Error::Charge("subscription")));
    assert_eq!(visits, 4);
}
