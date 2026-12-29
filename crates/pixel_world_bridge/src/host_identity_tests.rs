use super::*;

fn surface(gameplay: Value, agents: &[Value], selected: Value) -> Value {
    build_commercial_surface("en", &gameplay, agents, &[], &[], &[], &selected)
}

#[test]
fn observation_recommendation_and_in_flight_receipt_keep_distinct_subjects() {
    let mut agents = vec![json!({"id":"A"}), json!({"id":"B"})];
    for _ in 0..2 {
        let state = surface(
            json!({
                "acceptedIntentId":"original-A", "acceptedIntentTarget":"A",
                "executionState":"executing",
                "recommendedAction":{"targetAgentId":"B"}
            }),
            &agents,
            json!({"kind":"agent","id":"B"}),
        );
        assert_eq!(state["active_agent_id"], "B");
        assert_eq!(state["next_action"]["target_agent_id"], "B");
        assert_eq!(state["action_receipt"]["target_agent_id"], "A");
        agents.reverse();
    }
}

#[test]
fn missing_subjects_do_not_borrow_selection_or_first_agent() {
    let agents = vec![json!({"id":"A"}), json!({"id":"B"})];
    let state = surface(
        json!({
            "executionState":"sent", "recentFeedback":{"action":"submit"},
            "availableActions":[{"actionId":"claim_first_agent","targetAgentId":"A"}]
        }),
        &agents,
        json!({"kind":"agent","id":"B"}),
    );
    assert_eq!(state["active_agent_id"], "B");
    assert!(state["next_action"]["target_agent_id"].is_null());
    assert!(state["action_receipt"]["target_agent_id"].is_null());
    let unselected = surface(
        json!({"recommendedAction":{"targetAgentId":"A"}}),
        &agents,
        Value::Null,
    );
    assert!(unselected["active_agent_id"].is_null());
}

#[test]
fn explicit_player_level_receipt_stays_null_despite_stale_intent() {
    for binding in [
        json!({"receiptTargetAgentId":null}),
        json!({"recentFeedback":{"agentId":null,"action":"submit"}}),
    ] {
        let mut gameplay =
            json!({"acceptedIntentId":"old-A","acceptedIntentTarget":"A","executionState":"sent"});
        gameplay
            .as_object_mut()
            .unwrap()
            .extend(binding.as_object().unwrap().clone());
        let state = surface(
            gameplay,
            &[json!({"id":"B"})],
            json!({"kind":"agent","id":"B"}),
        );
        assert!(state["action_receipt"]["target_agent_id"].is_null());
    }
}

#[test]
fn original_local_receipt_binding_wins_over_runtime_intent_and_recommendation() {
    let state = surface(
        json!({
            "acceptedIntentId":"old-A", "acceptedIntentTarget":"A", "executionState":"sent",
            "receiptTargetAgentId":"C", "recentFeedback":{"agentId":"C","action":"submit"},
            "recommendedAction":{"targetAgentId":"B"}
        }),
        &[json!({"id":"B"})],
        json!({"kind":"agent","id":"B"}),
    );
    assert_eq!(state["action_receipt"]["target_agent_id"], "C");
}

#[test]
fn render_projection_keeps_receipt_a_after_selection_moves_to_b() {
    let state = build_render_state(&json!({
        "lists":{"agents":[{"id":"B"},{"id":"A"}]},
        "selectedKind":"agent", "selectedId":"B",
        "gameplay":{
            "executionState":"sent", "receiptTargetAgentId":"A",
            "recentFeedback":{"action":"build","stage":"sent"},
            "recommendedAction":{"targetAgentId":"B"}
        }
    }));
    assert_eq!(state["selection"]["id"], "B");
    assert_eq!(state["commercial_surface"]["active_agent_id"], "B");
    assert_eq!(
        state["commercial_surface"]["action_receipt"]["target_agent_id"],
        "A"
    );
    assert_eq!(state["receipt_target"]["agent_id"], "A");
}

#[test]
fn commercial_surface_localizes_structured_codes_symmetrically_without_cjk_leakage() {
    let zh_surface = build_commercial_surface(
        "zh",
        &json!({
            "goalKind": "create_first_world_feedback",
            "goalTitle": "Create the first visible world feedback",
            "blockerKind": "material_shortage",
            "blockerLabel": "Missing Material",
            "blockerDetail": "missing 8 iron_ore in hub-0",
            "executionState": "executing",
            "executionStateLabel": "Executing",
            "nextStepHint": "runtime exposed an empty new-user world; claim_first_agent first",
            "recommendedAction": {
                "actionId": "claim_first_agent",
                "label": "Claim first Agent",
                "executeKind": "gameplay_action"
            }
        }),
        &[],
        &[],
        &[],
        &[],
        &Value::Null,
    );
    assert_eq!(zh_surface["objective"]["title"], "确认第一条世界反馈");
    assert_eq!(zh_surface["next_action"]["label"], "认领第一个 Agent");
    assert_eq!(
        zh_surface["next_action"]["detail"],
        "当前是新用户空世界，请先认领第一个 Agent 开启引导流程。"
    );
    assert_eq!(zh_surface["blocker"]["label"], "物料不足");
    assert!(zh_surface["blocker"]["detail"].is_null());
    assert_eq!(zh_surface["player_leverage"]["label"], "执行中");

    let en_surface = build_commercial_surface(
        "en",
        &json!({
            "goalKind": "create_first_world_feedback",
            "goalTitle": "确认第一条世界反馈",
            "blockerKind": "material_shortage",
            "blockerLabel": "物料不足",
            "blockerDetail": "铁矿石不足",
            "executionState": "executing",
            "executionStateLabel": "执行中",
            "nextStepHint": "先请求一次快照",
            "recommendedAction": {
                "actionId": "claim_first_agent",
                "label": "认领第一个 Agent",
                "executeKind": "gameplay_action"
            }
        }),
        &[],
        &[],
        &[],
        &[],
        &Value::Null,
    );
    assert_eq!(
        en_surface["objective"]["title"],
        "Confirm the first world feedback"
    );
    assert_eq!(en_surface["next_action"]["label"], "Claim first Agent");
    assert_eq!(en_surface["blocker"]["label"], "Missing Material");
    assert!(en_surface["blocker"]["detail"].is_null());
    assert_eq!(en_surface["player_leverage"]["label"], "Executing");
}

#[test]
fn commercial_surface_covers_all_industrial_goal_kinds_and_sub_goals_bilingually() {
    for (goal_id, goal_kind, blocker_kind, expected_zh, expected_en) in [
        (
            "first_session_loop.configure_llm_access",
            "create_first_world_feedback",
            Some("llm_required"),
            "执行玩法前请先配置模型访问",
            "Configure LLM access before gameplay execution",
        ),
        (
            "first_session_loop.recover_runtime_sync",
            "create_first_world_feedback",
            Some("runtime_sync_unavailable"),
            "恢复已确认运行时同步",
            "Recover committed runtime sync",
        ),
        (
            "post_onboarding.turn_material_flow_into_output",
            "turn_material_flow_into_output",
            None,
            "将物料流转化为实际产出",
            "Turn material flow into output",
        ),
        (
            "post_onboarding.start_factory_run",
            "start_factory_run",
            None,
            "启动首次工厂生产",
            "Start your first factory run",
        ),
        (
            "post_onboarding.establish_first_capability",
            "establish_first_capability",
            None,
            "建立第一项可持续工业能力",
            "Establish your first sustainable capability",
        ),
        (
            "post_onboarding.stabilize_first_line_after_output",
            "stabilize_first_line",
            None,
            "将首次产出巩固为韧性产线",
            "Harden your first output into resilient production",
        ),
    ] {
        let zh = build_commercial_surface(
            "zh",
            &json!({
                "goalId": goal_id,
                "goalKind": goal_kind,
                "blockerKind": blocker_kind,
                "goalTitle": expected_en,
                "recommendedAction": {
                    "actionId": "build_factory_assembler_mk1",
                    "label": "Queue Assembler MK1 construction",
                    "executeKind": "gameplay_action"
                }
            }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        assert_eq!(zh["objective"]["title"], expected_zh);
        assert_eq!(zh["next_action"]["label"], "排队建造一型装配机");

        let en = build_commercial_surface(
            "en",
            &json!({
                "goalId": goal_id,
                "goalKind": goal_kind,
                "blockerKind": blocker_kind,
                "goalTitle": expected_zh,
                "recommendedAction": {
                    "actionId": "build_factory_assembler_mk1",
                    "label": "排队建造一型装配机",
                    "executeKind": "gameplay_action"
                }
            }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        assert_eq!(en["objective"]["title"], expected_en);
        assert_eq!(
            en["next_action"]["label"],
            "Queue Assembler MK1 construction"
        );
    }
}

#[test]
fn shared_gameplay_i18n_catalog_localizes_all_actions_and_blockers_without_script_drift() {
    let catalog = shared_gameplay_i18n_catalog();
    assert!(!catalog.raw.goals_by_id.is_empty());
    assert!(!catalog.raw.causality_labels.is_empty());

    for (kind_token, target_goal_id) in &catalog.raw.goal_kind_aliases {
        assert!(
            catalog.raw.goals_by_id.contains_key(target_goal_id),
            "goalKindAliases.{kind_token} must point to a valid goalsById entry"
        );
    }

    for (blocker_kind, [expected_zh, expected_en]) in &catalog.raw.blocker_labels {
        let zh = build_commercial_surface(
            "zh",
            &json!({ "blockerKind": blocker_kind, "blockerLabel": expected_en }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        let en = build_commercial_surface(
            "en",
            &json!({ "blockerKind": blocker_kind, "blockerLabel": expected_zh }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        assert_eq!(zh["blocker"]["label"], expected_zh.as_str());
        assert_eq!(en["blocker"]["label"], expected_en.as_str());
        assert!(contains_cjk(expected_zh));
        assert!(!contains_cjk(expected_en));
    }

    for (action_id, [_, catalog_en]) in &catalog.raw.action_labels_by_id {
        let token = normalize_gameplay_token(Some(action_id));
        let expected_pair = catalog
            .actions_by_token
            .get(&token)
            .expect("normalized action token must exist in bridge lookup table");
        let zh = build_commercial_surface(
            "zh",
            &json!({
                "recommendedAction": {
                    "actionId": action_id,
                    "label": catalog_en,
                    "executeKind": "gameplay_action"
                }
            }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        let en = build_commercial_surface(
            "en",
            &json!({
                "recommendedAction": {
                    "actionId": action_id,
                    "label": expected_pair[0],
                    "executeKind": "gameplay_action"
                }
            }),
            &[],
            &[],
            &[],
            &[],
            &Value::Null,
        );
        assert_eq!(zh["next_action"]["label"], expected_pair[0].as_str());
        assert_eq!(en["next_action"]["label"], expected_pair[1].as_str());
    }
}
