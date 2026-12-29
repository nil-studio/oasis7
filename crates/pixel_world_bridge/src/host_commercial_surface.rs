use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Value, json};

use super::action_receipt_support::{
    action_receipt_title, has_enabled_first_agent_claim, is_authoritative_world_delta_stage,
    is_non_advancing_receipt_stage, is_pending_receipt_stage, is_rejected_receipt_stage,
    rejected_receipt_detail,
};
use super::{
    matches_locale_script, normalize_gameplay_token, obj, str_key, string_key, tr, zh_or_published,
};

const RAW_SHARED_GAMEPLAY_I18N_CATALOG: &str =
    include_str!("../../oasis7_viewer/software_safe_src/shared_gameplay_i18n_catalog.js");
const SHARED_CATALOG_PREFIX: &str = "export const SHARED_GAMEPLAY_I18N_CATALOG = ";

pub(super) type BilingualPair = [String; 2];

#[derive(Clone, Debug, Deserialize)]
pub(super) struct SharedGoalCopy {
    pub(super) title: BilingualPair,
    pub(super) objective: BilingualPair,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RawSharedGameplayCatalog {
    pub(super) schema_version: u32,
    pub(super) goals_by_id: BTreeMap<String, SharedGoalCopy>,
    pub(super) goal_kind_aliases: BTreeMap<String, String>,
    pub(super) bridge_sub_goal_ids: Vec<String>,
    pub(super) bridge_goals_by_kind: BTreeMap<String, SharedGoalCopy>,
    pub(super) bridge_default_goal: SharedGoalCopy,
    pub(super) blocker_labels: BTreeMap<String, BilingualPair>,
    #[cfg(test)]
    pub(super) causality_labels: BTreeMap<String, BilingualPair>,
    pub(super) action_labels_by_id: BTreeMap<String, BilingualPair>,
    pub(super) bridge_action_overrides_by_token: BTreeMap<String, BilingualPair>,
}

pub(super) struct ParsedSharedGameplayCatalog {
    pub(super) raw: RawSharedGameplayCatalog,
    pub(super) bridge_sub_goal_ids: BTreeSet<String>,
    pub(super) actions_by_token: BTreeMap<String, BilingualPair>,
}

pub(super) fn shared_gameplay_i18n_catalog() -> &'static ParsedSharedGameplayCatalog {
    static CATALOG: OnceLock<ParsedSharedGameplayCatalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let trimmed = RAW_SHARED_GAMEPLAY_I18N_CATALOG.trim();
        let json_body = trimmed
            .strip_prefix(SHARED_CATALOG_PREFIX)
            .and_then(|rest| rest.strip_suffix(';'))
            .expect("shared_gameplay_i18n_catalog.js must wrap a strict JSON object literal");
        let raw: RawSharedGameplayCatalog = serde_json::from_str(json_body)
            .expect("shared_gameplay_i18n_catalog.js JSON payload must deserialize");
        assert_eq!(
            raw.schema_version, 1,
            "unsupported shared_gameplay_i18n_catalog schemaVersion"
        );
        let bridge_sub_goal_ids = raw.bridge_sub_goal_ids.iter().cloned().collect();
        let mut actions_by_token = BTreeMap::new();
        for (action_id, pair) in &raw.action_labels_by_id {
            actions_by_token.insert(normalize_gameplay_token(Some(action_id)), pair.clone());
        }
        for (token, pair) in &raw.bridge_action_overrides_by_token {
            actions_by_token.insert(normalize_gameplay_token(Some(token)), pair.clone());
        }
        ParsedSharedGameplayCatalog {
            raw,
            bridge_sub_goal_ids,
            actions_by_token,
        }
    })
}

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

fn resolve_bridge_goal_copy(gameplay: &Value) -> &'static SharedGoalCopy {
    let catalog = shared_gameplay_i18n_catalog();
    let goal_id = str_key(gameplay, "goalId").unwrap_or("");
    let blocker_kind = str_key(gameplay, "blockerKind").unwrap_or("");
    if blocker_kind == "llm_required"
        && let Some(copy) = catalog
            .raw
            .goals_by_id
            .get("first_session_loop.configure_llm_access")
    {
        return copy;
    }
    if blocker_kind == "runtime_sync_unavailable"
        && let Some(copy) = catalog
            .raw
            .goals_by_id
            .get("first_session_loop.recover_runtime_sync")
    {
        return copy;
    }
    if catalog.bridge_sub_goal_ids.contains(goal_id)
        && let Some(copy) = catalog.raw.goals_by_id.get(goal_id)
    {
        return copy;
    }
    let normalized_kind = normalize_gameplay_token(str_key(gameplay, "goalKind"));
    if let Some(copy) = catalog.raw.bridge_goals_by_kind.get(&normalized_kind) {
        return copy;
    }
    if let Some(aliased_goal_id) = catalog.raw.goal_kind_aliases.get(&normalized_kind)
        && let Some(copy) = catalog.raw.goals_by_id.get(aliased_goal_id)
    {
        return copy;
    }
    if !goal_id.is_empty()
        && let Some(copy) = catalog.raw.goals_by_id.get(goal_id)
    {
        return copy;
    }
    &catalog.raw.bridge_default_goal
}

pub(super) fn localized_goal_title(locale: &str, gameplay: &Value) -> String {
    let published = str_key(gameplay, "goalTitle");
    let copy = resolve_bridge_goal_copy(gameplay);
    zh_or_published(locale, published, &copy.title[0], &copy.title[1])
}

pub(super) fn has_published_goal(gameplay: &Value) -> bool {
    if str_key(gameplay, "goalTitle").is_some_and(|title| !title.trim().is_empty()) {
        return true;
    }
    let catalog = &shared_gameplay_i18n_catalog().raw;
    let kind = normalize_gameplay_token(str_key(gameplay, "goalKind"));
    catalog.goal_kind_aliases.contains_key(&kind)
        || catalog.bridge_goals_by_kind.contains_key(&kind)
}

pub(super) fn localized_objective_detail(locale: &str, gameplay: &Value) -> String {
    let published = str_key(gameplay, "objective").or_else(|| str_key(gameplay, "progressDetail"));
    let copy = resolve_bridge_goal_copy(gameplay);
    zh_or_published(locale, published, &copy.objective[0], &copy.objective[1])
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
    let catalog = shared_gameplay_i18n_catalog();
    let action_id = normalize_gameplay_token(
        str_key(recommended_action, "actionId")
            .or_else(|| str_key(recommended_action, "protocolAction")),
    );
    if let Some(pair) = catalog.actions_by_token.get(&action_id) {
        return tr(locale, &pair[0], &pair[1]);
    }
    let label_token = normalize_gameplay_token(str_key(recommended_action, "label"));
    if label_token.contains("smeltermk1")
        && let Some(pair) = catalog
            .raw
            .action_labels_by_id
            .get("build_factory_smelter_mk1")
    {
        return tr(locale, &pair[0], &pair[1]);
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
    let catalog = &shared_gameplay_i18n_catalog().raw;
    if str_key(gameplay, "blockerKind") == Some("runtime_snapshot_empty_entities")
        && let Some(pair) = catalog
            .blocker_labels
            .get("runtime_snapshot_empty_entities")
    {
        return Some(tr(locale, &pair[0], &pair[1]));
    }
    if let Some(published) = str_key(gameplay, "blockerLabel")
        && matches_locale_script(locale, published)
    {
        return Some(published.to_string());
    }
    match str_key(gameplay, "blockerKind") {
        Some(kind) => catalog
            .blocker_labels
            .get(kind)
            .map(|pair| tr(locale, &pair[0], &pair[1]))
            .or_else(|| Some(kind.to_string())),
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
