#![allow(unused_imports)]
use super::*;

#[test]
fn rust_host_state_projects_only_targetable_action_receipts_for_pixel_world_display() {
    let blocked = build_render_state(&sample_input());
    assert_eq!(
        blocked["receipt_target"],
        json!({ "agent_id": "agent-0", "state": "blocked" }),
        "a present blocked receipt must expose a display-only target cue for its rendered Agent"
    );

    let mut accepted_input = sample_input();
    accepted_input["gameplay"]["executionState"] = json!("accepted");
    accepted_input["gameplay"]["recentFeedback"]["stage"] = json!("accepted");
    let accepted = build_render_state(&accepted_input);
    assert_eq!(
        accepted["receipt_target"],
        json!({ "agent_id": "agent-0", "state": "accepted" }),
        "accepted/submitted receipt states must retain their target and state for the renderer"
    );

    let mut absent_input = sample_input();
    absent_input["gameplay"] = json!({});
    let absent = build_render_state(&absent_input);
    assert!(
        absent.get("receipt_target").is_none() || absent["receipt_target"].is_null(),
        "an absent receipt must not create a display target"
    );

    let mut unknown_target_input = sample_input();
    unknown_target_input["gameplay"]["acceptedIntentTarget"] = json!("agent-not-rendered");
    unknown_target_input["gameplay"]["recommendedAction"]["targetAgentId"] =
        json!("agent-not-rendered");
    let unknown_target = build_render_state(&unknown_target_input);
    assert!(
        unknown_target.get("receipt_target").is_none()
            || unknown_target["receipt_target"].is_null(),
        "a receipt targeting an Agent absent from RenderState must not create a visual target"
    );
}

#[test]
fn rust_host_state_projects_only_authoritative_active_intent_targets() {
    let mut active_input = sample_input();
    active_input["snapshot"]["player_gameplay"]["primary_intent"] = json!({
        "schema_version": 2,
        "intent_id": "intent:agent-0:accepted",
        "agent_id": "agent-0",
        "status": "accepted",
        "world_id": "world-test",
        "reorg_epoch": 0,
        "logical_time": 12,
        "event_seq": 4,
        "updated_at": 12,
        "source_class": "runtime_projection",
        "freshness": "current",
        "control_state": "controllable"
    });
    active_input["lists"]["agents"][0]["pos"] = json!({
        "x_cm": 4_900_000.0,
        "y_cm": 2_400_000.0,
        "z_cm": 0.0
    });
    let active = build_render_state(&active_input);
    assert_eq!(
        active["active_intent_target"],
        json!({ "agent_id": "agent-0", "status": "accepted" }),
        "an explicitly current, controllable runtime Intent may create one display-only target"
    );

    let mut production_shape = sample_input();
    production_shape["snapshot"]["player_gameplay"]["primary_intent"] =
        active_input["snapshot"]["player_gameplay"]["primary_intent"].clone();
    let projected_production_shape = build_render_state(&production_shape);
    assert!(
        projected_production_shape
            .get("active_intent_target")
            .is_none()
            || projected_production_shape["active_intent_target"].is_null(),
        "a canonical Intent without a snapshot-authored Agent position must fail closed"
    );

    for (field, value) in [
        ("schema_version", json!(1)),
        ("intent_id", Value::Null),
        ("world_id", Value::Null),
        ("reorg_epoch", Value::Null),
        ("logical_time", Value::Null),
        ("event_seq", Value::Null),
        ("updated_at", Value::Null),
        ("freshness", json!("stale")),
        ("control_state", json!("unavailable")),
        ("status", json!("completed")),
        ("agent_id", json!("agent-not-rendered")),
    ] {
        let mut rejected_input = active_input.clone();
        rejected_input["snapshot"]["player_gameplay"]["primary_intent"][field] = value;
        let rejected = build_render_state(&rejected_input);
        assert!(
            rejected.get("active_intent_target").is_none()
                || rejected["active_intent_target"].is_null(),
            "{field} must fail closed rather than infer an active Intent cue"
        );
    }

    let mut missing_position = active_input;
    missing_position["lists"]["agents"][0]["pos"] = Value::Null;
    let missing_position_state = build_render_state(&missing_position);
    assert!(
        missing_position_state["active_intent_target"].is_null(),
        "an active Intent with only a location-derived position must fail closed"
    );

    let mut missing_world_bounds = production_shape.clone();
    missing_world_bounds["snapshot"]["config"]["space"] = Value::Null;
    let missing_world_bounds_state = build_render_state(&missing_world_bounds);
    assert!(
        missing_world_bounds_state["active_intent_target"].is_null(),
        "an active Intent without authoritative world bounds must not use a fallback position"
    );

    for invalid_space in [
        json!({}),
        json!({ "width_cm": 0, "depth_cm": 5_000_000, "height_cm": 1_000_000 }),
        json!({ "width_cm": 10_000_000, "depth_cm": 0, "height_cm": 1_000_000 }),
        json!({ "width_cm": 10_000_000, "depth_cm": 5_000_000, "height_cm": 0 }),
    ] {
        let mut invalid_bounds = production_shape.clone();
        invalid_bounds["snapshot"]["config"]["space"] = invalid_space;
        assert!(
            build_render_state(&invalid_bounds)["active_intent_target"].is_null(),
            "an active Intent must reject incomplete or non-positive world bounds"
        );
    }
}

#[test]
fn rust_host_state_projects_only_enabled_rendered_recommended_targets_for_display() {
    let enabled = build_render_state(&sample_input());
    assert_eq!(
        enabled["recommended_target"],
        json!({ "agent_id": "agent-0" }),
        "the already-gated recommended action may point at its rendered Agent"
    );

    let mut disabled_input = sample_input();
    disabled_input["gameplay"]["recommendedAction"]["disabledReason"] = json!("Missing fuel");
    let disabled = build_render_state(&disabled_input);
    assert!(
        disabled.get("recommended_target").is_none() || disabled["recommended_target"].is_null(),
        "a disabled recommended action must not create a visual target"
    );

    let mut unknown_target_input = sample_input();
    unknown_target_input["gameplay"]["recommendedAction"]["targetAgentId"] =
        json!("agent-not-rendered");
    let unknown_target = build_render_state(&unknown_target_input);
    assert!(
        unknown_target.get("recommended_target").is_none()
            || unknown_target["recommended_target"].is_null(),
        "a recommendation for an Agent absent from RenderState must not create a visual target"
    );
}

#[test]
fn rust_host_state_localizes_command_board_surface_for_zh_locale() {
    let mut input = sample_input();
    input["locale"] = json!("zh-CN");
    input["gameplay"]["goalKind"] = json!("CreateFirstWorldFeedback");
    input["gameplay"]["goalTitle"] = json!("Create the first visible world feedback");
    input["gameplay"]["objective"] = json!(
        "Advance the world once and confirm that your action produces a visible state or event delta."
    );
    input["gameplay"]["nextStepHint"] =
        json!("Request a snapshot, advance 1 step, then inspect the new delta and events.");
    input["gameplay"]["recommendedAction"]["actionId"] = json!("build_factory_smelter_mk1");
    input["gameplay"]["recommendedAction"]["label"] = json!("Queue Smelter MK1 construction");

    let state = build_render_state(&input);
    let surface = &state["commercial_surface"];

    assert_eq!(surface["objective"]["title"], "确认第一条世界反馈");
    assert_eq!(state["goal_highlight"]["title"], "确认第一条世界反馈");
    assert_eq!(
        surface["objective"]["detail"],
        "先拿到一条明确世界反馈，再继续后续工业选择。"
    );
    assert_eq!(surface["next_action"]["label"], "排队建造一型冶炼炉");
    assert_eq!(
        surface["next_action"]["detail"],
        "先请求一次快照，推进 1 步，再检查新的世界变化和事件。"
    );

    let board_text = format!(
        "{}{}{}{}",
        surface["objective"]["title"].as_str().unwrap(),
        surface["objective"]["detail"].as_str().unwrap(),
        surface["next_action"]["label"].as_str().unwrap(),
        surface["next_action"]["detail"].as_str().unwrap()
    );
    assert!(
        !state["goal_highlight"]["title"]
            .as_str()
            .unwrap()
            .contains("Create the first visible world feedback")
    );
    assert!(!board_text.contains("Create the first visible world feedback"));
    assert!(!board_text.contains("Queue Smelter"));
    assert!(!board_text.contains("Request a snapshot"));
}

#[test]
fn rust_host_state_keeps_no_receipt_ambient_events_out_of_player_progress() {
    let mut input = sample_input();
    input["gameplay"] = json!({
        "goalTitle": "Recover sustainable capability",
        "objective": "Stabilize the first production line before expanding.",
        "progressDetail": "The first production line is waiting for a player command.",
        "executionState": "executing",
        "executionStateLabel": "Executing",
        "acceptedIntentSummary": "No player-facing accepted intent yet",
        "recentFeedback": Value::Null
    });

    let state = build_render_state(&input);
    let receipt = &state["commercial_surface"]["action_receipt"];
    assert_eq!(receipt["present"], false);
    assert_eq!(receipt["state"], "waiting_for_intent");
    assert_eq!(receipt["confidence"], "none");
    assert_eq!(receipt["title"], "No action receipt yet");
    assert_eq!(
        receipt["summary"],
        "No player-caused world change has been confirmed yet."
    );
    assert!(receipt["target_agent_id"].is_null());
}

#[test]
fn rust_host_state_formats_empty_world_onboarding_receipts_for_sync_failure_and_pending_claim() {
    let build_empty_onboarding_state = |gameplay: Value| {
        let mut input = sample_input();
        input["lists"]["agents"] = json!([]);
        input["lists"]["locations"] = json!([]);
        input["gameplay"] = gameplay;
        build_render_state(&input)
    };

    let claim_action = json!({
        "actionId": "claim_first_agent",
        "label": "Claim first Agent",
        "protocolAction": "gameplay_action.submit",
        "targetAgentId": "starter-agent-0",
        "disabledReason": Value::Null
    });
    let empty_blocker_detail = "runtime exposed an empty new-user world with no agents/locations; claim the first Agent to start the onboarding flow";

    let suppressed = build_empty_onboarding_state(json!({
        "goalTitle": "Recover committed runtime sync",
        "objective": "Repair the committed runtime feed before retrying the first world-feedback loop.",
        "progressDetail": "The first-session loop is blocked because the viewer cannot read a committed runtime world yet.",
        "progressPercent": 0,
        "blockerKind": "runtime_snapshot_empty_entities",
        "blockerLabel": "空快照",
        "blockerDetail": empty_blocker_detail,
        "executionState": "blocked",
        "executionStateLabel": "Blocked",
        "availableActions": [
            {
                "actionId": "request_snapshot",
                "label": "Refresh gameplay snapshot",
                "protocolAction": "request_snapshot",
                "targetAgentId": Value::Null,
                "disabledReason": Value::Null
            },
            claim_action.clone()
        ],
        "recentFeedback": {
            "action": "chain_sync",
            "stage": "blocked",
            "effect": "committed runtime sync failed before the viewer could observe new world state",
            "reason": "DistributedValidationFailed { reason: \"latest state root mismatch\" }",
            "hint": "repair the chain runtime sync path, then refresh gameplay",
            "deltaLogicalTime": 0,
            "deltaEventSeq": 0
        }
    }));
    let suppressed_receipt = &suppressed["commercial_surface"]["action_receipt"];
    assert_eq!(suppressed_receipt["present"], false);
    assert_eq!(suppressed_receipt["state"], "waiting_for_intent");
    assert_eq!(suppressed_receipt["confidence"], "none");
    assert_eq!(suppressed_receipt["title"], "No action receipt yet");
    assert_eq!(
        suppressed_receipt["summary"],
        "This is a new-user empty world; claim the first Agent first."
    );
    assert!(
        !suppressed_receipt["detail"]
            .as_str()
            .unwrap()
            .contains("DistributedValidationFailed")
    );
    assert_eq!(
        suppressed["blocker_highlight"]["kind"],
        "runtime_snapshot_empty_entities"
    );
    assert_eq!(
        suppressed["blocker_highlight"]["label"],
        "Claim the first Agent"
    );
    assert_eq!(
        suppressed["commercial_surface"]["blocker"]["label"],
        "Claim the first Agent"
    );

    let pending = build_empty_onboarding_state(json!({
        "goalTitle": "Claim the first Agent",
        "objective": "Start the new-user onboarding flow.",
        "progressDetail": "Waiting for committed world sync after submitting the first-Agent claim.",
        "progressPercent": 0,
        "blockerKind": "runtime_snapshot_empty_entities",
        "blockerLabel": "Claim the first Agent",
        "blockerDetail": empty_blocker_detail,
        "executionState": "accepted",
        "executionStateLabel": "Accepted",
        "executionCauseKind": "queued_for_execution",
        "executionCauseDetail": "Waiting for committed world sync; the Agent will appear after the synced snapshot lands.",
        "receiptTargetAgentId": "starter-agent-0",
        "acceptedIntentSummary": "submitted gameplay action claim_first_agent for starter-agent-0 to chain runtime as consensus action 1",
        "availableActions": [claim_action],
        "recentFeedback": {
            "action": "gameplay_action:claim_first_agent",
            "stage": "submitted",
            "effect": "submitted gameplay action claim_first_agent for starter-agent-0 to chain runtime as consensus action 1",
            "reason": Value::Null,
            "hint": "Waiting for committed world sync; the Agent will appear after the synced snapshot lands.",
            "deltaLogicalTime": 0,
            "deltaEventSeq": 0
        }
    }));
    let pending_receipt = &pending["commercial_surface"]["action_receipt"];
    assert_eq!(pending_receipt["present"], true);
    assert_eq!(pending_receipt["state"], "accepted");
    assert_eq!(pending_receipt["confidence"], "accepted_intent");
    assert_eq!(pending_receipt["title"], "Action accepted");
    assert!(
        pending_receipt["summary"]
            .as_str()
            .unwrap()
            .contains("submitted gameplay action claim_first_agent")
    );
    assert!(
        pending_receipt["detail"]
            .as_str()
            .unwrap()
            .contains("Waiting for committed world sync")
    );
    assert_eq!(pending_receipt["target_agent_id"], "starter-agent-0");
    assert_eq!(
        pending["blocker_highlight"]["kind"],
        "runtime_snapshot_empty_entities"
    );
    assert_eq!(
        pending["blocker_highlight"]["label"],
        "Claim the first Agent"
    );
}

#[test]
fn rust_host_state_keeps_acknowledgement_receipts_pending_until_committed_world_delta() {
    for stage in ["accepted", "submitted", "queued", "ack"] {
        let mut input = sample_input();
        input["gameplay"]["executionState"] = json!(stage);
        input["gameplay"]["executionStateLabel"] = json!(stage);
        input["gameplay"]["lastWorldChange"] = Value::Null;
        input["gameplay"]["recentFeedback"] = json!({
            "action": "build_factory_smelter_mk1",
            "stage": stage,
            "effect": "build request accepted by runtime; waiting for committed snapshot",
            "reason": Value::Null,
            "hint": "Waiting for the committed world snapshot.",
            "deltaLogicalTime": 0,
            "deltaEventSeq": Value::Null
        });

        let receipt = build_render_state(&input)["commercial_surface"]["action_receipt"].clone();
        assert_eq!(
            receipt["present"], true,
            "{stage} remains an explicit receipt"
        );
        assert_eq!(receipt["state"], stage);
        assert_eq!(
            receipt["confidence"], "accepted_intent",
            "{stage} is not committed"
        );
        assert_eq!(receipt["delta_logical_time"], 0);
        assert!(receipt["delta_event_seq"].is_null());
    }

    let mut stale_pending_delta = sample_input();
    stale_pending_delta["gameplay"]["executionState"] = json!("ack");
    stale_pending_delta["gameplay"]["lastWorldChange"] = Value::Null;
    stale_pending_delta["gameplay"]["recentFeedback"] = json!({
        "action": "build_factory_smelter_mk1",
        "stage": "ack",
        "effect": "ack payload included a sequence before completion",
        "deltaLogicalTime": 4,
        "deltaEventSeq": 9
    });
    let stale_receipt =
        build_render_state(&stale_pending_delta)["commercial_surface"]["action_receipt"].clone();
    assert_eq!(stale_receipt["confidence"], "accepted_intent");

    let non_committed =
        build_render_state(&sample_input())["commercial_surface"]["action_receipt"].clone();
    assert_eq!(non_committed["state"], "blocked");
    assert_eq!(non_committed["confidence"], "accepted_intent");
    assert_eq!(non_committed["delta_logical_time"], Value::Null);
    assert_eq!(non_committed["delta_event_seq"], Value::Null);
}

#[test]
fn rust_host_state_only_marks_explicit_committed_receipts_as_world_delta() {
    for stage in ["completed_no_progress", "blocked"] {
        let mut input = sample_input();
        input["gameplay"]["executionState"] = json!(stage);
        input["gameplay"]["recentFeedback"] = json!({
            "action": "build_factory_smelter_mk1",
            "stage": stage,
            "effect": "the request did not complete",
            "reason": "the request made no committed progress",
            "hint": "repair the blocker before retrying",
            "deltaLogicalTime": 7,
            "deltaEventSeq": 11
        });

        let receipt = build_render_state(&input)["commercial_surface"]["action_receipt"].clone();
        assert_eq!(receipt["present"], true);
        assert_eq!(receipt["state"], stage);
        assert_eq!(
            receipt["confidence"], "accepted_intent",
            "{stage} is not committed"
        );
        assert_eq!(receipt["delta_logical_time"], Value::Null);
        assert_eq!(receipt["delta_event_seq"], Value::Null);
    }

    let mut committed_input = sample_input();
    committed_input["gameplay"]["executionState"] = json!("completed");
    committed_input["gameplay"]["lastWorldChange"] =
        json!("Smelter committed a world-level production change.");
    committed_input["gameplay"]["recentFeedback"] = json!({
        "action": "build_factory_smelter_mk1",
        "stage": "completed_advanced",
        "effect": "the smelter advanced the committed world",
        "reason": Value::Null,
        "hint": "continue the production plan",
        "deltaLogicalTime": 7,
        "deltaEventSeq": 11
    });

    let committed =
        build_render_state(&committed_input)["commercial_surface"]["action_receipt"].clone();
    assert_eq!(committed["state"], "completed");
    assert_eq!(committed["confidence"], "world_delta");
    assert_eq!(committed["delta_logical_time"], 7);
    assert_eq!(committed["delta_event_seq"], 11);

    for stage in ["completed_advanced", "committed"] {
        let mut direct_committed_input = committed_input.clone();
        direct_committed_input["gameplay"]["executionState"] = json!(stage);
        direct_committed_input["gameplay"]["recentFeedback"]["stage"] = json!(stage);
        let direct_committed =
            build_render_state(&direct_committed_input)["commercial_surface"]["action_receipt"]
                .clone();
        assert_eq!(direct_committed["state"], stage);
        assert_eq!(direct_committed["confidence"], "world_delta");
        assert_eq!(direct_committed["title"], "World changed");
        assert_eq!(direct_committed["delta_logical_time"], 7);
        assert_eq!(direct_committed["delta_event_seq"], 11);
    }
}

#[test]
fn rust_host_state_keeps_rejected_unsupported_gameplay_receipt_non_successful() {
    let mut input = sample_input();
    input["gameplay"] = json!({
        "acceptedIntentId": "gameplay_action:unsupported",
        "acceptedIntentSummary": "Queue unsupported gameplay action for agent-0",
        "acceptedIntentScope": "gameplay_action",
        "acceptedIntentTarget": "agent-0",
        "executionState": "rejected",
        "executionStateLabel": "Rejected",
        "executionCauseKind": "unsupported_action",
        "executionCauseDetail": "raw cause must not be exposed to the player",
        "lastWorldChange": "raw stale world-change text must not be exposed",
        "recentFeedback": {
            "action": "raw attacker action payload",
            "stage": "rejected",
            "effect": "raw attacker effect payload",
            "reason": "unknown_gameplay_action: raw attacker reason payload",
            "hint": "raw attacker recovery payload",
            "deltaLogicalTime": 7,
            "deltaEventSeq": 11
        }
    });

    let receipt = build_render_state(&input)["commercial_surface"]["action_receipt"].clone();

    assert_eq!(receipt["present"], true);
    assert_eq!(receipt["state"], "rejected");
    assert_eq!(receipt["confidence"], "none");
    assert_eq!(receipt["title"], "Action rejected");
    assert_eq!(receipt["delta_logical_time"], Value::Null);
    assert_eq!(receipt["delta_event_seq"], Value::Null);
    assert_eq!(
        receipt["summary"],
        "The requested gameplay action was rejected before execution."
    );
    assert_eq!(
        receipt["detail"],
        "Choose a published gameplay action before retrying."
    );
    assert_ne!(receipt["confidence"], "accepted_intent");
    assert_ne!(receipt["title"], "Action accepted");
    assert!(!receipt["summary"].as_str().unwrap().contains("raw"));
    assert!(!receipt["detail"].as_str().unwrap().contains("raw"));
}
