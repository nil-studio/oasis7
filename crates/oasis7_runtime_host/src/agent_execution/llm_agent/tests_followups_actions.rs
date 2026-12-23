use super::prompt_assembly::PromptSectionKind;
use super::*;

pub(super) fn seed_known_factory<C: LlmCompletionClient>(
    behavior: &mut LlmAgentBehavior<C>,
    factory_id: &str,
    factory_kind: &str,
    location_id: &str,
) {
    behavior.on_action_result(&ActionResult {
        action: Action::BuildFactory {
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            location_id: location_id.to_string(),
            factory_id: factory_id.to_string(),
            factory_kind: factory_kind.to_string(),
        },
        action_id: 9_100,
        success: true,
        event: WorldEvent {
            id: 9_101,
            time: 9_102,
            kind: WorldEventKind::FactoryBuilt {
                owner: ResourceOwner::Agent {
                    agent_id: "agent-1".to_string(),
                },
                location_id: location_id.to_string(),
                factory_id: factory_id.to_string(),
                factory_kind: factory_kind.to_string(),
                electricity_cost: 8,
                hardware_cost: 4,
            },
            runtime_event: None,
        },
    });
}

#[test]
fn llm_agent_repair_round_can_recover_invalid_output() {
    let client = SequenceMockClient::new(vec![
        "not-json".to_string(),
        r#"{"decision":"wait_ticks","ticks":2}"#.to_string(),
    ]);
    let mut config = base_config();
    config.max_repair_rounds = 1;
    config.max_decision_steps = 4;
    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    let decision = behavior.decide(&make_observation());
    assert_eq!(decision, AgentDecision::WaitTicks(2));

    let trace = behavior.take_decision_trace().expect("trace exists");
    let diagnostics = trace.llm_diagnostics.expect("diagnostics");
    assert_eq!(diagnostics.retry_count, 1);
    assert!(
        trace
            .llm_step_trace
            .iter()
            .any(|step| step.step_type == "repair")
    );
}

#[test]
fn llm_agent_long_run_stress_keeps_pipeline_stable() {
    const TICKS: usize = 240;
    let calls = Arc::new(AtomicUsize::new(0));
    let client = StressMockClient::new(Arc::clone(&calls));

    let mut config = base_config();
    config.max_decision_steps = 6;
    config.max_module_calls = 2;
    config.max_repair_rounds = 1;
    config.prompt_max_history_items = 2;
    config.prompt_profile = LlmPromptProfile::Compact;
    config.execute_until_auto_reenter_ticks = 0;

    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    for tick in 0..TICKS {
        let time = 10_000 + tick as u64;
        behavior
            .memory
            .record_note(time, format!("stress-note-{tick}-{}", "x".repeat(180)));
        let observation = make_dense_observation(time, 8);

        let decision = behavior.decide(&observation);
        assert!(matches!(
            decision,
            AgentDecision::Act(Action::MoveAgent { .. })
                | AgentDecision::Wait
                | AgentDecision::WaitTicks(_)
        ));

        let trace = behavior.take_decision_trace().expect("trace exists");
        assert!(trace.llm_error.is_none());
        if let Some(parse_error) = trace.parse_error.as_deref() {
            assert!(
                parse_error.contains("deprecated in dialogue mode")
                    || parse_error.contains("no terminal decision")
                    || parse_error.contains("no actionable")
                    || parse_error.contains("replan guard requires"),
                "unexpected parse_error: {parse_error}"
            );
        }
        assert!(trace.llm_effect_intents.len() <= 1);
        assert_eq!(
            trace.llm_effect_receipts.len(),
            trace.llm_effect_intents.len()
        );
        assert!(
            trace
                .llm_step_trace
                .iter()
                .any(|step| step.step_type == "dialogue_turn" || step.step_type == "repair")
        );
        assert!(!trace.llm_prompt_section_trace.is_empty());
        let input_len = trace.llm_input.unwrap_or_default().len();
        assert!(input_len < 120_000, "llm_input too large: {input_len}");
        assert!(
            trace
                .llm_diagnostics
                .as_ref()
                .map(|diagnostics| diagnostics.retry_count)
                .unwrap_or_default()
                <= 1
        );
    }

    let total_calls = calls.load(Ordering::SeqCst);
    assert!(total_calls >= TICKS * 2);
    assert!(total_calls <= TICKS * 4);
}

#[test]
fn llm_agent_limits_module_call_rounds() {
    let client = SequenceMockClient::new(vec![
        "{\"type\":\"module_call\",\"module\":\"agent.modules.list\",\"args\":{}}".to_string(),
        "{\"type\":\"module_call\",\"module\":\"agent.modules.list\",\"args\":{}}".to_string(),
    ]);

    let mut config = base_config();
    config.max_module_calls = 1;
    let mut behavior = LlmAgentBehavior::new("agent-1", config, client);

    let decision = behavior.decide(&make_observation());
    assert_eq!(decision, AgentDecision::Wait);

    let trace = behavior.take_decision_trace().expect("trace exists");
    assert_eq!(trace.llm_effect_intents.len(), 1);
    assert_eq!(trace.llm_effect_receipts.len(), 1);
}

pub(super) fn cognition_request_context_with_budget(
    max_model_calls: u32,
    max_tool_calls: u32,
) -> oasis7_agent_api::ContinuousAgentRequestContextV1 {
    let request = serde_json::json!({
        "observation": {
            "agent_id": "agent-1",
            "world_time": 7,
            "observation": {
                "self_state": {"location_ref": "loc-1", "pose_hint": "origin"},
                "mission_context": {"goal_summary": "test"}
            },
            "action_catalog": [],
            "timeout_budget_ms": 1_000
        },
        "timeout_budget_ms": 1_000
    });
    serde_json::from_value(serde_json::json!({
        "base_decision_request": request,
        "context_discriminator": "oasis7.continuous-agent-context",
        "context_version": 1,
        "protocol_version": "continuous-agent-v1",
        "agent_session_id": "session.agent-1.v1",
        "agent_turn_id": "turn.agent-1.1",
        "decision_request_id": "request.agent-1.1",
        "retry_seq": 1,
        "transport_attempt": 1,
        "agent_subject": "agent-1",
        "runtime_binding": {
            "world_id": "world-1",
            "branch_id": "main",
            "finality_epoch": 1,
            "finality_block_hash": format!("blake3:{}", "a".repeat(64)),
            "finality_status": "verified",
            "base_tick": 7,
            "base_world_hash": format!("blake3:{}", "b".repeat(64)),
            "reorg_epoch": 1,
            "runtime_manifest_hash": format!("blake3:{}", "c".repeat(64))
        },
        "observation_digest": format!("blake3:{}", "d".repeat(64)),
        "capability_catalog_digest": format!("blake3:{}", "e".repeat(64)),
        "capability_invocation_context_digest": format!("blake3:{}", "f".repeat(64)),
        "memory_snapshot_digest": format!("blake3:{}", "1".repeat(64)),
        "goal_snapshot_digest": format!("blake3:{}", "2".repeat(64)),
        "continuation_digest": format!("blake3:{}", "3".repeat(64)),
        "adapter_protocol_version": "loopback-http-v1",
        "budget_contract": {
            "max_latency_ms": 60_000,
            "max_repair_attempts": 1,
            "max_model_calls": max_model_calls,
            "max_tool_calls": max_tool_calls
        },
        "request_digest": format!("blake3:{}", "4".repeat(64))
    }))
    .expect("decode cognition request budget context")
}

#[test]
fn cognition_budget_enforces_model_tool_and_repair_call_limits() {
    for (outputs, model_budget, tool_budget, expected_calls) in [
        (
            vec![r#"{"decision":"move_agent","to":"loc-2"}"#.to_string()],
            0_u32,
            1_u32,
            0_usize,
        ),
        (
            vec![
                r#"{"type":"module_call","module":"agent.modules.list","args":{}}"#.to_string(),
                r#"{"decision":"move_agent","to":"loc-2"}"#.to_string(),
            ],
            2,
            0,
            1,
        ),
        (
            vec![
                "not-json".to_string(),
                r#"{"decision":"move_agent","to":"loc-2"}"#.to_string(),
            ],
            1,
            1,
            1,
        ),
    ] {
        let calls = Arc::new(AtomicUsize::new(0));
        let client = CountingSequenceMockClient::new(outputs, Arc::clone(&calls));
        let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), client);
        let context = cognition_request_context_with_budget(model_budget, tool_budget);
        AgentBehavior::set_continuous_request_context(&mut behavior, Some(&context));

        assert_eq!(behavior.decide(&make_observation()), AgentDecision::Wait);
        assert_eq!(calls.load(Ordering::SeqCst), expected_calls);
        let trace = behavior.take_decision_trace().expect("budget trace exists");
        assert!(
            trace
                .llm_error
                .as_deref()
                .is_some_and(|error| error.starts_with("budget_exhausted:"))
        );
        assert!(trace.llm_effect_intents.is_empty());
        assert!(trace.llm_effect_receipts.is_empty());
        assert!(behavior.take_memory_write_intents().is_empty());
    }
}

#[test]
fn cognition_budget_does_not_charge_execute_until_fast_path() {
    let calls = Arc::new(AtomicUsize::new(0));
    let client = CountingSequenceMockClient::new(
        vec![
            r#"{"decision":"execute_until","action":{"decision":"harvest_radiation","max_amount":9},"until":{"event":"new_visible_agent|new_visible_location"},"max_ticks":3}"#.to_string(),
            r#"{"decision":"move_agent","to":"loc-2"}"#.to_string(),
        ],
        Arc::clone(&calls),
    );
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), client);
    let context = cognition_request_context_with_budget(1, 1);
    AgentBehavior::set_continuous_request_context(&mut behavior, Some(&context));

    let mut observation = make_observation();
    observation.time = 20;
    assert!(matches!(
        behavior.decide(&observation),
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));
    assert_eq!(calls.load(Ordering::SeqCst), 1);

    observation.time = 21;
    assert!(matches!(
        behavior.decide(&observation),
        AgentDecision::Act(Action::HarvestRadiation { .. })
    ));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "continuation fast path did not invoke the model"
    );
}

#[test]
fn llm_agent_system_prompt_contains_configured_goals() {
    let behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let system_prompt = behavior.system_prompt();
    assert!(system_prompt.contains("short-goal"));
    assert!(system_prompt.contains("long-goal"));
    assert!(system_prompt.contains("agent_submit_decision"));
}

#[test]
fn llm_agent_runtime_prompt_overrides_take_effect() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    behavior.apply_prompt_overrides(
        Some("runtime-system".to_string()),
        Some("runtime-short".to_string()),
        Some("runtime-long".to_string()),
    );

    let system_prompt = behavior.system_prompt();
    assert!(system_prompt.contains("runtime-system"));
    assert!(system_prompt.contains("runtime-short"));
    assert!(system_prompt.contains("runtime-long"));
    assert!(!system_prompt.contains("short-goal"));
    assert!(!system_prompt.contains("long-goal"));
}

#[test]
fn llm_agent_long_term_memory_can_export_and_restore() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    behavior
        .memory
        .long_term
        .store_with_tags("mined node alpha", 10, vec!["mining".to_string()]);
    behavior.memory.long_term.store_with_tags(
        "factory beta stalled",
        12,
        vec!["factory".to_string()],
    );

    let exported = behavior.export_long_term_memory_entries();
    assert_eq!(exported.len(), 2);

    let mut restored = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    restored.restore_long_term_memory_entries(&exported);
    let restored_exported = restored.export_long_term_memory_entries();
    assert_eq!(restored_exported.len(), 2);
    assert!(
        restored_exported
            .iter()
            .any(|entry| entry.content.contains("mined node alpha"))
    );
    assert!(
        restored_exported
            .iter()
            .any(|entry| entry.content.contains("factory beta stalled"))
    );
}

#[test]
fn llm_agent_user_prompt_omits_step_context_metadata() {
    let behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let prompt = behavior.user_prompt(&make_observation(), &[], 2, 5);
    assert!(!prompt.contains("step_index"));
    assert!(!prompt.contains("max_steps"));
    assert!(!prompt.contains("module_calls_used"));
    assert!(!prompt.contains("module_calls_max"));
    assert!(prompt.contains("harvest_radiation"));
    assert!(prompt.contains("max_amount"));
    assert!(prompt.contains(format!("不超过 {}", DEFAULT_LLM_HARVEST_MAX_AMOUNT_CAP).as_str()));
}

#[test]
fn llm_agent_user_prompt_contains_failure_recovery_policy() {
    let behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let prompt = behavior.user_prompt(&make_observation(), &[], 0, 4);
    assert!(prompt.contains("[Failure Recovery Policy]"));
    assert!(prompt.contains("insufficient_resource.data -> mine_compound"));
    assert!(prompt.contains("insufficient_resource.electricity -> harvest_radiation"));
    assert!(prompt.contains("factory_not_found -> build_factory"));
    assert!(prompt.contains("location_not_found -> 仅使用 observation.visible_locations"));
    assert!(prompt.contains("rule_denied -> 检查 recipe_id 与 factory_kind 兼容关系"));
}

#[test]
fn llm_agent_user_prompt_includes_last_action_summary_after_feedback() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let action_result = ActionResult {
        action: Action::BuildFactory {
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            location_id: "loc-1".to_string(),
            factory_id: "factory.alpha".to_string(),
            factory_kind: "factory.assembler.mk1".to_string(),
        },
        action_id: 9,
        success: false,
        event: WorldEvent {
            id: 9,
            time: 11,
            kind: WorldEventKind::ActionRejected {
                reason: RejectReason::InsufficientResource {
                    owner: ResourceOwner::Agent {
                        agent_id: "agent-1".to_string(),
                    },
                    kind: ResourceKind::Data,
                    requested: 10,
                    available: 0,
                },
            },
            runtime_event: None,
        },
    };

    behavior.on_action_result(&action_result);
    let prompt = behavior.user_prompt(&make_observation(), &[], 0, 4);
    assert!(prompt.contains("\"last_action\""));
    assert!(prompt.contains("\"kind\":\"build_factory\""));
    assert!(prompt.contains("\"success\":false"));
    assert!(prompt.contains("\"reject_reason\":\"insufficient_resource.data\""));
}

#[test]
fn llm_agent_user_prompt_preserves_facility_already_exists_reject_reason() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let action_result = ActionResult {
        action: Action::BuildFactory {
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            location_id: "loc-1".to_string(),
            factory_id: "factory.alpha".to_string(),
            factory_kind: "factory.assembler.mk1".to_string(),
        },
        action_id: 10,
        success: false,
        event: WorldEvent {
            id: 10,
            time: 12,
            kind: WorldEventKind::ActionRejected {
                reason: RejectReason::FacilityAlreadyExists {
                    facility_id: "factory.alpha".to_string(),
                },
            },
            runtime_event: None,
        },
    };

    behavior.on_action_result(&action_result);
    let prompt = behavior.user_prompt(&make_observation(), &[], 0, 4);
    assert!(prompt.contains("\"last_action\""));
    assert!(prompt.contains("\"kind\":\"build_factory\""));
    assert!(prompt.contains("\"success\":false"));
    assert!(prompt.contains("\"reject_reason\":\"facility_already_exists\""));
    assert!(!prompt.contains("\"reject_reason\":\"other\""));
}

#[test]
fn llm_agent_user_prompt_preserves_rule_denied_reject_reason() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let action_result = ActionResult {
        action: Action::ScheduleRecipe {
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            factory_id: "factory.power.radiation.mk1".to_string(),
            recipe_id: "recipe.assembler.control_chip".to_string(),
            batches: 1,
        },
        action_id: 11,
        success: false,
        event: WorldEvent {
            id: 11,
            time: 13,
            kind: WorldEventKind::ActionRejected {
                reason: RejectReason::RuleDenied {
                    notes: vec!["factory/recipe mismatch".to_string()],
                },
            },
            runtime_event: None,
        },
    };

    behavior.on_action_result(&action_result);
    let prompt = behavior.user_prompt(&make_observation(), &[], 0, 4);
    assert!(prompt.contains("\"reject_reason\":\"rule_denied\""));
    assert!(!prompt.contains("\"reject_reason\":\"other\""));
}

#[test]
fn llm_agent_user_prompt_preserves_location_not_found_reject_reason() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let action_result = ActionResult {
        action: Action::BuildFactory {
            owner: ResourceOwner::Agent {
                agent_id: "agent-1".to_string(),
            },
            location_id: "loc.missing".to_string(),
            factory_id: "factory.assembler.mk1".to_string(),
            factory_kind: "factory.assembler.mk1".to_string(),
        },
        action_id: 12,
        success: false,
        event: WorldEvent {
            id: 12,
            time: 14,
            kind: WorldEventKind::ActionRejected {
                reason: RejectReason::LocationNotFound {
                    location_id: "loc.missing".to_string(),
                },
            },
            runtime_event: None,
        },
    };

    behavior.on_action_result(&action_result);
    let prompt = behavior.user_prompt(&make_observation(), &[], 0, 4);
    assert!(prompt.contains("\"reject_reason\":\"location_not_found\""));
    assert!(!prompt.contains("\"reject_reason\":\"other\""));
}

#[test]
fn llm_agent_user_prompt_contains_memory_digest_section() {
    let mut behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    behavior
        .memory
        .record_note(7, "recent-memory-note-for-prompt");

    let prompt_output = behavior.assemble_prompt_output(&make_observation(), &[], 0, 4);
    let memory_trace = prompt_output
        .section_trace
        .iter()
        .find(|trace| trace.kind == PromptSectionKind::Memory)
        .expect("memory section trace");
    assert!(memory_trace.estimated_tokens > 0);

    if memory_trace.included {
        assert!(prompt_output.user_prompt.contains("[Memory Digest]"));
        assert!(
            prompt_output
                .user_prompt
                .contains("recent-memory-note-for-prompt")
        );
    } else {
        assert!(!prompt_output.user_prompt.contains("[Memory Digest]"));
    }
}

#[test]
fn llm_agent_user_prompt_respects_history_item_cap() {
    let mut config = base_config();
    config.prompt_max_history_items = 2;
    let behavior = LlmAgentBehavior::new("agent-1", config, MockClient::default());

    let history = vec![
        ModuleCallExchange {
            module: "mod-a".to_string(),
            args: serde_json::json!({}),
            result: serde_json::json!({"ok": true}),
        },
        ModuleCallExchange {
            module: "mod-b".to_string(),
            args: serde_json::json!({}),
            result: serde_json::json!({"ok": true}),
        },
        ModuleCallExchange {
            module: "mod-c".to_string(),
            args: serde_json::json!({}),
            result: serde_json::json!({"ok": true}),
        },
    ];

    let history_start = history
        .len()
        .saturating_sub(behavior.config.prompt_max_history_items);
    let history_slice = &history[history_start..];
    let history_json =
        LlmAgentBehavior::<MockClient>::module_history_json_for_prompt(history_slice);
    assert!(!history_json.contains("mod-a"));
    assert!(history_json.contains("mod-b"));
    assert!(history_json.contains("mod-c"));

    let _ = behavior.user_prompt(&make_observation(), &history, 0, 4);
}

#[test]
fn llm_agent_compacts_large_module_result_payload_for_prompt_history() {
    let giant_payload = format!("payload-{}", "x".repeat(6000));
    let compact = LlmAgentBehavior::<MockClient>::module_result_for_prompt(&serde_json::json!({
        "ok": true,
        "module": "memory.short_term.recent",
        "result": [giant_payload.clone()],
    }));

    let compact_json = serde_json::to_string(&compact).expect("serialize compact result");
    assert!(compact_json.contains("\"truncated\":true"));
    assert!(compact_json.contains("\"original_chars\":"));
    assert!(!compact_json.contains(giant_payload.as_str()));
}

#[test]
fn llm_agent_compacts_dense_observation_for_prompt_context() {
    let behavior = LlmAgentBehavior::new("agent-1", base_config(), MockClient::default());
    let observation = make_dense_observation(42, 40);

    let observation_json = behavior.observation_json_for_prompt(&observation);
    assert!(observation_json.contains("\"visible_agents_total\":41"));
    assert!(observation_json.contains("\"visible_agents_omitted\":"));
    assert!(observation_json.contains("\"visible_locations_total\":41"));
    assert!(observation_json.contains("\"visible_locations_omitted\":"));
    assert!(observation_json.contains("\"self_resources\""));
    assert!(observation_json.contains("\"electricity\":30"));
    assert!(!observation_json.contains("agent-extra-39"));
    assert!(!observation_json.contains("loc-extra-39"));
}

#[path = "tests_followups_actions_compaction_and_budget_tests.rs"]
mod tests_followups_actions_compaction_and_budget_tests;
