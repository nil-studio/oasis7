use super::*;

#[test]
fn stale_capability_context_replay_ignores_unrelated_module_state_tail() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);

    let stale_snapshot = world.snapshot();
    let mut journal = world.journal().clone();
    journal.append(WorldEvent {
        id: stale_snapshot.last_event_id + 1,
        time: world.state().time,
        caused_by: None,
        body: WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: "module.unrelated".to_string(),
            trace_id: "unrelated-tail".to_string(),
            state: vec![0x77],
        }),
    });

    assert_eq!(stale_snapshot.journal_len + 1, journal.len());
    assert!(stale_snapshot.capability_authorization_receipts.is_empty());
    assert!(!stale_snapshot.capability_invocation_contexts.is_empty());
    let recovered = World::from_snapshot(stale_snapshot, journal)
        .expect("unrelated module state tail must not look like a missing capability commit");
    assert_eq!(
        recovered.state().module_states.get("module.unrelated"),
        Some(&vec![0x77])
    );
    assert_eq!(recovered.capability_invocation_contexts().len(), 1);
}

#[test]
fn completed_context_replay_ignores_ordinary_trusted_trace_tail() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let trusted_trace_id = format!("trusted-command-{}", response.response_nonce);
    execute_without_invocation_context(
        &mut world,
        grant,
        catalog,
        response,
        &mut RecordingSandbox::default(),
    )
    .expect("the completed capability context should have a durable receipt");

    let stale_snapshot = world.snapshot();
    assert!(!stale_snapshot.capability_authorization_receipts.is_empty());
    let mut journal = world.journal().clone();
    let next_event_id = journal
        .events
        .last()
        .map(|event| event.id.saturating_add(1))
        .expect("completed command should leave a journal tail");
    journal.append(WorldEvent {
        id: next_event_id,
        time: world.state().time,
        caused_by: None,
        body: WorldEventBody::ModuleStateUpdated(oasis7_wasm_abi::ModuleStateUpdate {
            module_id: MODULE_ID.to_string(),
            trace_id: trusted_trace_id,
            state: vec![0x7a],
        }),
    });

    let recovered = World::from_snapshot(stale_snapshot, journal).expect(
        "a completed context must not turn an ordinary matching trace into JournalMismatch",
    );
    assert_eq!(
        recovered.state().module_states.get(MODULE_ID),
        Some(&vec![0x7a]),
        "the ordinary module update should still replay after the completed context"
    );
}

#[test]
fn trusted_executor_rejects_future_issued_grant_before_sandbox() {
    let mut world = fixture_world();
    let future_tick = world.state().time.saturating_add(1);
    let grant = signed_grant(grant_json(json!({
        "issued_at_tick": future_tick
    })));
    install_budget_for_grant(&mut world, &grant, 128);
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = RecordingSandbox::default();

    let error =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect_err("future-issued grant must fail closed");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert_eq!(sandbox.calls, 0);
}

#[test]
fn trusted_executor_rejects_catalog_entry_without_grant_eligibility() {
    let base_world = fixture_world();
    for eligible_grant_ids in [json!([]), json!(["grant-not-issued-to-this-command"])] {
        let mut world = base_world.clone();
        let grant = signed_grant(grant_json(json!({})));
        let (catalog, response) = prepared_invocation(
            &world,
            &grant,
            catalog_json(json!({
                "entries": [{
                    "module_id": MODULE_ID,
                    "module_version": MODULE_VERSION,
                    "namespace": "weather",
                    "command": "observe",
                    "schema_version": 1,
                    "schema_hash": SCHEMA_HASH,
                    "max_payload_bytes": 128,
                    "eligible_grant_ids": eligible_grant_ids
                }]
            })),
            response_json(json!({})),
        );
        install_invocation_context(&mut world, &grant, &catalog, &response);
        let mut sandbox = RecordingSandbox::default();

        let error =
            execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
                .expect_err("catalog eligibility must be checked against the live entry");
        assert!(matches!(
            error,
            WorldError::CapabilityAuthorizationDenied { .. }
        ));
        assert_eq!(sandbox.calls, 0);
    }
}

#[test]
fn trusted_executor_rejects_omitted_selector_for_targeted_command() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let payload = serde_json::to_vec(&json!({
        "entity_id": "station-1",
        "resource_id": "weather.read"
    }))
    .expect("encode targeted command payload");
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({
            "envelope": {"payload": payload}
        })),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = RecordingSandbox::default();

    let error =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect_err("an omitted selector must not act as a target wildcard");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert_eq!(sandbox.calls, 0);
}

#[test]
fn snapshot_restore_rejects_missing_authorization_root_with_v2_state() {
    let world = fixture_world();
    let mut snapshot = world.snapshot();
    snapshot.capability_authorization_root.clear();

    let error = World::from_snapshot(snapshot, world.journal().clone())
        .expect_err("populated v2 state must not permit root recomputation");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
}

#[test]
fn trusted_executor_rejects_agent_subject_without_live_owner_generation() {
    let cases = [
        ("agent-missing", "owner-7", 1_u64),
        (SUBJECT_ID, "stale-owner", 1_u64),
        (SUBJECT_ID, "owner-7", 99_u64),
    ];
    let base_world = fixture_world();
    for (agent_id, owner_binding, generation) in cases {
        let mut world = base_world.clone();
        let subject = json!({
            "kind": "agent",
            "agent_id": agent_id,
            "owner_binding": owner_binding,
            "generation": generation
        });
        let grant = signed_grant(grant_json(json!({"subject": subject.clone()})));
        install_budget_for_grant(&mut world, &grant, 128);
        let (catalog, response) = prepared_invocation(
            &world,
            &grant,
            catalog_json(json!({"subject": subject.clone()})),
            response_json(json!({"subject": subject})),
        );
        install_invocation_context(&mut world, &grant, &catalog, &response);
        let mut sandbox = RecordingSandbox::default();

        let error =
            execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
                .expect_err("agent authorization requires a live owner/generation binding");
        assert!(matches!(
            error,
            WorldError::CapabilityAuthorizationDenied { .. }
        ));
        assert_eq!(sandbox.calls, 0);
    }
}

#[test]
fn trusted_executor_rejects_unknown_module_instance_subject() {
    let mut world = fixture_world();
    let subject = json!({
        "kind": "module",
        "module_id": MODULE_ID,
        "module_version": MODULE_VERSION,
        "instance_id": "forged-module-instance"
    });
    let grant = signed_grant(grant_json(json!({"subject": subject.clone()})));
    install_budget_for_grant(&mut world, &grant, 128);
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({"subject": subject.clone()})),
        response_json(json!({"subject": subject})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = RecordingSandbox::default();

    let error =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect_err("module subject must identify a live active instance");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert_eq!(sandbox.calls, 0);
}

#[test]
fn trusted_executor_receipt_world_head_includes_command_commit() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = RecordingSandbox::default();
    let receipt =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect("trusted command should commit");

    let last_event = world.journal().events.last().expect("command commit event");
    assert!(matches!(
        last_event.body,
        WorldEventBody::CapabilityAuthorization(
            CapabilityAuthorizationEvent::CommandCommitted { .. }
        )
    ));
    assert_eq!(receipt.world_head_after, Some(last_event.id));
}

#[test]
fn trusted_executor_failure_after_prepare_publishes_no_observable_delta() {
    let mut world = fixture_world();
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let snapshot_before = world.snapshot();
    let journal_before = world.journal().clone();
    let consensus_before = world.tick_consensus_records().to_vec();
    let mut sandbox = ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0x52]),
            effects: Vec::new(),
            emits: vec![oasis7_wasm_abi::ModuleEmit {
                kind: "trusted.prepare.failure".to_string(),
                payload: json!({"prepared": true}),
            }],
            tick_lifecycle: None,
            output_bytes: 8,
        },
    };

    world.fail_next_append_after_publication_prepare_for_test();
    execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
        .expect_err("injected post-prepare failure must abort trusted command publication");

    assert_eq!(world.snapshot(), snapshot_before);
    assert_eq!(world.journal(), &journal_before);
    assert_eq!(world.tick_consensus_records(), consensus_before.as_slice());
}

#[test]
fn trusted_executor_rejects_linked_effect_queue_overflow_atomically() {
    let effect_grant = signed_effect_grant_with_selectors();
    let mut world = fixture_world_with_revocations_and_budget_and_effect_grant(
        BTreeSet::new(),
        128,
        effect_grant.clone(),
    )
    .with_runtime_memory_limits(WorldRuntimeMemoryLimits {
        max_pending_effects: 1,
        ..WorldRuntimeMemoryLimits::default()
    });
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let before = world.snapshot();
    let mut sandbox = ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0x51]),
            effects: vec![
                ModuleEffectIntent {
                    kind: "weather.publish".to_string(),
                    params: json!({"entity_id": "station-1", "resource_id": "weather.read"}),
                    cap_ref: effect_grant.grant_id.clone(),
                    cap_slot: None,
                },
                ModuleEffectIntent {
                    kind: "weather.publish".to_string(),
                    params: json!({"entity_id": "station-1", "resource_id": "weather.read"}),
                    cap_ref: effect_grant.grant_id,
                    cap_slot: None,
                },
            ],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        },
    };

    let error =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect_err("bounded linked-effect overflow must fail deterministically");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert_eq!(
        world.snapshot(),
        before,
        "debit and queued effects must roll back together"
    );
}

#[test]
fn trusted_executor_rejects_command_selector_target_mismatch_before_sandbox() {
    let cases = [
        (
            "entity target mismatch",
            json!({
                "entity_id": "station-2",
                "resource_id": "weather.read"
            }),
        ),
        (
            "resource target mismatch",
            json!({
                "entity_id": "station-1",
                "resource_id": "weather.write"
            }),
        ),
    ];
    let base_world = fixture_world();
    for (label, payload) in cases {
        let mut world = base_world.clone();
        let grant = signed_grant(grant_json(json!({
            "issued_at_tick": 0,
            "scope": {
                "entity_selector": ["station-1"],
                "resource_selector": ["weather.read"]
            }
        })));
        install_budget_for_grant(&mut world, &grant, 128);
        let payload = serde_json::to_vec(&payload).expect("encode selector target payload");
        let (catalog, response) = prepared_invocation(
            &world,
            &grant,
            catalog_json(json!({})),
            response_json(json!({
                "envelope": {"payload": payload}
            })),
        );
        install_invocation_context(&mut world, &grant, &catalog, &response);
        let mut sandbox = RecordingSandbox::default();

        let error =
            execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
                .expect_err(label);
        assert!(matches!(
            error,
            WorldError::CapabilityAuthorizationDenied { .. }
        ));
        assert_eq!(sandbox.calls, 0, "{label} must fail before sandbox");
    }
}

#[test]
fn trusted_executor_rejects_effect_selector_target_mismatch_before_commit() {
    let effect_grant = signed_effect_grant_with_selectors();
    let mut world = fixture_world_with_revocations_and_budget_and_effect_grant(
        BTreeSet::new(),
        128,
        effect_grant.clone(),
    );
    let grant = signed_grant(grant_json(json!({})));
    let (catalog, response) = prepared_invocation(
        &world,
        &grant,
        catalog_json(json!({})),
        response_json(json!({})),
    );
    install_invocation_context(&mut world, &grant, &catalog, &response);
    let mut sandbox = ConfiguredSandbox {
        calls: 0,
        output: ModuleOutput {
            new_state: Some(vec![0xee]),
            effects: vec![ModuleEffectIntent {
                kind: "weather.publish".to_string(),
                params: json!({
                    "entity_id": "station-2",
                    "resource_id": "weather.read"
                }),
                cap_ref: effect_grant.grant_id,
                cap_slot: None,
            }],
            emits: Vec::new(),
            tick_lifecycle: None,
            output_bytes: 0,
        },
    };

    let error =
        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect_err("effect target outside the selector must fail closed");
    assert!(matches!(
        error,
        WorldError::CapabilityAuthorizationDenied { .. }
    ));
    assert_eq!(world.pending_effects_len(), 0);
    assert!(world.capability_nonce_records().is_empty());
    assert!(world.capability_authorization_receipts().is_empty());
}

#[test]
fn trusted_executor_preserves_module_and_system_subject_provenance() {
    let cases = [
        (
            json!({
                "kind": "module",
                "module_id": MODULE_ID,
                "module_version": MODULE_VERSION,
                "instance_id": "module.weather#1"
            }),
            ModuleCallCaller::Module {
                module_id: MODULE_ID.to_string(),
            },
        ),
        (
            json!({
                "kind": "system",
                "system_id": "system-weather",
                "epoch": 1
            }),
            ModuleCallCaller::System {
                system_id: "system-weather".to_string(),
            },
        ),
    ];
    let base_world = fixture_world();
    for (subject, expected_caller) in cases {
        let mut world = base_world.clone();
        let grant = signed_grant(grant_json(json!({
            "issued_at_tick": 0,
            "subject": subject,
            "scope": {
                "entity_selector": null,
                "resource_selector": null
            }
        })));
        install_budget_for_grant(&mut world, &grant, 128);
        let subject = serde_json::to_value(&grant.subject).expect("encode capability subject");
        let (catalog, response) = prepared_invocation(
            &world,
            &grant,
            catalog_json(json!({"subject": subject.clone()})),
            response_json(json!({"subject": subject})),
        );
        install_invocation_context(&mut world, &grant, &catalog, &response);
        let mut sandbox = ProvenanceSandbox::default();

        execute_without_invocation_context(&mut world, grant, catalog, response, &mut sandbox)
            .expect("subject-specific command should execute");
        assert_eq!(sandbox.requests.len(), 1);
        let input: ModuleCallInput = serde_cbor::from_slice(&sandbox.requests[0].input)
            .expect("decode trusted module call input");
        assert_eq!(input.ctx.caller, expected_caller);
    }
}
