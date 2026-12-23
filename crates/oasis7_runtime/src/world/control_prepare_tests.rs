use super::*;
use crate::{Action, CapabilityGrant, EffectOrigin, EffectReceipt, PolicySet, ReceiptSigner};
use oasis7_agent_api::world_action::GeoPos;
use serde_json::json;
fn effect(id: &str, era: Option<u64>) -> EffectIntent {
    EffectIntent {
        birth_era: era,
        intent_id: id.into(),
        kind: "http.request".into(),
        params: json!({"float": 1.25}),
        cap_ref: "cap".into(),
        origin: EffectOrigin::System,
    }
}
fn link() -> CapabilityEffectReceiptLink {
    CapabilityEffectReceiptLink {
        authorization_receipt_id: "audit".into(),
    }
}
fn action(agent: &str) -> Action {
    Action::MoveAgent {
        agent_id: agent.into(),
        to: GeoPos::new(1, 2, 3),
    }
}
fn snapshot(world: &World) -> Vec<u8> {
    serde_json::to_vec(&world.snapshot()).unwrap()
}
#[test]
fn same_projection_prefix_sees_links_and_move_install_preserves_prepared_buffers() {
    let mut world = World::new();
    world.runtime_memory_limits.max_pending_effects = 2;
    world
        .push_pending_effect_bounded(effect("protected", None))
        .unwrap();
    world
        .push_pending_effect_bounded(effect("evict", None))
        .unwrap();
    let before = snapshot(&world);
    let mut projection = HotControlProjection::new(&world);
    projection.replace_links(BTreeMap::from([("protected".into(), link())]));
    projection.push_effect(effect("third", None)).unwrap();
    projection.push_effect(effect("last", None)).unwrap();
    assert_eq!(
        projection
            .effects()
            .iter()
            .map(|v| v.intent_id.as_str())
            .collect::<Vec<_>>(),
        vec!["protected", "last"]
    );
    let ready = projection.finish();
    assert_eq!(snapshot(&world), before);
    let pointer = ready.effects.as_ref().unwrap().as_slices().0.as_ptr();
    let entry = ready.links.as_ref().unwrap().values().next().unwrap() as *const _;
    RootInstallContext::new(&mut world).install_control(ready);
    assert_eq!(world.pending_effects.as_slices().0.as_ptr(), pointer);
    assert_eq!(
        world
            .capability_effect_receipt_links
            .values()
            .next()
            .unwrap() as *const _,
        entry
    );
    assert_eq!(world.runtime_backpressure_stats.pending_effects_evicted, 2);
    assert_eq!(world.pending_effects[0].params, json!({"float":1.25}));
    let original = snapshot(&world);
    let mut projection = HotControlProjection::new(&world);
    projection.replace_links(BTreeMap::from([
        ("protected".into(), link()),
        ("last".into(), link()),
    ]));
    assert_control_prepare_err(
        &projection.push_effect(effect("rejected", None)),
        "projection.push_effect(effect(\"rejected\", None))",
    );
    drop(projection);
    assert_eq!(snapshot(&world), original);
}
#[test]
fn matching_receipt_identity_removes_every_duplicate_but_preserves_the_other_era() {
    let mut world = World::new();
    for value in [
        effect("same", None),
        effect("same", None),
        effect("same", Some(1)),
    ] {
        world.push_pending_effect_bounded(value).unwrap();
    }
    world
        .inflight_effects
        .insert("same".into(), effect("same", None));
    world
        .capability_effect_receipt_links
        .insert("same".into(), link());
    let before = snapshot(&world);
    let mut projection = HotControlProjection::new(&world);
    assert!(projection.remove_effect("same"));
    projection.remove_link("same");
    assert!(!projection.remove_effect("unknown"));
    let ready = projection.finish();
    assert_eq!(snapshot(&world), before);
    RootInstallContext::new(&mut world).install_control(ready);
    assert_eq!(world.pending_effects.len(), 1);
    assert_eq!(world.pending_effects[0].birth_era, Some(1));
    assert!(world.inflight_effects.is_empty());
    assert!(world.capability_effect_receipt_links.is_empty());
}
#[test]
fn nonfallible_hot_actions_and_dispatch_keep_original_fifo_allocator_and_storage() {
    let mut world = World::new();
    world.pending_actions.reserve(8);
    let pointer = world.pending_actions.as_slices().0.as_ptr();
    world.next_action_id = u64::MAX;
    world.next_action_id_era = 7;
    assert_eq!(world.submit_action(action("first")), u64::MAX);
    assert_eq!(world.submit_action(action("second")), 1);
    assert_eq!((world.next_action_id, world.next_action_id_era), (2, 8));
    assert_eq!(world.pending_actions.as_slices().0.as_ptr(), pointer);
    world.runtime_memory_limits.max_pending_actions = 1;
    world.enforce_pending_action_limit();
    assert_eq!(world.pending_actions.front().unwrap().id, 1);
    assert_eq!(world.runtime_backpressure_stats.pending_actions_evicted, 1);
    world.pending_effects.reserve(8);
    world
        .push_pending_effect_bounded(effect("one", None))
        .unwrap();
    world
        .push_pending_effect_bounded(effect("two", None))
        .unwrap();
    let pointer = world.pending_effects.as_slices().0.as_ptr();
    assert_eq!(world.take_next_effect().unwrap().intent_id, "one");
    assert_eq!(
        world.pending_effects.as_slices().0.as_ptr(),
        pointer.wrapping_add(1)
    );
    world
        .inflight_effects
        .insert("two".into(), effect("two", None));
    assert!(world.take_next_effect().is_none());
    assert_eq!(world.pending_effects.front().unwrap().intent_id, "two");
}
fn alternative(id: u64) -> serde_json::Value {
    json!({"agent_id":"agent","authorization":{"action_id":id,"execution_id":"execution"},"outcome":null,"candidates":[{"candidate_id":"candidate","to":{"x_cm":1,"y_cm":2,"z_cm":3}}],"confirmation":{"candidate_id":"candidate"}})
}
#[test]
fn safe_alternative_actions_are_complete_before_move_install_and_bad_preparation_is_atomic() {
    let mut world = World::new();
    world.next_action_id = u64::MAX;
    world.next_action_id_era = 4;
    let before = snapshot(&world);
    let next = BTreeMap::from([
        ("a".into(), alternative(u64::MAX)),
        ("b".into(), alternative(1)),
    ]);
    let mut projection = HotControlProjection::new(&world);
    projection
        .prepare_safe_alternatives(&BTreeMap::new(), &next)
        .unwrap();
    let ready = projection.finish();
    assert_eq!(snapshot(&world), before);
    let pointer = ready.actions.as_ref().unwrap().as_slices().0.as_ptr();
    RootInstallContext::new(&mut world).install_control(ready);
    assert_eq!(world.pending_actions.as_slices().0.as_ptr(), pointer);
    assert_eq!((world.next_action_id, world.next_action_id_era), (2, 5));
    assert_eq!(
        world
            .pending_actions
            .iter()
            .map(|a| a.id)
            .collect::<Vec<_>>(),
        vec![u64::MAX, 1]
    );
    let mut projection = HotControlProjection::new(&world);
    projection.prepare_safe_alternatives(&next, &next).unwrap();
    assert!(projection.finish().actions.is_none());
    let before = snapshot(&world);
    let mut invalid = alternative(2);
    invalid["candidates"] = json!([]);
    let mut projection = HotControlProjection::new(&world);
    assert_control_prepare_err(
        &projection.prepare_safe_alternative(None, &invalid),
        "projection.prepare_safe_alternative(None, &invalid)",
    );
    drop(projection);
    assert_eq!(snapshot(&world), before);
    let mut outcome = next["a"].clone();
    outcome["outcome"] = json!({"event_id":7});
    let mut projection = HotControlProjection::new(&world);
    projection.prepare_safe_alternative(None, &outcome).unwrap();
    let ready = projection.finish();
    RootInstallContext::new(&mut world).install_control(ready);
    assert_eq!(
        world
            .pending_actions
            .iter()
            .map(|a| a.id)
            .collect::<Vec<_>>(),
        vec![1]
    );
}
#[test]
fn real_effect_publication_and_receipt_late_fail_leave_the_original_world_and_retry() {
    let mut world = World::new();
    world.add_capability(CapabilityGrant::allow_all("cap"));
    world.set_policy(PolicySet::allow_all());
    world.set_receipt_signer(ReceiptSigner::hmac_sha256(b"fixture"));
    let before = snapshot(&world);
    world.fail_next_append_after_publication_prepare_for_test();
    assert_control_prepare_err(
        &world.emit_effect("http.request", json!({"n":1}), "cap", EffectOrigin::System),
        "world .emit_effect(\"http.request\", json!({\"n\":1}), \"cap\", EffectOrigi...",
    );
    assert_eq!(snapshot(&world), before);
    let id = world
        .emit_effect("http.request", json!({"n":1}), "cap", EffectOrigin::System)
        .unwrap();
    assert_eq!(world.take_next_effect().unwrap().intent_id, id);
    let receipt = EffectReceipt {
        birth_era: None,
        world: None,
        intent_payload_digest: None,
        intent_id: id,
        status: "ok".into(),
        payload: json!({}),
        cost_cents: Some(1),
        signature: None,
    };
    let before = snapshot(&world);
    world.fail_next_append_after_publication_prepare_for_test();
    assert_control_prepare_err(
        &world.ingest_receipt(receipt.clone()),
        "world.ingest_receipt(receipt.clone())",
    );
    assert_eq!(snapshot(&world), before);
    world.ingest_receipt(receipt).unwrap();
    assert!(world.pending_effects.is_empty());
    assert!(world.inflight_effects.is_empty());
}

fn assert_control_prepare_err<T, E: std::fmt::Debug>(
    result: &std::result::Result<T, E>,
    context: impl std::fmt::Display,
) {
    match result {
        Ok(_) => panic!("expected {context} to fail"),
        Err(err) => {
            let rendered = format!("{err:?}");
            assert!(
                !rendered.trim().is_empty(),
                "{context} returned empty error"
            );
        }
    }
}
