use serde_json::{Value, json};

use super::action_receipt_support::{
    action_receipt_title, has_enabled_first_agent_claim, is_authoritative_world_delta_stage,
    is_non_advancing_receipt_stage, is_pending_receipt_stage, is_rejected_receipt_stage,
    rejected_receipt_detail,
};
use super::{
    matches_locale_script, normalize_gameplay_token, obj, str_key, string_key, tr, zh_or_published,
};

fn pick_known_agent_id(candidate_ids: Vec<Option<String>>, agents: &[Value]) -> Option<String> {
    candidate_ids.into_iter().flatten().find(|candidate| {
        agents
            .iter()
            .any(|agent| str_key(agent, "id") == Some(candidate.as_str()))
    })
}

// A published null is a player-level or unknown binding, never a request
// to borrow the recommendation or current observation target.
fn receipt_target_agent_id(gameplay: &Value) -> Option<String> {
    if gameplay.get("receiptTargetAgentId").is_some() {
        return string_key(gameplay, "receiptTargetAgentId");
    }
    let feedback = obj(gameplay, "recentFeedback");
    if feedback.get("agentId").is_some() {
        return string_key(feedback, "agentId");
    }
    string_key(gameplay, "acceptedIntentTarget")
}

fn build_action_receipt(locale: &str, gameplay: &Value) -> Value {
    let recent_feedback = obj(gameplay, "recentFeedback");
    let recent_feedback_action = str_key(recent_feedback, "action");
    let execution_stage = str_key(gameplay, "executionState");
    let feedback_stage = str_key(recent_feedback, "stage");
    let rejected =
        is_rejected_receipt_stage(execution_stage) || is_rejected_receipt_stage(feedback_stage);
    // Either canonical field may be omitted at compatibility boundaries, but an
    // explicit rejection must win over a stale accepted/executing state.
    let receipt_stage = rejected
        .then_some("rejected")
        .or(execution_stage)
        .or(feedback_stage);
    let has_non_advancing_stage = is_non_advancing_receipt_stage(execution_stage)
        || is_non_advancing_receipt_stage(feedback_stage);
    let has_world_delta = !rejected
        && !has_non_advancing_stage
        && !is_pending_receipt_stage(receipt_stage)
        && (is_authoritative_world_delta_stage(execution_stage)
            || is_authoritative_world_delta_stage(feedback_stage));
    // Keep the established zero-delta shape for an in-flight receipt, while
    // withholding deltas from rejected/non-advancing outcomes altogether.
    let exposes_receipt_delta =
        !rejected && (has_world_delta || is_pending_receipt_stage(receipt_stage));
    let has_player_intent = str_key(gameplay, "acceptedIntentId").is_some()
        || str_key(gameplay, "acceptedIntentScope").is_some()
        || str_key(gameplay, "acceptedIntentTarget").is_some()
        || recent_feedback_action.is_some_and(|action| action != "chain_sync");
    if str_key(gameplay, "blockerKind") == Some("runtime_snapshot_empty_entities")
        && has_enabled_first_agent_claim(gameplay)
        && !has_player_intent
    {
        return json!({
            "present": false,
            "state": "waiting_for_intent",
            "confidence": "none",
            "title": action_receipt_title(locale, "waiting_for_intent", false),
            "summary": tr(
                locale,
                "当前是新用户空世界，先认领第一个 Agent。",
                "This is a new-user empty world; claim the first Agent first.",
            ),
            "detail": tr(
                locale,
                "链同步回执不会作为阻塞主因显示；认领提交并同步后，Agent 会出现在世界里。",
                "Chain-sync feedback is not the primary blocker here; after the claim is submitted and synced, the Agent will appear in the world.",
            ),
            "target_agent_id": Value::Null,
            "effect_kind": Value::Null,
            "delta_logical_time": Value::Null,
            "delta_event_seq": Value::Null,
        });
    }
    let present = rejected
        || has_world_delta
        || has_player_intent
        || str_key(recent_feedback, "reason").is_some();
    let raw_state = receipt_stage.unwrap_or("waiting_for_intent");
    let state = if present {
        raw_state
    } else {
        "waiting_for_intent"
    };
    let confidence = if has_world_delta {
        "world_delta"
    } else if has_player_intent && !rejected {
        "accepted_intent"
    } else {
        "none"
    };
    let summary = if present {
        if rejected {
            tr(
                locale,
                "请求的玩法动作在执行前被拒绝。",
                "The requested gameplay action was rejected before execution.",
            )
        } else if has_world_delta {
            str_key(gameplay, "lastWorldChange")
                .or_else(|| str_key(recent_feedback, "effect"))
                .or_else(|| str_key(gameplay, "acceptedIntentSummary"))
                .or_else(|| str_key(recent_feedback, "action"))
                .or_else(|| str_key(gameplay, "executionSummary"))
                .unwrap_or("")
                .to_string()
        } else {
            str_key(recent_feedback, "effect")
                .or_else(|| str_key(gameplay, "acceptedIntentSummary"))
                .or_else(|| str_key(recent_feedback, "action"))
                .or_else(|| str_key(gameplay, "executionSummary"))
                .unwrap_or("")
                .to_string()
        }
    } else {
        tr(
            locale,
            "还没有一条玩家行动产生可确认的世界变化。",
            "No player-caused world change has been confirmed yet.",
        )
    };
    let detail = if present {
        if rejected {
            Some(rejected_receipt_detail(locale, gameplay, recent_feedback))
        } else {
            str_key(gameplay, "executionCauseDetail")
                .or_else(|| str_key(recent_feedback, "reason"))
                .or_else(|| str_key(recent_feedback, "hint"))
                .or_else(|| str_key(gameplay, "acceptedIntentDetail"))
                .or_else(|| str_key(gameplay, "progressDetail"))
                .map(ToString::to_string)
        }
    } else {
        Some(tr(
            locale,
            "先提交玩法动作或推进世界，再查看系统确认、阻塞或完成的回执。",
            "Submit a gameplay action or advance the world, then read whether the system accepted, blocked, or completed it.",
        ))
    };
    json!({
        "present": present,
        "state": state,
        "confidence": confidence,
        "title": action_receipt_title(locale, state, present),
        "summary": summary,
        "detail": detail,
        "target_agent_id": if present {
            receipt_target_agent_id(gameplay)
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
        "effect_kind": if present {
            string_key(gameplay, "executionCauseKind")
                .or_else(|| string_key(recent_feedback, "stage"))
                .map(Value::String)
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        },
        "delta_logical_time": if present && exposes_receipt_delta { obj(recent_feedback, "deltaLogicalTime").clone() } else { Value::Null },
        "delta_event_seq": if present && exposes_receipt_delta { obj(recent_feedback, "deltaEventSeq").clone() } else { Value::Null },
    })
}

pub(super) fn localized_goal_title(locale: &str, gameplay: &Value) -> String {
    let published = str_key(gameplay, "goalTitle");
    let goal_id = str_key(gameplay, "goalId").unwrap_or("");
    let blocker_kind = str_key(gameplay, "blockerKind").unwrap_or("");
    if goal_id == "first_session_loop.configure_llm_access" || blocker_kind == "llm_required" {
        return zh_or_published(
            locale,
            published,
            "执行玩法前请先配置模型访问",
            "Configure LLM access before gameplay execution",
        );
    }
    if goal_id == "first_session_loop.recover_runtime_sync"
        || blocker_kind == "runtime_sync_unavailable"
    {
        return zh_or_published(
            locale,
            published,
            "恢复已确认运行时同步",
            "Recover committed runtime sync",
        );
    }
    if goal_id == "post_onboarding.stabilize_first_line_after_output" {
        return zh_or_published(
            locale,
            published,
            "将首次产出巩固为韧性产线",
            "Harden your first output into resilient production",
        );
    }
    match normalize_gameplay_token(str_key(gameplay, "goalKind")).as_str() {
        "recovercapability" => zh_or_published(
            locale,
            published,
            "恢复可持续能力",
            "Recover sustainable capability",
        ),
        "turnmaterialflowintooutput" => zh_or_published(
            locale,
            published,
            "将物料流转化为实际产出",
            "Turn material flow into output",
        ),
        "startfactoryrun" => zh_or_published(
            locale,
            published,
            "启动首次工厂生产",
            "Start your first factory run",
        ),
        "establishfirstcapability" => zh_or_published(
            locale,
            published,
            "建立第一项可持续工业能力",
            "Establish your first sustainable capability",
        ),
        "stabilizefirstline" => zh_or_published(
            locale,
            published,
            "稳定第一条生产线",
            "Stabilize the first production line",
        ),
        "choosefirstexpansiontradeoff" | "choosemidlooppath" => zh_or_published(
            locale,
            published,
            "选择下一条扩张路径",
            "Choose the next expansion path",
        ),
        "createfirstworldfeedback" => zh_or_published(
            locale,
            published,
            "确认第一条世界反馈",
            "Confirm the first world feedback",
        ),
        _ => zh_or_published(
            locale,
            published,
            "进入世界，建立第一条能力链",
            "Enter the world and build the first capability chain",
        ),
    }
}

pub(super) fn has_published_goal(gameplay: &Value) -> bool {
    str_key(gameplay, "goalTitle").is_some_and(|title| !title.trim().is_empty())
        || matches!(
            normalize_gameplay_token(str_key(gameplay, "goalKind")).as_str(),
            "recovercapability"
                | "turnmaterialflowintooutput"
                | "startfactoryrun"
                | "stabilizefirstline"
                | "establishfirstcapability"
                | "choosefirstexpansiontradeoff"
                | "choosemidlooppath"
                | "createfirstworldfeedback"
        )
}

pub(super) fn localized_objective_detail(locale: &str, gameplay: &Value) -> String {
    let published = str_key(gameplay, "objective").or_else(|| str_key(gameplay, "progressDetail"));
    let goal_id = str_key(gameplay, "goalId").unwrap_or("");
    let blocker_kind = str_key(gameplay, "blockerKind").unwrap_or("");
    if goal_id == "first_session_loop.configure_llm_access" || blocker_kind == "llm_required" {
        return zh_or_published(
            locale,
            published,
            "当前世界需要激活可用的模型提供方后，才能执行玩法控制。",
            "This world requires an active LLM provider before gameplay controls are allowed.",
        );
    }
    if goal_id == "first_session_loop.recover_runtime_sync"
        || blocker_kind == "runtime_sync_unavailable"
    {
        return zh_or_published(
            locale,
            published,
            "重试首轮世界反馈循环前，请先恢复已确认的运行时数据流。",
            "Repair the committed runtime feed before retrying the first world-feedback loop.",
        );
    }
    if goal_id == "post_onboarding.stabilize_first_line_after_output" {
        return zh_or_published(
            locale,
            published,
            "仅有一次可见产出还不够；保持首条产线持续运转，直到能从中断中恢复为可重复能力。",
            "One visible output is not enough. Keep the first line alive until it survives interruption and resumes as a repeatable capability.",
        );
    }
    match normalize_gameplay_token(str_key(gameplay, "goalKind")).as_str() {
        "recovercapability" => zh_or_published(
            locale,
            published,
            "先恢复阻塞点，再确认生产线重新具备可经营能力。",
            "Recover the blocker first, then confirm the line is operable again.",
        ),
        "turnmaterialflowintooutput" => zh_or_published(
            locale,
            published,
            "不要停留在单次采集；把资源流推进为可见的工业产出。",
            "Do not stop at one-off harvesting; push the resource flow into visible output.",
        ),
        "startfactoryrun" => zh_or_published(
            locale,
            published,
            "将已建成的工厂投入运转，转化为可重复的工业能力。",
            "Turn the factory you built into a running, repeatable capability.",
        ),
        "establishfirstcapability" => zh_or_published(
            locale,
            published,
            "首局引导循环已完成；建立第一项可持续工业成果，而非重复新手引导。",
            "The first-session action loop is complete. Create your first sustainable industrial result instead of repeating the tutorial.",
        ),
        "stabilizefirstline" => zh_or_published(
            locale,
            published,
            "先稳定第一条产线，再决定扩张、恢复或分工。",
            "Stabilize the first line before choosing expansion, recovery, or specialization.",
        ),
        "choosefirstexpansiontradeoff" | "choosemidlooppath" => zh_or_published(
            locale,
            published,
            "比较下一步带来的用途、弹性和分支价值，再推进。",
            "Compare the next move's use, resilience, and branch value before advancing.",
        ),
        "createfirstworldfeedback" => zh_or_published(
            locale,
            published,
            "先拿到一条明确世界反馈，再继续后续工业选择。",
            "Get one clear world feedback signal before continuing industrial choices.",
        ),
        _ => zh_or_published(
            locale,
            published,
            "先让 Agent、路线和资源关系变得可读，再推进下一步。",
            "Read the agent, route, and resource relationship before pushing the next move.",
        ),
    }
}

fn localized_next_action_label(locale: &str, gameplay: &Value) -> String {
    let recommended_action = obj(gameplay, "recommendedAction");
    let published = str_key(recommended_action, "label")
        .or_else(|| str_key(gameplay, "nextStepHint"))
        .or_else(|| str_key(gameplay, "narrativeNextStep"));
    if let Some(published) = published
        && matches_locale_script(locale, published)
    {
        return published.to_string();
    }
    let action_id = normalize_gameplay_token(
        str_key(recommended_action, "actionId")
            .or_else(|| str_key(recommended_action, "protocolAction")),
    );
    let label_token = normalize_gameplay_token(str_key(recommended_action, "label"));
    match action_id.as_str() {
        "claimfirstagent" => return tr(locale, "认领第一个 Agent", "Claim first Agent"),
        "claimstarteroc" => return tr(locale, "领取第一笔启动 OC", "Claim starter OC"),
        "releaseagentclaim" => return tr(locale, "释放 Agent 认领控制权", "Release Agent claim"),
        "advancestep" | "livecontrolstep" => {
            return tr(locale, "推进世界一步", "Advance 1 step");
        }
        "requestsnapshot" => return tr(locale, "刷新世界快照", "Refresh world snapshot"),
        "resumeplay" | "livecontrolplay" => return tr(locale, "继续运行世界", "Resume live play"),
        "pauseplay" | "livecontrolpause" => return tr(locale, "暂停世界运行", "Pause live play"),
        "chatfirstagent" | "agentchat" => {
            return tr(
                locale,
                "向选中 Agent 发送消息",
                "Message the selected agent",
            );
        }
        "reprioritize" | "promptcontrolapply" => {
            return tr(
                locale,
                "调整该 Agent 的短期目标",
                "Replace this Agent's short-term goal",
            );
        }
        "buildfactoryassemblermk1" => {
            return tr(
                locale,
                "排队建造一型装配机",
                "Queue Assembler MK1 construction",
            );
        }
        "buildfactoryminermk1" => {
            return tr(locale, "排队建造一型采矿机", "Queue Miner MK1 construction");
        }
        "buildfactoryradiationpowermk1" => {
            return tr(
                locale,
                "排队建造一型辐射电站",
                "Queue Radiation Power Plant MK1 construction",
            );
        }
        "buildfactorythermalpowermk1" => {
            return tr(
                locale,
                "排队建造一型碳热电站",
                "Queue Carbon Thermal Power Plant MK1 construction",
            );
        }
        _ => {}
    }
    if action_id == "buildfactorysmeltermk1" || label_token.contains("smeltermk1") {
        return tr(
            locale,
            "排队建造一型冶炼炉",
            "Queue Smelter MK1 construction",
        );
    }
    match str_key(recommended_action, "executeKind") {
        Some("gameplay_action") => tr(
            locale,
            "提交推荐玩法动作",
            "Submit recommended gameplay action",
        ),
        Some("step") => tr(locale, "推进世界一步", "Advance the world one step"),
        Some("play") => tr(locale, "继续运行世界", "Keep the world running"),
        Some("request_snapshot") => tr(locale, "刷新世界快照", "Refresh world snapshot"),
        Some("agent_chat") => tr(
            locale,
            "向选中 Agent 发送消息",
            "Message the selected agent",
        ),
        _ => tr(
            locale,
            "选择一个 Agent 或推进世界一步",
            "Select an agent or advance the world one step",
        ),
    }
}

pub(super) fn localized_blocker_label(locale: &str, gameplay: &Value) -> Option<String> {
    if str_key(gameplay, "blockerKind") == Some("runtime_snapshot_empty_entities") {
        return Some(tr(locale, "认领第一个 Agent", "Claim the first Agent"));
    }
    if let Some(published) = str_key(gameplay, "blockerLabel")
        && matches_locale_script(locale, published)
    {
        return Some(published.to_string());
    }
    match str_key(gameplay, "blockerKind") {
        Some("material_shortage") => Some(tr(locale, "物料不足", "Missing Material")),
        Some("power_shortage") => Some(tr(locale, "供电不足", "Power Shortage")),
        Some("governance_gate") => Some(tr(locale, "治理门槛", "Governance Gate")),
        Some("llm_required") => Some(tr(locale, "需要 LLM", "LLM Required")),
        Some("starter_oc_required") => Some(tr(locale, "需领取启动 OC", "Starter OC Required")),
        Some(kind) => Some(kind.to_string()),
        None => None,
    }
}

fn localized_optional_detail(locale: &str, published: Option<&str>) -> Option<String> {
    let published = published?;
    if matches_locale_script(locale, published) {
        return Some(published.to_string());
    }
    let token = normalize_gameplay_token(Some(published));
    if token.contains("requestasnapshot")
        || token.contains("advance1step")
        || token.contains("inspectthenewdelta")
    {
        return Some(tr(
            locale,
            "先请求一次快照，推进 1 步，再检查新的世界变化和事件。",
            "Request a snapshot, advance 1 step, then inspect the new delta and events.",
        ));
    }
    if token.contains("claimfirstagent") || token.contains("emptynewuserworld") {
        return Some(tr(
            locale,
            "当前是新用户空世界，请先认领第一个 Agent 开启引导流程。",
            "Empty new-user world; claim the first Agent to start onboarding.",
        ));
    }
    if token.contains("runningwithllm") {
        return Some(tr(
            locale,
            "玩法动作需要运行时以 --llm 模式启动。",
            "Gameplay requires runtime live server running with --llm.",
        ));
    }
    Some(tr(
        locale,
        "查看当前回执和阻塞原因，再决定下一步。",
        "Read the current receipt and blocker before choosing the next move.",
    ))
}

fn localized_execution_state_label(locale: &str, gameplay: &Value) -> String {
    if let Some(published) = str_key(gameplay, "executionStateLabel")
        && matches_locale_script(locale, published)
    {
        return published.to_string();
    }
    match str_key(gameplay, "executionState") {
        Some("executing") => tr(locale, "执行中", "Executing"),
        Some("blocked") => tr(locale, "受阻", "Blocked"),
        Some("rejected") => tr(locale, "已拒绝", "Rejected"),
        Some("accepted" | "sent" | "submitted") => tr(locale, "已受理", "Accepted"),
        Some("completed" | "applied") => tr(locale, "已完成", "Completed"),
        _ => tr(locale, "等待玩家意图", "Waiting for Intent"),
    }
}

pub(super) fn build_commercial_surface(
    locale: &str,
    gameplay: &Value,
    agents: &[Value],
    links: &[Value],
    fragment_terrain: &[Value],
    visual_hotspots: &[Value],
    selection: &Value,
) -> Value {
    // Observation, recommendation and original operation each retain their own identity.
    let active_agent_id = pick_known_agent_id(
        vec![if str_key(selection, "kind") == Some("agent") {
            string_key(selection, "id")
        } else {
            None
        }],
        agents,
    );
    let objective_title = localized_goal_title(locale, gameplay);
    let objective_detail = localized_objective_detail(locale, gameplay);
    let next_action_label = localized_next_action_label(locale, gameplay);
    let next_action_detail = localized_optional_detail(
        locale,
        str_key(obj(gameplay, "recommendedAction"), "disabledReason")
            .or_else(|| str_key(gameplay, "nextStepHint"))
            .or_else(|| str_key(gameplay, "executionSummary")),
    );
    let leverage_summary = str_key(gameplay, "acceptedIntentSummary")
        .or_else(|| str_key(gameplay, "lastWorldChange"))
        .filter(|text| matches_locale_script(locale, text))
        .map(ToString::to_string)
        .unwrap_or_else(|| {
            tr(
                locale,
                "还没有一条被正式接受的玩家意图",
                "No player-facing accepted intent yet",
            )
        });
    let leverage_detail = str_key(gameplay, "lastWorldChange")
        .or_else(|| str_key(gameplay, "executionCauseDetail"))
        .or_else(|| str_key(gameplay, "acceptedIntentDetail"))
        .or_else(|| str_key(gameplay, "progressDetail"))
        .filter(|text| matches_locale_script(locale, text))
        .map(ToString::to_string);
    let action_receipt = build_action_receipt(locale, gameplay);
    let blocker_label = localized_blocker_label(locale, gameplay);

    json!({
        "objective": {
            "title": objective_title,
            "detail": objective_detail,
            "progress_percent": obj(gameplay, "progressPercent").clone(),
        },
        "next_action": {
            "label": next_action_label,
            "detail": next_action_detail,
            "target_agent_id": string_key(obj(gameplay, "recommendedAction"), "targetAgentId")
                .map(Value::String)
                .unwrap_or(Value::Null),
            "execute_kind": string_key(obj(gameplay, "recommendedAction"), "executeKind")
                .map(Value::String)
                .unwrap_or(Value::Null),
        },
        "active_agent_id": active_agent_id,
        "player_leverage": {
            "state": str_key(gameplay, "executionState").unwrap_or("waiting_for_intent"),
            "label": localized_execution_state_label(locale, gameplay),
            "summary": leverage_summary,
            "detail": leverage_detail,
        },
        "action_receipt": action_receipt,
        "blocker": {
            "label": blocker_label,
            "detail": string_key(gameplay, "narrativeBlockerDetail")
                .or_else(|| string_key(gameplay, "blockerDetail"))
                .filter(|text| matches_locale_script(locale, text)),
        },
        "world_read": {
            "agents": agents.len(),
            "routes": links.len(),
            "fragments": fragment_terrain.len(),
            "hotspots": visual_hotspots.len(),
        },
    })
}
