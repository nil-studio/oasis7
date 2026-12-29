use super::*;

#[test]
fn llm_agent_compacts_large_module_args_payload_for_prompt_history() {
    let giant_query = format!("query-{}", "x".repeat(4_000));
    let history = vec![ModuleCallExchange {
        module: "memory.long_term.search".to_string(),
        args: serde_json::json!({"query": giant_query.clone()}),
        result: serde_json::json!({"ok": true}),
    }];

    let history_json = LlmAgentBehavior::<MockClient>::module_history_json_for_prompt(&history);
    assert!(history_json.contains("\"truncated\":true"));
    assert!(!history_json.contains(giant_query.as_str()));
}

#[test]
fn llm_agent_records_failed_action_into_long_term_memory() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let result = ActionResult {
        action: Action::MoveAgent {
            agent_id: "agent-1".to_string(),
            to: "loc-x".to_string(),
        },
        action_id: 11,
        success: false,
        event: WorldEvent {
            id: 3,
            time: 9,
            kind: WorldEventKind::ActionRejected {
                reason: RejectReason::AgentNotFound {
                    agent_id: "agent-1".to_string(),
                },
            },
            runtime_event: None,
        },
    };

    behavior.on_action_result(&result);

    assert!(!behavior.memory.long_term.is_empty());
    let failed = behavior.memory.long_term.search_by_tag("failed");
    assert!(!failed.is_empty());
}

#[test]
fn llm_agent_emits_parse_error_in_trace() {
    let client = MockClient {
        output: Some("not json".to_string()),
        err: None,
    };
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), client);

    let decision = behavior.decide(&make_observation());
    assert_eq!(decision, AgentDecision::Wait);

    let trace = behavior.take_decision_trace().expect("trace should exist");
    assert!(trace.parse_error.is_some());
    assert!(
        trace
            .llm_output
            .as_deref()
            .unwrap_or_default()
            .contains("not json")
    );
    let diagnostics = trace.llm_diagnostics.as_ref().expect("diagnostics");
    assert_eq!(diagnostics.model.as_deref(), Some("gpt-test"));
    assert_eq!(diagnostics.retry_count, 1);
}

#[test]
fn llm_agent_force_replan_after_repeated_actions() {
    let client = SequenceMockClient::new(vec![
        "{\"decision\":\"harvest_radiation\",\"max_amount\":5}".to_string(),
        "{\"decision\":\"harvest_radiation\",\"max_amount\":5}".to_string(),
        "{\"decision\":\"harvest_radiation\",\"max_amount\":5}".to_string(),
        "{\"type\":\"module_call\",\"module\":\"agent.modules.list\",\"args\":{}}".to_string(),
        "{\"decision\":\"move_agent\",\"to\":\"loc-2\"}".to_string(),
    ]);

    let mut config = base_config();
    config.max_decision_steps = 4;
    config.max_repair_rounds = 1;
    config.force_replan_after_same_action = 2;

    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    let mut observation = make_observation();
    observation.time = 10;
    let decision_1 = behavior.decide(&observation);
    assert!(matches!(
        decision_1,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));

    observation.time = 11;
    let decision_2 = behavior.decide(&observation);
    assert!(matches!(
        decision_2,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));

    observation.time = 12;
    let decision_3 = behavior.decide(&observation);
    assert!(matches!(
        decision_3,
        AgentDecision::Act(Action::MoveAgent { .. })
    ));

    let trace = behavior.take_decision_trace().expect("trace exists");
    let llm_input = trace.llm_input.unwrap_or_default();
    assert!(llm_input.contains("[Anti-Repetition Guard]"));
    assert!(
        trace
            .llm_step_trace
            .iter()
            .any(|step| step.output_summary.contains("replan guard requires"))
    );
    assert!(
        trace
            .llm_step_trace
            .iter()
            .any(|step| step.output_summary.contains("module_call"))
    );
}

#[test]
fn llm_agent_force_replan_allows_switch_to_new_terminal_action_without_module_call() {
    let client = SequenceMockClient::new(vec![
        r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        r#"{"decision":"move_agent","to":"loc-2"}"#.to_string(),
    ]);

    let mut config = base_config();
    config.max_decision_steps = 4;
    config.max_repair_rounds = 1;
    config.force_replan_after_same_action = 2;
    config.execute_until_auto_reenter_ticks = 0;

    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    let mut observation = make_observation();
    observation.time = 40;
    let decision_1 = behavior.decide(&observation);
    assert!(matches!(
        decision_1,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));

    observation.time = 41;
    let decision_2 = behavior.decide(&observation);
    assert!(matches!(
        decision_2,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));

    observation.time = 42;
    let decision_3 = behavior.decide(&observation);
    assert!(matches!(
        decision_3,
        AgentDecision::Act(Action::MoveAgent { .. })
    ));

    let trace = behavior.take_decision_trace().expect("trace exists");
    assert!(trace.parse_error.is_none());
    assert!(trace.llm_effect_intents.is_empty());
    assert!(
        !trace
            .llm_step_trace
            .iter()
            .any(|step| step.output_summary.contains("replan guard requires"))
    );
}

#[test]
fn llm_agent_force_replan_breaks_repeated_harvest_loop_with_repair() {
    let client = SequenceMockClient::new(vec![
        r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        r#"{"decision":"harvest_radiation","max_amount":5}"#.to_string(),
        r#"{"decision":"refine_compound","compound_mass_g":1000}"#.to_string(),
    ]);

    let mut config = base_config();
    config.max_decision_steps = 4;
    config.max_repair_rounds = 1;
    config.force_replan_after_same_action = 2;
    config.execute_until_auto_reenter_ticks = 0;

    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);
    let mut observation = make_observation();

    observation.time = 70;
    let first = behavior.decide(&observation);
    assert!(matches!(
        first,
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 5, .. })
    ));
    behavior.on_action_result(&ActionResult {
        action: Action::HarvestRadiation {
            agent_id: "agent-1".to_string(),
            max_amount: 5,
        },
        action_id: 701,
        success: true,
        event: WorldEvent {
            id: 801,
            time: 70,
            kind: WorldEventKind::RadiationHarvested {
                agent_id: "agent-1".to_string(),
                location_id: "loc-2".to_string(),
                amount: 5,
                available: 90,
            },
            runtime_event: None,
        },
    });

    observation.time = 71;
    let second = behavior.decide(&observation);
    assert!(matches!(
        second,
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 5, .. })
    ));
    behavior.on_action_result(&ActionResult {
        action: Action::HarvestRadiation {
            agent_id: "agent-1".to_string(),
            max_amount: 5,
        },
        action_id: 702,
        success: true,
        event: WorldEvent {
            id: 802,
            time: 71,
            kind: WorldEventKind::RadiationHarvested {
                agent_id: "agent-1".to_string(),
                location_id: "loc-2".to_string(),
                amount: 4,
                available: 86,
            },
            runtime_event: None,
        },
    });

    observation.time = 72;
    let third = behavior.decide(&observation);
    assert!(matches!(
        third,
        AgentDecision::Act(Action::RefineCompound {
            compound_mass_g: 1000,
            ..
        })
    ));

    let trace = behavior.take_decision_trace().expect("trace exists");
    assert!(trace.parse_error.is_none());
    assert!(
        trace
            .llm_step_trace
            .iter()
            .any(|step| step.output_summary.contains("replan guard requires"))
    );
}

#[test]
fn llm_agent_mock_sequence_recovers_and_completes_factory_recipe_chain() {
    let world_config = oasis7_simulator::WorldConfig::default();
    let world_init = oasis7_simulator::WorldInitConfig::from_scenario(
        oasis7_simulator::WorldScenario::LlmBootstrap,
        &world_config,
    );
    let (mut kernel, _) =
        crate::simulator_archive::kernel_host::initialize_kernel(world_config, world_init)
            .expect("init kernel");
    let start_location_id = kernel
        .model()
        .agents
        .get("agent-0")
        .expect("agent exists")
        .location_id
        .clone();

    let client = SequenceMockClient::new(vec![
        format!(
            r#"{{"decision":"build_factory","owner":"self","location_id":"{}","factory_id":"factory.alpha","factory_kind":"factory.assembler.mk1"}}"#,
            start_location_id
        ),
        r#"{"decision":"refine_compound","owner":"self","compound_mass_g":7000}"#.to_string(),
        r#"{"decision":"schedule_recipe","owner":"self","factory_id":"factory.alpha","recipe_id":"recipe.assembler.control_chip","batches":1}"#.to_string(),
    ]);

    let mut config = base_config();
    config.max_decision_steps = 1;
    config.max_repair_rounds = 0;
    config.execute_until_auto_reenter_ticks = 0;
    config.force_replan_after_same_action = 0;

    let mut behavior = LlmAgentBehavior::new("agent-0", config, client);
    let tick_agent = |behavior: &mut LlmAgentBehavior<SequenceMockClient>,
                      kernel: &mut crate::simulator_archive::kernel_host::WorldKernel|
     -> ActionResult {
        let observation = kernel.observe("agent-0").expect("observe");
        let decision = behavior.decide(&observation);
        let AgentDecision::Act(action) = decision else {
            panic!("expected Act decision, got {decision:?}");
        };
        let action_id = kernel.submit_action_from_agent("agent-0".to_string(), action.clone());
        let event = kernel.step().expect("step event");
        let success = !matches!(event.kind, WorldEventKind::ActionRejected { .. });
        let result = ActionResult {
            action,
            action_id,
            success,
            event,
        };
        behavior.on_action_result(&result);
        result
    };

    let action1 = tick_agent(&mut behavior, &mut kernel);
    assert!(action1.success);
    assert!(matches!(
        action1.event.kind,
        WorldEventKind::FactoryBuilt { .. }
    ));
    let mut seeded_snapshot = kernel.snapshot();
    seeded_snapshot
        .model
        .agents
        .get_mut("agent-0")
        .expect("agent exists")
        .resources
        .add(ResourceKind::Data, 7_000)
        .expect("seed compound for refine");
    seeded_snapshot
        .model
        .agents
        .get_mut("agent-0")
        .expect("agent exists")
        .resources
        .add(ResourceKind::Electricity, 20)
        .expect("seed electricity for schedule");
    let seeded_journal = kernel.journal_snapshot();
    kernel = crate::simulator_archive::kernel_host::WorldKernel::from_snapshot(
        seeded_snapshot,
        seeded_journal,
    )
    .expect("restore seeded kernel");

    let action2 = tick_agent(&mut behavior, &mut kernel);
    assert!(action2.success);
    assert!(matches!(
        action2.event.kind,
        WorldEventKind::CompoundRefined {
            hardware_output: 7,
            ..
        }
    ));

    let action3 = tick_agent(&mut behavior, &mut kernel);
    assert!(action3.success);
    assert!(matches!(
        action3.event.kind,
        WorldEventKind::RecipeScheduled { .. }
    ));

    let factory = kernel
        .model()
        .factories
        .get("factory.alpha")
        .expect("factory exists");
    assert_eq!(factory.kind, "factory.assembler.mk1");

    let agent = kernel.model().agents.get("agent-0").expect("agent exists");
    assert_eq!(agent.resources.get(ResourceKind::Data), 9);
}

#[test]
fn llm_agent_execute_until_continues_without_llm_until_event() {
    let calls = Arc::new(AtomicUsize::new(0));
    let client = CountingSequenceMockClient::new(
        vec![
            "{\"decision\":\"execute_until\",\"action\":{\"decision\":\"harvest_radiation\",\"max_amount\":9},\"until\":{\"event\":\"new_visible_agent|new_visible_location\"},\"max_ticks\":3}".to_string(),
            "{\"decision\":\"move_agent\",\"to\":\"loc-2\"}".to_string(),
        ],
        Arc::clone(&calls),
    );

    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), client);

    let mut observation = make_observation();
    observation.time = 20;

    let first = behavior.decide(&observation);
    assert!(matches!(
        first,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));

    observation.time = 21;
    let second = behavior.decide(&observation);
    assert!(matches!(
        second,
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));
    let second_trace = behavior.take_decision_trace().expect("second trace");
    assert!(second_trace.llm_input.is_none());
    assert!(
        second_trace
            .llm_output
            .unwrap_or_default()
            .contains("execute_until continue")
    );

    observation.time = 22;
    observation.visible_agents.push(ObservedAgent {
        agent_id: "agent-new".to_string(),
        location_id: "loc-new".to_string(),
        pos: GeoPos {
            x_cm: 5,
            y_cm: 1,
            z_cm: 0,
        },
        distance_cm: 5,
    });

    let third = behavior.decide(&observation);
    assert!(matches!(
        third,
        AgentDecision::Act(Action::MoveAgent { .. })
    ));

    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn llm_agent_auto_reentry_arms_execute_until_for_repeated_actions() {
    let calls = Arc::new(AtomicUsize::new(0));
    let client = CountingSequenceMockClient::new(
        vec![
            r#"{"decision":"harvest_radiation","max_amount":9}"#.to_string(),
            r#"{"decision":"harvest_radiation","max_amount":9}"#.to_string(),
            r#"{"decision":"move_agent","to":"loc-2"}"#.to_string(),
        ],
        Arc::clone(&calls),
    );

    let mut config = base_config();
    config.execute_until_auto_reenter_ticks = 3;
    config.force_replan_after_same_action = 6;
    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    let mut observation = make_observation();
    observation.time = 26;
    let first = behavior.decide(&observation);
    assert!(matches!(
        first,
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 9, .. })
    ));

    behavior.on_action_result(&ActionResult {
        action: Action::HarvestRadiation {
            agent_id: "agent-1".to_string(),
            max_amount: 9,
        },
        action_id: 301,
        success: true,
        event: WorldEvent {
            id: 401,
            time: 26,
            kind: WorldEventKind::RadiationHarvested {
                agent_id: "agent-1".to_string(),
                location_id: "loc-2".to_string(),
                amount: 9,
                available: 90,
            },
            runtime_event: None,
        },
    });

    observation.time = 27;
    let second = behavior.decide(&observation);
    assert!(matches!(
        second,
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 9, .. })
    ));
    let second_trace = behavior.take_decision_trace().expect("second trace");
    assert!(
        second_trace
            .llm_step_trace
            .iter()
            .any(|step| step.step_type == "execute_until_auto_reentry")
    );

    behavior.on_action_result(&ActionResult {
        action: Action::HarvestRadiation {
            agent_id: "agent-1".to_string(),
            max_amount: 9,
        },
        action_id: 302,
        success: true,
        event: WorldEvent {
            id: 402,
            time: 27,
            kind: WorldEventKind::RadiationHarvested {
                agent_id: "agent-1".to_string(),
                location_id: "loc-2".to_string(),
                amount: 8,
                available: 82,
            },
            runtime_event: None,
        },
    });

    observation.time = 28;
    let third = behavior.decide(&observation);
    assert!(matches!(
        third,
        AgentDecision::Act(Action::HarvestRadiation { max_amount: 9, .. })
    ));
    let third_trace = behavior.take_decision_trace().expect("third trace");
    assert!(third_trace.llm_input.is_none());
    assert!(
        third_trace
            .llm_step_trace
            .iter()
            .any(|step| step.step_type == "execute_until_continue")
    );

    assert_eq!(calls.load(Ordering::SeqCst), 2);
}
