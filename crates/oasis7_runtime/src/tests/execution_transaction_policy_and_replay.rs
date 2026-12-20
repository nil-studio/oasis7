use super::*;
use oasis7_wasm_abi::ModuleEffectIntent;

#[test]
fn deterministic_effect_policy_deny_commits_one_audit_event_and_replays_sequences() {
    let mut world = World::new();
    world.add_capability(CapabilityGrant::allow_all("cap_all"));
    world.set_policy(PolicySet {
        rules: vec![PolicyRule {
            when: PolicyWhen {
                effect_kind: None,
                origin_kind: None,
                cap_name: None,
            },
            decision: PolicyDecision::Deny {
                reason: "deterministic-effect-deny".to_string(),
            },
        }],
    });
    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();

    let error = world
        .emit_effect(
            "http.request",
            serde_json::json!({"url": "https://example.com/denied"}),
            "cap_all",
            EffectOrigin::System,
        )
        .expect_err("policy deny is a deterministic rejection");
    assert!(matches!(
        error,
        WorldError::PolicyDenied { ref intent_id, ref reason }
            if intent_id == "intent-1" && reason == "deterministic-effect-deny"
    ));

    let tail = &world.journal().events[journal_before.events.len()..];
    assert_eq!(tail.len(), 1, "policy deny has exactly one committed event");
    match &tail[0].body {
        WorldEventBody::PolicyDecisionRecorded(record) => {
            assert_eq!(record.intent_id, "intent-1");
            assert_eq!(record.effect_kind, "http.request");
            assert_eq!(record.cap_ref, "cap_all");
            assert!(matches!(
                record.decision,
                PolicyDecision::Deny { ref reason }
                    if reason == "deterministic-effect-deny"
            ));
        }
        other => panic!("unexpected policy-deny event: {other:?}"),
    }
    assert!(
        !tail
            .iter()
            .any(|event| matches!(event.body, WorldEventBody::EffectQueued(_)))
    );
    assert_eq!(world.pending_effects_len(), 0);
    assert_eq!(world.snapshot().next_intent_id, 2);
    assert_eq!(
        world.snapshot().intent_id_era,
        snapshot_before.intent_id_era
    );
    assert_eq!(world.snapshot().last_event_id, 1);
    assert_eq!(world.snapshot().event_id_era, snapshot_before.event_id_era);

    let replayed = World::from_snapshot(snapshot_before, world.journal().clone())
        .expect("replay deterministic policy disposition");
    assert_eq!(replayed.state(), world.state());
    assert_eq!(replayed.journal(), world.journal());
    assert_eq!(
        replayed.snapshot().next_intent_id,
        world.snapshot().next_intent_id,
        "replay must preserve the post-deny intent allocator"
    );
    assert_eq!(
        replayed.snapshot().intent_id_era,
        world.snapshot().intent_id_era
    );
    assert_eq!(
        replayed.snapshot().last_event_id,
        world.snapshot().last_event_id
    );
    assert_eq!(
        replayed.tick_consensus_records(),
        world.tick_consensus_records(),
        "replay must rebuild the policy audit consensus record"
    );
}

#[test]
fn authorization_linked_effect_queue_full_rolls_back_allowed_public_effect() {
    let effect_grant = super::super::capability_grant_v2::signed_effect_grant();
    let mut world =
        super::super::capability_grant_v2::fixture_world_with_revocations_and_budget_and_effect_grant(
            std::collections::BTreeSet::new(),
            128,
            effect_grant.clone(),
        );
    world = world.with_runtime_memory_limits(WorldRuntimeMemoryLimits {
        max_pending_effects: 1,
        ..WorldRuntimeMemoryLimits::default()
    });
    let command_grant = super::super::capability_grant_v2::signed_grant(
        super::super::capability_grant_v2::grant_json(serde_json::json!({})),
    );
    let (catalog, response) = super::super::capability_grant_v2::prepared_invocation(
        &world,
        &command_grant,
        super::super::capability_grant_v2::catalog_json(serde_json::json!({})),
        super::super::capability_grant_v2::response_json(serde_json::json!({})),
    );
    super::super::capability_grant_v2::install_invocation_context(
        &mut world,
        &command_grant,
        &catalog,
        &response,
    );
    let mut sandbox = super::super::capability_grant_v2::ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: None,
            effects: vec![ModuleEffectIntent {
                kind: "weather.publish".to_string(),
                params: serde_json::json!({"station": "station-linked"}),
                cap_ref: effect_grant.grant_id,
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 16,
        },
    };
    super::super::capability_grant_v2::execute_without_invocation_context(
        &mut world,
        command_grant,
        catalog,
        response,
        &mut sandbox,
    )
    .expect("trusted command creates an authorization-linked pending effect");
    assert_eq!(world.pending_effects_len(), 1);
    let linked_intent = world
        .snapshot()
        .pending_effects
        .first()
        .expect("linked pending effect")
        .intent_id
        .clone();
    assert!(
        world
            .capability_effect_receipt_links()
            .contains_key(&linked_intent)
    );

    world.add_capability(CapabilityGrant::allow_all("cap_all"));
    world.set_policy(PolicySet::allow_all());
    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();
    let consensus_before = world.tick_consensus_records().to_vec();
    let rejection_audit_before = world.tick_consensus_rejection_audit_events().to_vec();
    let backpressure_before = world.runtime_backpressure_stats().clone();

    let error = world
        .emit_effect(
            "http.request",
            serde_json::json!({"url": "https://example.com/blocked-by-linked-queue"}),
            "cap_all",
            EffectOrigin::System,
        )
        .expect_err("authorization-linked queue must reject a new allowed effect");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { ref reason }
            if reason.contains("authorization-linked")
    ));
    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(world.journal(), &journal_before);
    assert_eq!(world.tick_consensus_records(), consensus_before.as_slice());
    assert_eq!(
        world.tick_consensus_rejection_audit_events(),
        rejection_audit_before.as_slice()
    );
    assert_eq!(world.runtime_backpressure_stats(), &backpressure_before);
    assert_eq!(world.pending_effects_len(), 1);
    assert!(
        world
            .capability_effect_receipt_links()
            .contains_key(&linked_intent)
    );
}

#[test]
fn successful_rule_decision_publication_replays_consensus_equivalently() {
    let mut world = World::new();
    let stable_snapshot = world.snapshot();

    world
        .record_rule_decision(
            RuleDecisionRecord {
                action_id: 7,
                module_id: "rule.transaction-regression".to_string(),
                stage: ModuleSubscriptionStage::PreAction,
                verdict: RuleVerdict::Allow,
                override_action: None,
                cost: ResourceDelta::default(),
                notes: vec!["publication-failure-regression".to_string()],
            },
            None,
        )
        .expect("successful rule decision publication");

    let record = world
        .latest_tick_consensus_record()
        .expect("rule decision must publish a tick consensus record");
    assert_eq!(
        record.block.header.state_root,
        world
            .current_state_root_hash()
            .expect("compute post-publication state root")
    );

    let restored = World::from_snapshot(stable_snapshot, world.journal().clone())
        .expect("replay rule decision publication");
    assert_eq!(restored.state(), world.state());
    assert_eq!(restored.journal(), world.journal());
    assert_eq!(
        restored.latest_tick_consensus_record(),
        world.latest_tick_consensus_record()
    );
}

#[test]
fn prepared_body_publication_commits_consensus_root_after_domain_routing() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "body-root-regression-agent".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register body root regression agent");

    let view = BodyKernelView {
        mass_kg: 120,
        radius_cm: 80,
        thrust_limit: 200,
        cross_section_cm2: 4_000,
    };
    world
        .record_body_attributes_update(
            "body-root-regression-agent",
            view,
            "state-root-regression",
            None,
        )
        .expect("publish body attributes update");

    let record = world
        .latest_tick_consensus_record()
        .expect("body update must publish a tick consensus record");
    assert_eq!(
        record.block.header.state_root,
        world
            .current_state_root_hash()
            .expect("compute post-publication state root"),
        "prepared consensus root must include all canonical state changes from domain routing"
    );
}

#[test]
fn prepared_body_publication_replays_to_equivalent_state_and_consensus() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "body-replay-regression-agent".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register body replay regression agent");
    let stable_snapshot = world.snapshot();

    let view = BodyKernelView {
        mass_kg: 120,
        radius_cm: 80,
        thrust_limit: 200,
        cross_section_cm2: 4_000,
    };
    world
        .record_body_attributes_update(
            "body-replay-regression-agent",
            view,
            "replay-regression",
            None,
        )
        .expect("publish body attributes update");

    let restored = World::from_snapshot(stable_snapshot, world.journal().clone())
        .expect("replay body attributes update");
    assert_eq!(restored.state(), world.state());
    assert_eq!(restored.journal(), world.journal());
    assert_eq!(
        restored
            .current_state_root_hash()
            .expect("compute replayed state root"),
        world
            .current_state_root_hash()
            .expect("compute live state root")
    );
    assert_eq!(
        restored.latest_tick_consensus_record(),
        world.latest_tick_consensus_record(),
        "replay must rebuild the same consensus record as live publication"
    );
}

#[test]
fn rejected_body_publication_failure_after_prepare_is_unpublished() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "body-rejected-publication-regression-agent".to_string(),
        pos: pos(0, 0),
    });
    world
        .step()
        .expect("register body rejection regression agent");

    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();
    let consensus_before = world.tick_consensus_records().to_vec();
    let rejection_audit_before = world.tick_consensus_rejection_audit_events().to_vec();
    let mailbox_before = world
        .state()
        .agents
        .get("body-rejected-publication-regression-agent")
        .expect("body rejection regression agent")
        .mailbox
        .clone();

    // This failpoint is after event id/era, journal/backpressure and
    // consensus candidate preparation, before canonical installation. The
    // rejection path must use the same atomic append seam as body updates.
    world.fail_next_append_after_publication_prepare_for_test();
    world
        .record_body_attributes_reject(
            "body-rejected-publication-regression-agent",
            "invalid body attributes",
            None,
        )
        .expect_err("injected rejection publication failure must abort the transition");

    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(
        world.snapshot().last_event_id,
        snapshot_before.last_event_id
    );
    assert_eq!(world.snapshot().event_id_era, snapshot_before.event_id_era);
    assert_eq!(world.journal(), &journal_before);
    assert_eq!(world.tick_consensus_records(), consensus_before.as_slice());
    assert_eq!(
        world.tick_consensus_rejection_audit_events(),
        rejection_audit_before.as_slice()
    );
    assert_eq!(
        world
            .state()
            .agents
            .get("body-rejected-publication-regression-agent")
            .expect("body rejection regression agent")
            .mailbox,
        mailbox_before
    );
}

#[test]
fn successful_staged_step_preserves_snapshot_journal_replay_equivalence() {
    let mut world = World::new();
    world.submit_action(Action::RegisterAgent {
        agent_id: "replay-agent".to_string(),
        pos: pos(0, 0),
    });
    world.step().expect("register replay agent");
    let stable_snapshot = world.snapshot();

    world.submit_action(Action::MoveAgent {
        agent_id: "replay-agent".to_string(),
        to: pos(4, 7),
    });
    world.step().expect("commit staged move");

    let restored = World::from_snapshot(stable_snapshot, world.journal().clone())
        .expect("replay staged transition");
    assert_eq!(restored.state(), world.state());
    assert_eq!(restored.journal(), world.journal());
    assert_eq!(
        restored.current_state_root_hash().expect("restored root"),
        world.current_state_root_hash().expect("live root")
    );
}
