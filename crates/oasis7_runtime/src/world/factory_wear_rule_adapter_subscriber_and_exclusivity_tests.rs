#![allow(unused_imports, dead_code)]
use super::*;

struct EmittingSubscriberSandbox;
impl ModuleSandbox for EmittingSubscriberSandbox {
    fn call(&mut self, request: &ModuleCallRequest) -> Result<ModuleOutput, ModuleCallFailure> {
        let decoded: ModuleCallInput =
            serde_cbor::from_slice(&request.input).expect("decode subscriber input");
        assert!(decoded.event.is_some());
        Ok(ModuleOutput {
            new_state: None,
            effects: Vec::new(),
            emits: vec![ModuleEmit {
                kind: "audit.wear_seen".to_owned(),
                payload: serde_json::json!({"ok": true}),
            }],
            tick_lifecycle: None,
            output_bytes: 32,
        })
    }
}

#[test]
fn event_ids_41_42_zero_loss_skip_subscriber_after_42_and_823500_repair_with_legacy_materials() {
    let mut world = World::new();
    world.state.time = 5;
    world.state.agents.insert(
        "builder".to_owned(),
        AgentCell::new(AgentState::new("builder", GeoPos::new(0, 0, 0)), 0),
    );
    world.state.factories = BTreeMap::from([
        (
            "factory-a".to_owned(),
            make_factory("factory-a", "site-a", 800_000, 1, 2, 0),
        ),
        (
            "factory-b-zero".to_owned(),
            make_factory("factory-b-zero", "site-b", 800_000, 0, 2, 0),
        ),
        (
            "factory-c".to_owned(),
            make_factory("factory-c", "site-c", 800_000, 1, 2, 0),
        ),
    ]);
    world
        .state
        .pending_recipe_jobs
        .insert(7, make_pending_job(7, "factory-a", 8));
    world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    world.state.materials.insert("hardware_part".to_owned(), 3);

    let wasm_bytes = b"\0asm\x01\0\0\0";
    let wasm_hash = crate::util::sha256_hex(wasm_bytes);
    world
        .register_module_artifact(wasm_hash.clone(), wasm_bytes)
        .expect("register subscriber dummy artifact");
    let source_hash = crate::util::sha256_hex(b"m.test.wear_subscriber.src");
    let build_manifest_hash = crate::util::sha256_hex(b"m.test.wear_subscriber.build");
    let id_hash = crate::util::sha256_hex(
        format!("m.test.wear_subscriber:{source_hash}:{build_manifest_hash}").as_bytes(),
    );
    let manifest = ModuleManifest {
        module_id: "m.test.wear_subscriber".to_owned(),
        name: "WearSubscriber".to_owned(),
        version: "0.1.0".to_owned(),
        kind: ModuleKind::Pure,
        role: ModuleRole::Domain,
        wasm_hash,
        interface_version: "wasm-1".to_owned(),
        artifact_identity: Some(ModuleArtifactIdentity {
            source_hash,
            build_manifest_hash,
            signer_node_id: "test.signer".to_owned(),
            signature_scheme: "identity_hash_v1".to_owned(),
            artifact_signature: format!("idhash:{id_hash}"),
        }),
        exports: vec!["call".to_owned()],
        subscriptions: vec![ModuleSubscription {
            event_kinds: vec!["domain.economy.factory_durability_changed".to_owned()],
            action_kinds: Vec::new(),
            stage: Some(ModuleSubscriptionStage::PostEvent),
            filters: None,
        }],
        required_caps: Vec::new(),
        abi_contract: Default::default(),
        limits: ModuleLimits {
            max_mem_bytes: 4 << 20,
            max_gas: 100_000,
            max_call_rate: 16,
            max_output_bytes: 16_384,
            max_effects: 0,
            max_emits: 4,
        },
    };
    let changes = oasis7_wasm_abi::ModuleChangeSet {
        register: vec![manifest.clone()],
        activate: vec![oasis7_wasm_abi::ModuleActivation {
            module_id: manifest.module_id.clone(),
            version: manifest.version.clone(),
        }],
        ..Default::default()
    };
    let manifest_doc = Manifest {
        version: world.manifest().version.saturating_add(1),
        content: serde_json::json!({ "module_changes": changes }),
    };
    let pid = world
        .propose_manifest_update(manifest_doc, "author")
        .expect("propose subscriber");
    world.shadow_proposal(pid).expect("shadow subscriber");
    world
        .approve_proposal(pid, "approver", crate::ProposalDecision::Approve)
        .expect("approve subscriber");
    world.apply_proposal(pid).expect("apply subscriber");
    world.next_event_id = 41;

    let mut runner = WireFaithfulFactoryWearRunner::new();
    let staged = execute_compiled_factory_wear(&world, 5, 16, 2, &mut runner)
        .expect("stage 3-row factory wear");
    assert_eq!(staged.frozen_rows().len(), 3);
    assert!(staged.frozen_rows()[1].exempt);
    assert_eq!(staged.frozen_rows()[1].jobs, 0);
    assert_eq!(staged.staged_event_bodies().len(), 2);

    let mut sb = EmittingSubscriberSandbox;
    let applied = staged
        .apply_to_world_candidate(&mut world, Some(&mut sb))
        .expect("apply and route");
    assert_eq!(applied.original_events.len(), 2);
    assert_eq!(applied.original_events[0].id, 41);
    assert_eq!(applied.original_events[1].id, 42);
    assert!(applied.original_events[0].caused_by.is_none());
    assert!(applied.original_events[1].caused_by.is_none());

    let subscriber_events: Vec<_> = world.journal.events.iter().filter(|e| e.id > 42).collect();
    assert!(
        !subscriber_events.is_empty(),
        "subscriber emit must be recorded strictly after original event 42"
    );
    assert_eq!(subscriber_events[0].id, 43);

    assert_eq!(world.state.factories["factory-a"].durability_ppm, 798_500);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        3
    );

    let maintain = crate::ActionEnvelope {
        id: 99,
        action: Action::MaintainFactory {
            operator_agent_id: "builder".to_owned(),
            factory_id: "factory-a".to_owned(),
            parts: 1,
        },
        governance_authorization: None,
        committed_recipe_origin: None,
    };
    let body = world.action_to_event(&maintain).expect("maintain action");
    assert!(matches!(
        body,
        WorldEventBody::Domain(DomainEvent::FactoryMaintained {
            durability_ppm: 823_500,
            consumed_parts: 1,
            consume_ledger: MaterialLedgerId::World,
            ..
        })
    ));
    world
        .append_event(body, Some(CausedBy::Action(maintain.id)))
        .expect("append maintain event");
    assert_eq!(world.state.factories["factory-a"].durability_ppm, 823_500);
    assert_eq!(
        world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        2
    );
    assert_eq!(world.state.materials.get("hardware_part").copied(), Some(2));
}

#[test]
fn duplicate_embedded_ids_across_batches_missing_outer_key_and_empty_or_all_zero_invariants() {
    let mut empty_world = World::new();
    empty_world.state.time = 10;
    empty_world
        .state
        .material_ledgers
        .remove(&MaterialLedgerId::World);
    empty_world
        .state
        .materials
        .insert("hardware_part".to_owned(), 3);
    let mut empty_runner = WireFaithfulFactoryWearRunner::new();
    let empty_staged = execute_compiled_factory_wear(&empty_world, 10, 16, 2, &mut empty_runner)
        .expect("empty world");
    assert_eq!(empty_runner.calls, 0);
    assert!(empty_staged.staged_event_bodies().is_empty());
    empty_staged
        .apply_to_world_candidate(&mut empty_world, None)
        .expect("apply empty");
    assert!(
        !empty_world
            .state
            .material_ledgers
            .contains_key(&MaterialLedgerId::World)
    );

    let mut zero_world = empty_world.clone();
    zero_world.state.factories.insert(
        "f-new".to_owned(),
        make_factory("f-new", "site-1", 1_000_000, 1, 2, 10),
    );
    let mut reader_called = false;
    {
        let mut adapter =
            FactoryWearDomainAdapter::with_workload_reader(&zero_world, 10, |_, _| {
                reader_called = true;
                Ok(BTreeMap::new())
            });
        let frozen = adapter
            .freeze(
                &sample_binding(),
                &factory_wear_source_descriptor_v1(),
                16,
                5,
            )
            .expect("freeze exempt row");
        assert_eq!(frozen.row_count(), 1);
        drop(adapter);
        assert!(!reader_called);
    }
    let mut zero_runner = WireFaithfulFactoryWearRunner::new();
    let zero_staged = execute_compiled_factory_wear(&zero_world, 10, 16, 1, &mut zero_runner)
        .expect("all-zero world");
    assert_eq!(zero_runner.calls, 1);
    assert!(zero_staged.staged_event_bodies().is_empty());
    zero_staged
        .apply_to_world_candidate(&mut zero_world, None)
        .expect("apply all-zero");
    assert!(
        !zero_world
            .state
            .material_ledgers
            .contains_key(&MaterialLedgerId::World)
    );

    let mut dup_world = empty_world;
    dup_world.state.factories.insert(
        "outer-z".to_owned(),
        make_factory("dup-id", "site-z", 800_000, 1, 2, 0),
    );
    dup_world.state.factories.insert(
        "outer-a".to_owned(),
        make_factory("dup-id", "site-a", 700_000, 1, 2, 0),
    );
    dup_world.state.factories.insert(
        "outer-alias".to_owned(),
        make_factory("missing-inner", "site-m", 600_000, 1, 2, 0),
    );
    dup_world
        .state
        .retired_factory_ids
        .insert("missing-inner".to_owned());

    let mut dup_runner = WireFaithfulFactoryWearRunner::new();
    let dup_staged = execute_compiled_factory_wear(&dup_world, 10, 16, 1, &mut dup_runner)
        .expect("duplicate embedded IDs across 3 single-row batches");
    assert_eq!(dup_runner.calls, 3);
    let keys: Vec<(&str, &str, u64)> = dup_staged
        .frozen_rows()
        .iter()
        .map(|r| (r.factory_id.as_str(), r.outer_key.as_str(), r.current_ppm))
        .collect();
    assert_eq!(
        keys,
        vec![
            ("dup-id", "outer-a", 700_000),
            ("dup-id", "outer-z", 800_000),
            ("missing-inner", "outer-alias", 600_000),
        ]
    );
    assert_eq!(dup_staged.staged_event_bodies().len(), 3);
    dup_staged
        .apply_to_world_candidate(&mut dup_world, None)
        .expect("apply duplicate and missing-outer-key events");
    assert!(!dup_world.state.factories.contains_key("missing-inner"));
    assert!(
        dup_world
            .state
            .retired_factory_ids
            .contains("missing-inner")
    );
    assert_eq!(
        dup_world.ledger_material_balance(&MaterialLedgerId::World, "hardware_part"),
        3
    );
}

#[test]
fn terminal_rejects_illegal_losses_workload_failure_fails_closed_and_plan_exclusivity_holds() {
    let mut world = World::new();
    world.state.time = 10;
    world.state.factories.insert(
        "f-active".to_owned(),
        make_factory("f-active", "site-1", 5_000, 1, 2, 0),
    );
    world.state.factories.insert(
        "f-exempt".to_owned(),
        make_factory("f-exempt", "site-2", 5_000, 0, 2, 0),
    );

    let mut bad_exempt = WireFaithfulFactoryWearRunner::new();
    bad_exempt.override_loss = Some(vec![(1, 1)]);
    assert_eq!(
        execute_compiled_factory_wear(&world, 10, 16, 4, &mut bad_exempt).unwrap_err(),
        PortError::InvalidData
    );

    let mut bad_over = WireFaithfulFactoryWearRunner::new();
    bad_over.override_loss = Some(vec![(0, 5_001)]);
    assert_eq!(
        execute_compiled_factory_wear(&world, 10, 16, 4, &mut bad_over).unwrap_err(),
        PortError::InvalidData
    );

    let mut failing_adapter = FactoryWearDomainAdapter::with_workload_reader(&world, 10, |_, _| {
        Err(PortError::Unavailable)
    });
    assert_eq!(
        failing_adapter
            .freeze(
                &sample_binding(),
                &factory_wear_source_descriptor_v1(),
                16,
                5,
            )
            .unwrap_err(),
        PortError::Unavailable
    );

    let (valid_plan, _) = compile_factory_wear_candidate(16, 4);
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&valid_plan, |_| false),
        Ok(0)
    );

    let mut empty_plan = valid_plan.clone();
    empty_plan.groups.clear();
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&empty_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::MissingFactoryWearGroup)
    );

    let mut dup_group_plan = valid_plan.clone();
    dup_group_plan.groups.push(valid_plan.groups[0].clone());
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&dup_group_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding)
    );

    let mut dup_sink_plan = valid_plan.clone();
    dup_sink_plan.groups[0].sinks.push(RuleSinkV1 {
        adapter: factory_wear_sink_descriptor_v1(),
        inputs: vec![RuleInputRefV1::EarlierNode { node: 0, column: 0 }],
    });
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&dup_sink_plan, |_| false),
        Err(FactoryWearPlanExclusivityError::DuplicateFactoryWearBinding)
    );

    let other_group = RuleGroupV1 {
        group_id: "group.other.pre_mutation".to_owned(),
        source: RuleDescriptorRefV1 {
            id: "domain.other.source".to_owned(),
            version: "v1".to_owned(),
            hash: [0x99; 32],
        },
        max_rows: 8,
        nodes: Vec::new(),
        sinks: vec![RuleSinkV1 {
            adapter: RuleDescriptorRefV1 {
                id: "domain.other.sink".to_owned(),
                version: "v1".to_owned(),
                hash: [0x9a; 32],
            },
            inputs: Vec::new(),
        }],
    };
    let mut preceded_plan = valid_plan;
    preceded_plan.groups.insert(0, other_group);
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&preceded_plan, |g| {
            g.group_id == "group.other.pre_mutation"
        }),
        Err(FactoryWearPlanExclusivityError::PrecededByFactoryOrWorkloadMutation)
    );
    assert_eq!(
        validate_factory_wear_plan_exclusivity(&preceded_plan, |_| false),
        Ok(1)
    );
}
