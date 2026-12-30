import { normalizePhase4Wave1Surface } from "./phase4_wave1_surface.js"; import { normalizePhase4Wave2Surface } from "./phase4_wave2_surface.js"; import { normalizePhase4Wave3Surface } from "./phase4_wave3_surface.js";
import { normalizeRecipeSubstitution } from "./recipe_substitution.js";
import { feedbackForScope } from "./viewer_feedback_scope.js";
import {
  buildParticipantEntryRouting,
  buildRecentIntentReceipt,
  projectGameplayReceiptFeedback,
  firstClaimAwaitingOutcome,
  gameplayExecutionStateLabel,
  isClaimAction,
  claimActionAwaitingSync,
  resolveGameplayExecutionCause,
  resolveGameplayBlockerLabel,
  resolveGameplayExecutionSummary,
  resolveControlProofSummary,
} from "./viewer_gameplay_receipt_feedback.js";
import { normalizeIndustrialStarterProfile } from "./industrial_starter_outcome.js";
import { normalizeViewerAvailableActions } from "./viewer_feedback_actions.js";
import { buildGameplayEconomicSurface } from "./viewer_feedback_gameplay_economics.js";
import { buildValidationUnlockPreviewDisplayModel } from "./viewer_validation_unlock_preview_display_model.js";
import { buildWaitResolutionQuoteDisplayModel } from "./viewer_wait_resolution_quote_display_model.js";
import { normalizeFirstDeliveryPreview } from "./first_delivery_preview_display_model.js";
import { normalizeFactoryProductionFailureDisposition } from "./viewer_factory_failure_disposition_display_model.js";
import { createViewerPromptFeedbackModule } from "./viewer_prompt_feedback_module.js";
import {
  localizeGameplaySnapshotProjection,
  localizeStructuredGameplayReason,
  normalizeStructuredGameplayCode,
} from "./viewer_gameplay_snapshot_i18n.js";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js";
const isByproductKind = (k) => ["slag", "waste_resin", "structural_waste", "scrap"].includes(k) || String(k).endsWith("_scrap"), isSettledOutputKind = (f, spec, k) => spec?.per_kind_capacity?.[k] != null || isByproductKind(k) ? true : f.input_ledger === f.output_ledger && ["structural_frame", "heat_coil", "refractory_brick", "circuit_board", "servo_motor"].includes(k) ? false : ["iron_ore", "copper_ore", "silicate_ore", "carbon_fuel"].includes(k) ? Boolean(f.spec?.tags?.includes("miner")) : !(f.input_ledger === f.output_ledger && ["iron_ingot", "copper_wire", "polymer_resin", "alloy_plate"].includes(k) && f.spec?.tags?.includes("assembler") && !f.spec?.tags?.includes("smelter"));
export function deriveFactoryCapabilityBackpressureView(snapshot, gameplay) {
  const direct = gameplay?.factory_capability_backpressure ?? gameplay?.factoryCapabilityBackpressure, st = snapshot?.runtime_snapshot?.state, raw = st?.module_states?.["m4.capability_backpressure.v1"]; if (direct && typeof direct === "object") return direct; if (!st) return null;
  let reg = {}; if (raw) { try { reg = typeof raw === "string" ? JSON.parse(raw) : Array.isArray(raw) ? JSON.parse(new TextDecoder().decode(Uint8Array.from(raw))) : raw; } catch { return null; } }
  const facs = Object.values(st.factories || {}), hasByp = (x) => Object.entries(st.material_ledgers?.[x.output_ledger] || {}).some(([k, n]) => isByproductKind(k) && Number(n) > 0), f = facs.find((x) => Object.values(reg?.buffer_held_outputs || {}).some((h) => h.factory_id === x.factory_id)) || facs.find((x) => reg?.output_container_specs?.[x.factory_id]) || facs.find(hasByp) || st.factories?.["factory.assembler.mk1"] || st.factories?.["factory.smelter.mk1"] || facs[0]; if (!f) return null;
  const mounted_slots = Object.values(reg?.mounted_slots || {}).filter((s) => (s.host_target?.target_kind === "factory" && s.host_target.factory_id === f.factory_id) || (s.host_target?.target_kind === "site" && s.host_target.site_id === f.site_id)), heldList = Object.values(reg?.buffer_held_outputs || {}).filter((h) => h.factory_id === f.factory_id), extra = {}, spec = reg?.output_container_specs?.[f.factory_id], bals = st.material_ledgers?.[f.output_ledger] || {}; for (const h of heldList) for (const x of h.held_stacks || []) if (x.amount > 0) extra[x.kind] = (extra[x.kind] || 0) + Number(x.amount); for (const j of Object.values(st.pending_recipe_jobs || {})) if (j.factory_id === f.factory_id || j.output_ledger === f.output_ledger) for (const x of [...(j.produce || []), ...(j.byproducts || [])]) if (x.amount > 0) extra[x.kind] = (extra[x.kind] || 0) + Number(x.amount);
  const tracked = [...new Set([...Object.keys(spec?.per_kind_capacity || {}), ...Object.keys(extra), ...Object.entries(bals).filter(([k, v]) => Number(v) > 0 && isSettledOutputKind(f, spec, k)).map(([k]) => k)])].sort(); let distinct_slots_used = 0; const occupancy = tracked.map((kind) => { const committed_total = Math.max(0, Number(bals[kind] || 0)) + (extra[kind] || 0), hasCap = spec?.per_kind_capacity?.[kind] != null, capacity_limit = hasCap ? Number(spec.per_kind_capacity[kind]) : null, saturated = Boolean(spec && hasCap && committed_total >= capacity_limit); if (committed_total > 0) distinct_slots_used += 1; return { kind, committed_total, capacity_limit, saturated }; }).filter((o) => o.committed_total > 0 || spec != null);
  const clearance_comparisons = Object.entries(bals).filter(([k, n]) => isByproductKind(k) && Number(n) > 0).map(([byproduct_kind, n]) => { const available_amount = Number(n), off = Math.min(2, Math.floor(available_amount / 4)); return { byproduct_kind, available_amount, clear_to_sink_quote: { electricity_cost: Math.floor((available_amount - 1) / 2) + 1 }, slag_subgrade_backfill_quote: byproduct_kind === "slag" && off > 0 ? { slag_required: off * 4, structural_frame_offset: off } : null }; }), base_recipe_slots = f.spec?.recipe_slots ?? 1, rack = mounted_slots.some((s) => s.kind === "module_rack" && s.status?.state !== "retired" && (s.remaining_service_units ?? 1) > 0), maxSlots = spec?.max_distinct_slots != null ? Number(spec.max_distinct_slots) : null;
  return !spec && !mounted_slots.length && !heldList.length && !clearance_comparisons.length ? null : { factory_id: f.factory_id, site_id: f.site_id, base_recipe_slots, effective_concurrent_job_slots: rack ? Math.max(base_recipe_slots, 2) : base_recipe_slots, mounted_slots, distinct_slots_used, occupancy, is_backpressured: heldList.length > 0 || occupancy.some((o) => o.saturated) || Boolean(spec && maxSlots != null && distinct_slots_used >= maxSlots), clearance_comparisons };
}
function isRecord(value) {
  return value != null && typeof value === "object" && !Array.isArray(value);
}
function displayableStrings(value) {
  return Array.isArray(value)
    ? value.filter((entry) => typeof entry === "string").map((entry) => entry.trim()).filter(Boolean)
    : [];
}
function displayableString(value) {
  return typeof value === "string" && value.trim() ? value.trim() : null;
}
export function createViewerFeedbackModule({
  clone,
  feedbackBadgeClass,
  hostedActionPolicy,
  isAgentVisibleToCurrentSession,
  isLocaleZh,
  localeText,
  state,
}) {
  const promptFeedback = createViewerPromptFeedbackModule({ feedbackBadgeClass, isLocaleZh, localeText });
  function snapshotControlFeedback(feedback) {
    if (!feedback) return null;
    return {
      id: feedback.id,
      action: feedback.action,
      accepted: feedback.accepted,
      stage: feedback.stage,
      reason: feedback.reason,
      hint: feedback.hint,
      effect: feedback.effect,
      deltaLogicalTime: feedback.deltaLogicalTime || 0,
      deltaEventSeq: feedback.deltaEventSeq || 0,
      deltaTraceCount: feedback.deltaTraceCount || 0,
    };
  }
  function snapshotSemanticFeedback(feedback) {
    feedback = feedbackForScope(feedback,state);
    if (!feedback) return null;
    const response = promptFeedback.redactPromptControlResponse(feedback.response);
    return {
      id: feedback.id,
      kind: feedback.kind,
      action: feedback.action,
      agentId: feedback.agentId || null,
      targetAgentId: feedback.targetAgentId || feedback.agentId || response?.target_agent_id || null,
      requestId: feedback.requestId || response?.request_id || feedback.correlation || response?.correlation || null,
      correlation: feedback.correlation || response?.correlation || null,
      requestAuthNonce: feedback.requestAuthNonce ?? response?.request_auth_nonce ?? null,
      accepted: feedback.accepted,
      stage: feedback.stage,
      ok: feedback.ok,
      code: feedback.code || response?.reason_code || response?.code || normalizeStructuredGameplayCode(feedback.reason || response?.message) || null,
      reason: feedback.reason || null,
      effect: feedback.effect || null,
      response: clone(response) || null,
    };
  }
  function semanticFeedbackCode(feedback) {
    if (feedback?.kind === "prompt") {
      const resultCode = promptFeedback.semanticPromptFeedbackCode(feedback);
      if (resultCode) {
        return resultCode;
      }
    }
    if (!["error", "rejected", "expired", "blocked"].includes(feedback?.stage)) {
      return null;
    }
    const directCode = String(feedback?.code || feedback?.response?.reason_code || feedback?.response?.code || "").trim();
    if (directCode) {
      return normalizeStructuredGameplayCode(directCode) || directCode;
    }
    const inferred = normalizeStructuredGameplayCode(feedback?.reason || feedback?.response?.message || null);
    if (inferred) {
      return inferred;
    }
    const effectCode = String(feedback?.effect || "").trim();
    return effectCode || null;
  }
  function semanticFeedbackMessage(feedback) {
    const responseMessage = String(feedback?.response?.message || "").trim();
    if (responseMessage) {
      return responseMessage;
    }
    const reason = String(feedback?.reason || "").trim();
    return reason || null;
  }
  function describeSemanticFeedback(feedback, locale = state.uiLocale) {
    if (!feedback) {
      return null;
    }
    const code = semanticFeedbackCode(feedback);
    const diagnostics = semanticFeedbackMessage(feedback);
    const rejectionSummary = (fallbackZh, fallbackEn) => {
      const fallback = isLocaleZh(locale) ? fallbackZh : fallbackEn;
      if (diagnostics && code) {
        return `${fallback} ${code}: ${diagnostics}`;
      }
      if (diagnostics) {
        return `${fallback} ${diagnostics}`;
      }
      if (code) {
        return `${fallback} ${code}`;
      }
      return fallback;
    };
    const rejectionDetail = (fallbackZh, fallbackEn) =>
      diagnostics || code || (isLocaleZh(locale) ? fallbackZh : fallbackEn);
    const description = {
      label: feedback.stage || "idle",
      summary: feedback.effect || diagnostics || (isLocaleZh(locale) ? "反馈已更新。" : "Feedback updated."),
      detail: null,
      code,
      diagnostics,
      badgeClass: feedbackBadgeClass(feedback),
    };
    if (feedback.stage === "error") {
      if (code === "control_lost") {
        description.label = isLocaleZh(locale) ? "控制权已丢失" : "Control lost";
        description.summary = isLocaleZh(locale)
          ? "当前 Agent 控制权已失效。"
          : "Control of this Agent is no longer available.";
        description.detail = isLocaleZh(locale)
          ? "请重新认证并刷新当前绑定后再试。"
          : "Re-authenticate and refresh the current binding before retrying.";
        return description;
      }
      if (code === "llm_init_failed") {
        description.label = isLocaleZh(locale) ? "LLM 不可用" : "LLM unavailable";
        description.summary = isLocaleZh(locale)
          ? "当前栈没有可用的 LLM 配置，因此无法开始聊天。"
          : "Chat cannot start because this stack has no usable LLM configuration.";
        description.detail =
          isLocaleZh(locale)
            ? "请把 model、base URL 和 API key 写入当前 config.toml 或 OASIS7_LLM_* 环境变量，然后重启 launcher 栈。"
            : "Add model, base URL, and API key to the active config.toml or OASIS7_LLM_* env, then restart the launcher stack.";
        return description;
      }
      if (code === "target_version_not_found") {
        description.label = isLocaleZh(locale) ? "找不到回滚目标" : "Rollback target missing";
        description.summary = isLocaleZh(locale)
          ? "当前 Agent 没有这个可回滚版本。"
          : "The selected rollback version is not available for this agent.";
        description.detail = isLocaleZh(locale)
          ? "请先刷新 prompt 状态，或改选一个真实存在的保存版本后再重试。"
          : "Refresh prompt state or choose an existing saved version before retrying.";
        return description;
      }
      if (code === "rollback_noop") {
        description.label = isLocaleZh(locale) ? "回滚无变化" : "Rollback noop";
        description.summary = isLocaleZh(locale)
          ? "这个回滚目标不会改变当前 prompt。"
          : "That rollback target would not change the current prompt.";
        description.detail = isLocaleZh(locale)
          ? "只有在你确实要恢复不同 prompt 内容时，才需要选择更旧的版本。"
          : "Pick an older version only when you need to restore different prompt content.";
        return description;
      }
      if (feedback.kind === "prompt") {
        description.label = isLocaleZh(locale) ? "Prompt 失败" : "Prompt failed";
        description.summary = rejectionSummary("Prompt 控制没有完成。", "Prompt control did not complete.");
        description.detail = rejectionDetail(
          "后端没有返回更详细的拒绝原因；可展开诊断查看原始载荷。",
          "The backend did not return a more specific rejection reason; open diagnostics for the raw payload.",
        );
        return description;
      }
      if (feedback.kind === "chat") {
        description.label = isLocaleZh(locale) ? "聊天失败" : "Chat failed";
        description.summary = rejectionSummary("Agent 聊天没有完成。", "Agent chat did not complete.");
        description.detail = rejectionDetail(
          "后端没有返回更详细的拒绝原因；可展开诊断查看原始载荷。",
          "The backend did not return a more specific rejection reason; open diagnostics for the raw payload.",
        );
        return description;
      }
      if (feedback.kind === "gameplay_action") {
        const structured = localizeStructuredGameplayReason(code, locale, diagnostics);
        if (structured) {
          description.code = structured.code;
          description.label = structured.label;
          description.summary = structured.message;
          description.detail = structured.hint;
          return description;
        }
        description.label = isLocaleZh(locale) ? "玩法动作失败" : "Gameplay action failed";
        description.summary = rejectionSummary("正式玩法动作没有完成。", "The gameplay action did not complete.");
        description.detail = rejectionDetail(
          "runtime 没有返回更详细的拒绝原因；可展开诊断查看原始载荷。",
          "The runtime did not return a more specific rejection reason; open diagnostics for the raw payload.",
        );
        return description;
      }
      description.label = code || "Request failed";
      description.summary = diagnostics || (isLocaleZh(locale) ? "请求失败。" : "The request failed.");
      description.detail = isLocaleZh(locale)
        ? "展开诊断可查看后端原始载荷。"
        : "Open diagnostics for the raw backend payload.";
      return description;
    }
    if (feedback.kind === "prompt") {
      const promptResultDescription = promptFeedback.describePromptResult(feedback, locale);
      if (promptResultDescription) {
        return promptResultDescription;
      }
      description.label = isLocaleZh(locale) ? "提示词请求进行中" : "Prompt in progress";
      description.summary = feedback.effect || (isLocaleZh(locale) ? "提示词请求正在处理。" : "Prompt request is in flight.");
      description.detail = isLocaleZh(locale)
        ? "请等待受理或错误回执返回后再发起下一次提示词操作。"
        : "Wait for ack/error before issuing another prompt action.";
      return description;
    }

    if (feedback.kind === "chat") {
      if (feedback.stage === "ack") {
        const acceptedAtTick = Number(feedback?.response?.accepted_at_tick || 0);
        description.label = isLocaleZh(locale) ? "聊天已受理" : "Chat accepted";
        description.summary = isLocaleZh(locale)
          ? `消息已在世界时刻 ${acceptedAtTick} 进入运行时队列。`
          : `Message entered the runtime queue at tick ${acceptedAtTick}.`;
        description.detail = isLocaleZh(locale)
          ? "请查看「消息流」，确认玩家出站消息和后续 Agent 回应。"
          : "Watch Message Flow for the outbound player message and any inbound agent reply.";
        return description;
      }
      description.label = isLocaleZh(locale) ? "聊天进行中" : "Chat in progress";
      description.summary = feedback.effect || (isLocaleZh(locale) ? "聊天请求正在处理。" : "Chat request is in flight.");
      description.detail = isLocaleZh(locale)
        ? "请等待受理或错误回执返回后再发送下一条消息。"
        : "Wait for ack/error before sending another message.";
      return description;
    }
    if (feedback.kind === "gameplay_action") {
      const actionKind = String(feedback?.action || "").trim();
      if (actionKind === "request_snapshot") {
        if (feedback.stage === "ack") {
          description.label = isLocaleZh(locale) ? "快照刷新已请求" : "Snapshot refresh requested";
          description.summary = isLocaleZh(locale)
            ? "已发送快照刷新请求；正在等待最新世界快照。"
            : "Snapshot refresh requested; awaiting updated world snapshot.";
          description.detail = isLocaleZh(locale)
            ? "刷新快照为只读查询，不改变世界状态与 Agent 归属。"
            : "Snapshot refresh is a read-only query; it does not change world state or Agent ownership.";
          return description;
        }
        if (feedback.stage === "rejected" || feedback.stage === "error") {
          description.label = isLocaleZh(locale) ? "快照刷新失败" : "Snapshot refresh failed";
          description.summary = rejectionSummary("快照刷新请求未能发送。", "Snapshot refresh could not be sent.");
          description.detail = rejectionDetail(
            "连接未就绪或已断开；请核对连接状态后再试。",
            "Connection not ready or disconnected; check connection status before retrying.",
          );
          return description;
        }
        description.label = isLocaleZh(locale) ? "快照刷新中" : "Refreshing snapshot";
        description.summary = feedback.effect || (isLocaleZh(locale) ? "快照刷新请求正在处理。" : "Snapshot refresh request is in flight.");
        description.detail = isLocaleZh(locale)
          ? "请等待快照返回后再进行下一步。"
          : "Wait for snapshot update before proceeding.";
        return description;
      }
      if (feedback.stage === "rejected" || feedback.stage === "expired") {
        const fallbackCode = feedback.stage === "expired" ? "world_service_intent_expired" : "action_rejected";
        const structured = localizeStructuredGameplayReason(code || fallbackCode, locale, diagnostics);
        description.code = structured?.code || code || fallbackCode;
        description.label = structured?.label
          || (feedback.stage === "expired"
            ? (isLocaleZh(locale) ? "玩法意图已过期" : "Gameplay intent expired")
            : (isLocaleZh(locale) ? "玩法动作被拒绝" : "Gameplay action rejected"));
        description.summary = structured?.message
          || rejectionSummary("正式玩法动作在执行前被拒绝。", "The gameplay action was rejected before execution.");
        description.detail = structured?.hint
          || rejectionDetail(
            "请核对原请求关联信息与刷新后的可用动作后再决定下一步。",
            "Review the correlated request details and refreshed available actions before taking the next step.",
          );
        return description;
      }
      if (feedback.stage === "ack") {
        const acceptedAtTick = Number(feedback?.response?.accepted_at_tick || 0);
        const message = String(feedback?.response?.message || "");
        const submittedToChain = /\bsubmitted\b.*\bchain runtime\b/i.test(message);
        description.label = isLocaleZh(locale) ? "玩法动作已受理" : "Gameplay action accepted";
        description.summary = isLocaleZh(locale)
          ? `动作已在世界时刻 ${acceptedAtTick} 进入运行时队列。`
          : `The action entered the runtime queue at tick ${acceptedAtTick}.`;
        description.detail = submittedToChain
          ? (isLocaleZh(locale)
            ? `${message}。正在等待已确认世界同步；同步完成后 Agent 会出现在世界里。`
            : `${message}. Waiting for committed world sync; the Agent will appear after the synced snapshot lands.`)
          : message
            || (isLocaleZh(locale)
              ? "请继续观察玩法反馈或刷新后的快照。"
              : "Watch gameplay feedback or the refreshed snapshot for the next world-state change.");
        return description;
      }
      const zhEffects = { "queued for signing and send": "已入队等待签名与发送", "registering player session": "正在注册玩家会话", "building auth proof": "正在构建签名凭证", "original request context changed before send": "原始请求上下文在发送前已变更", "gameplay action sent; waiting for ack": "玩法动作已发送；正在等待受理回执", "request received; waiting for authoritative result and owner binding": "请求已接收；正在等待权威结果与归属绑定", "refreshing player session": "正在刷新玩家会话", "hosted authorization expired; reconciling authoritative result": "托管授权已过期；正在核对权威执行结果", "player session refresh blocked by current account Agent boundary": "当前账号的 Agent 边界阻止了玩家会话刷新" };
      const localizedEffect = isLocaleZh(locale) && feedback.effect ? (zhEffects[feedback.effect] || feedback.effect.replace(/^gameplay action accepted at tick (\d+)$/, "玩法动作已在第 $1 步受理")) : feedback.effect;
      description.label = isLocaleZh(locale) ? "玩法动作进行中" : "Gameplay action in progress";
      description.summary = localizedEffect || (isLocaleZh(locale) ? "玩法动作请求正在处理。" : "Gameplay action request is in flight.");
      description.detail = isLocaleZh(locale)
        ? "请等待受理回执或新的玩法快照更新。"
        : "Wait for ack/error or a new gameplay snapshot update.";
      return description;
    }
    return description;
  }
  const describePromptVersionState = (feedback = state.lastPromptFeedback, locale = state.uiLocale) =>
    promptFeedback.describePromptVersionState(state, feedback, locale);

  function buildGameplaySummary(locale = state.uiLocale) {
    const lastGameplayActionFeedback = feedbackForScope(state.lastGameplayActionFeedback,state);
    const gameplay = state.snapshot?.player_gameplay;
    if (!gameplay || typeof gameplay !== "object") {
      return null;
    }
    const modelAgents = state.snapshot?.model?.agents || {};
    const agents = Object.keys(modelAgents);
    const subjectKind = gameplay.gameplay_capability?.subject?.kind;
    const personalSubjectDetail = subjectKind === "spectator"
      ? localeText(locale, "当前仅展示公开世界；尚未确定个人归属，选择目标不会赋予所有权。", "Showing the public world; personal ownership is not resolved. Selecting a target does not establish ownership.")
      : subjectKind === "unavailable"
        ? localeText(locale, "个人主体当前不可用；公开世界实体不代表已绑定的个人 Agent。", "The personal owner is unavailable; public world entities do not establish a bound personal Agent.")
        : null;
    const locations = Object.keys(state.snapshot?.model?.locations || {});
    const missingAgents = agents.length === 0;
    const missingLocations = locations.length === 0;
    const boundOwnerSync = state.auth?.available && state.auth?.registrationStatus === "registered"
      && Boolean(state.auth?.boundAgentId) && state.viewerProtocol?.capabilities?.includes("canonical_agent_chat_v1");
    let emptyEntityBlocker = missingAgents || missingLocations
      ? (() => {
        const missingLabel = missingAgents && missingLocations
          ? localeText(locale, "agents 与 locations", "agents and locations")
          : missingAgents
            ? "agents"
            : "locations";
        return {
          blockerKind: "runtime_snapshot_empty_entities",
          blockerDetail: localeText(
            locale,
            missingAgents && missingLocations
              ? "当前 gameplay 快照没有 Agent / 地点；如果这是新用户空世界，请先认领第一个 Agent。"
              : `当前 gameplay 快照缺少 ${missingLabel}；如果这是新用户空世界，请先认领第一个 Agent。`,
            missingAgents && missingLocations
              ? "The current gameplay snapshot has no agents/locations; if this is a new-user empty world, claim the first Agent first."
              : `The current gameplay snapshot is missing ${missingLabel}; if this is a new-user empty world, claim the first Agent first.`,
          ),
          nextStepHint: localeText(
            locale,
            "如果页面显示“认领第一个 Agent”，先提交认领；只有认领入口缺失时才刷新快照或检查 runtime bootstrap。",
            "If the page shows Claim First Agent, submit that claim first; only refresh the snapshot or inspect runtime bootstrap when the claim entry is missing.",
          ),
          disabledReason: localeText(
            locale,
            `当前快照缺少 ${missingLabel}；先完成第一个 Agent 认领。`,
            `Current snapshot is missing ${missingLabel}; claim the first Agent first.`,
          ),
        };
      })()
      : null;
    if (emptyEntityBlocker && boundOwnerSync) {
      emptyEntityBlocker = {
        blockerKind: "agent_owner_sync_pending",
        blockerDetail: localeText(locale, "已绑定的 Agent 正在同步，请勿重复领取。", "Your bound Agent is syncing; do not claim another Agent."),
        nextStepHint: localeText(locale, "等待 Agent 同步，或刷新玩法快照核对当前归属。", "Wait for Agent sync, or refresh the gameplay snapshot to verify current ownership."),
        disabledReason: localeText(locale, "等待已绑定 Agent 同步。", "Waiting for the bound Agent to sync."),
      };
    }
    const progressRaw = Number(gameplay.progress_percent);
    const progressPercent = Number.isFinite(progressRaw)
      ? Math.max(0, Math.min(100, Math.floor(progressRaw)))
      : null;
    const acceptedIntentId = gameplay.accepted_intent_id || null;
    const intentSummary = gameplay.intent_summary || null;
    const intentScope = gameplay.intent_scope || null;
    const intentTarget = gameplay.intent_target || null;
    const statusReason = gameplay.status_reason || null;
    const lastWorldChange = gameplay.last_world_change || null;
    const resumeAnchor = gameplay.resume_anchor || null;
    const resumeNextStep = gameplay.resume_next_step || null;
    const agentExists = (agentId) => Boolean(String(agentId || "").trim() && modelAgents[String(agentId || "").trim()]);
    const pendingClaim = firstClaimAwaitingOutcome(lastGameplayActionFeedback) ? lastGameplayActionFeedback : firstClaimAwaitingOutcome(gameplay.recent_feedback) ? gameplay.recent_feedback : null;
    const firstAgentClaimSyncPending = emptyEntityBlocker && pendingClaim;
    if (firstAgentClaimSyncPending) emptyEntityBlocker = { ...emptyEntityBlocker,
      nextStepHint: localeText(locale, "等待并刷新原请求的权威结果；请勿重复提交认领。", "Refresh the original request's authoritative result; do not submit the claim again."),
      disabledReason: localeText(locale, "认领结果待确认，正在等待权威结果；依赖 Agent 绑定的操作暂不可用。", "Claim outcome unconfirmed, awaiting authoritative result; actions requiring Agent binding are unavailable."),
    };
    let availableActions = normalizeViewerAvailableActions({
      gameplay,
      locale,
      localeText,
      agentExists,
      emptyEntityBlocker,
      firstAgentClaimSyncPending,
    });
    const runtimeConfig = (() => { try { return viewerRuntimeConfig?.() || {}; } catch { return {}; } })();
    // A registered binding is only a pending display hint; it grants no command authority.
    // The private signed owner read and backend ownership checks remain authoritative.
    if (boundOwnerSync) {
      availableActions = availableActions.filter(action => action.actionId !== "claim_first_agent");
    }
    const {localGameplayFeedback,recentFeedback} = projectGameplayReceiptFeedback(gameplay,lastGameplayActionFeedback,intentTarget);
    const runtimeBlockerKind = gameplay.blocker_kind || null;
    const runtimeBlockerDetail = gameplay.blocker_detail || null;
    const runtimeAlreadyPublishedEmptyEntityBlocker = !boundOwnerSync
      && runtimeBlockerKind === "runtime_snapshot_empty_entities";
    const recentStage = String(recentFeedback?.stage || "").trim().toLowerCase();
    const recentActionNorm = String(recentFeedback?.action || "").replace(/^gameplay_action:/, "").trim();
    const isGoalAffectingRecentFeedback = Boolean(recentFeedback && recentActionNorm && recentActionNorm !== "request_snapshot");
    const recentFeedbackRejectedOrExpired = isGoalAffectingRecentFeedback && ["rejected", "expired", "error"].includes(recentStage);
    const recentFeedbackPendingOrUnknown = isGoalAffectingRecentFeedback && ["pending", "received", "unknown", "sent", "queued", "submitted"].includes(recentStage);
    const recentStructuredReason = recentFeedback
      ? localizeStructuredGameplayReason(recentFeedback.code, locale, recentFeedback.reason)
      : null;
    const pendingEmptyWorldClaimSync = Boolean(
      emptyEntityBlocker
      && (claimActionAwaitingSync(recentFeedback) || claimActionAwaitingSync(pendingClaim))
    );
    const participantRouting = buildParticipantEntryRouting({
      auth: state.auth,
      hostedAccess: state.hostedAccess,
      runtimeConfig,
      modelAgents,
      availableActions,
      recentFeedback,
      recentStructuredReason,
      recentStage,
      recentFeedbackRejectedOrExpired,
      recentFeedbackPendingOrUnknown,
      locale,
      localeText,
    });
    availableActions = participantRouting.availableActions;
    const participantEntry = participantRouting.participantEntry;
    const baseBlockerKind = runtimeAlreadyPublishedEmptyEntityBlocker
      ? runtimeBlockerKind
      : emptyEntityBlocker
        ? emptyEntityBlocker.blockerKind
        : runtimeBlockerKind;
    const baseBlockerDetail = runtimeAlreadyPublishedEmptyEntityBlocker
      ? runtimeBlockerDetail || emptyEntityBlocker?.blockerDetail || null
      : emptyEntityBlocker
        ? emptyEntityBlocker.blockerDetail
        : runtimeBlockerDetail;
    const resolvedBlockerKind = baseBlockerKind
      || (recentFeedbackRejectedOrExpired
        ? (recentStructuredReason?.code || recentFeedback.code || (recentStage === "expired" ? "world_service_intent_expired" : "action_rejected"))
        : recentFeedbackPendingOrUnknown
          ? (recentStage === "unknown" ? "outcome_unconfirmed" : "gameplay_request_pending")
          : null);
    const resolvedBlockerDetail = baseBlockerDetail
      || (recentFeedbackRejectedOrExpired
        ? (recentStructuredReason?.message || recentFeedback.reason || recentFeedback.effect || null)
        : recentFeedbackPendingOrUnknown
          ? (recentFeedback.effect || recentFeedback.hint || localeText(locale, "最新玩法请求正在等待权威结果，请勿重复提交。", "Latest gameplay request is awaiting authoritative outcome; do not resubmit."))
          : null);
    const resolvedStageStatus = pendingEmptyWorldClaimSync
      ? gameplay.stage_status || "accepted"
      : (emptyEntityBlocker || recentFeedbackRejectedOrExpired)
        ? "blocked"
        : recentFeedbackPendingOrUnknown && !gameplay.stage_status
          ? "pending"
          : gameplay.stage_status || null;
    const executionState = firstAgentClaimSyncPending && ["received", "pending", "unknown"].includes(pendingClaim.stage) ? pendingClaim.stage : pendingEmptyWorldClaimSync
      ? "accepted"
      : recentFeedbackRejectedOrExpired
      ? (recentStage === "expired" ? "expired" : "rejected")
      : recentFeedbackPendingOrUnknown && ["received", "pending", "unknown"].includes(recentStage)
      ? recentStage
      : emptyEntityBlocker
      ? "blocked"
      : gameplay.execution_state
      || (() => {
        if (["accepted", "submitted", "queued", "ack"].includes(recentStage)) {
          return "accepted";
        }
        if (recentStage === "rejected") {
          return "rejected";
        }
        if (recentStage === "expired") {
          return "expired";
        }
        if (["blocked", "completed_no_progress"].includes(recentStage)) {
          return "blocked";
        }
        if (recentStage === "completed_advanced") {
          return "completed";
        }
        if (resolvedStageStatus === "blocked") {
          return "blocked";
        }
        if (resolvedStageStatus === "branch_ready") {
          return "completed";
        }
        return "executing";
      })();
    const executionStateLabel = gameplayExecutionStateLabel(executionState, locale, localeText);
    const executionStateMachine = [
      ...["received", "pending", "unknown"].map(id => ({ id, label: gameplayExecutionStateLabel(id, locale, localeText) })),
      { id: "accepted", label: localeText(locale, "已接受", "Accepted") },
      { id: "executing", label: localeText(locale, "执行中", "Executing") },
      { id: "blocked", label: localeText(locale, "已阻塞", "Blocked") },
      { id: "completed", label: localeText(locale, "已完成", "Completed") },
      { id: "rejected", label: localeText(locale, "已拒绝", "Rejected") },
      { id: "expired", label: localeText(locale, "已过期", "Expired") },
    ];
    const { executionCauseKind, executionCauseLabel } = resolveGameplayExecutionCause(
      executionState === "expired" ? "rejected" : executionState,
      pendingEmptyWorldClaimSync,
      emptyEntityBlocker,
      gameplay,
      locale,
      localeText,
    );
    const executionCauseDetail = pendingEmptyWorldClaimSync
      ? recentFeedback?.hint || recentFeedback?.effect || resolvedBlockerDetail || null
      : recentFeedbackRejectedOrExpired
      ? recentStructuredReason?.message || recentFeedback?.reason || resolvedBlockerDetail || null
      : emptyEntityBlocker
      ? resolvedBlockerDetail || emptyEntityBlocker.blockerDetail || null
      : gameplay.causality_detail
      || (() => {
        if (executionState === "blocked") {
          return resolvedBlockerDetail || recentFeedback?.reason || null;
        }
        if (executionState === "accepted") {
          return recentFeedback?.hint || recentFeedback?.effect || null;
        }
        if (executionState === "completed") {
          return recentFeedback?.effect || gameplay.progress_detail || null;
        }
        if (executionState === "rejected" || executionState === "expired") {
          return recentStructuredReason?.message || recentFeedback?.reason || null;
        }
        return null;
      })();
    const executionSummary = resolveGameplayExecutionSummary(executionState, executionCauseKind, recentStructuredReason, locale, localeText);
    const blockerLabel = resolveGameplayBlockerLabel(resolvedBlockerKind, locale, localeText, localizeStructuredGameplayReason);
    const factoryProductionFailureDisposition = normalizeFactoryProductionFailureDisposition(
      gameplay.factory_production_failure_disposition ?? gameplay.factoryProductionFailureDisposition,
      locale,
      localeText, availableActions,
    );
    const narrativeNextStep = pendingEmptyWorldClaimSync
      ? localeText(
        locale,
        "认领动作已提交到本地世界，正在等待已确认世界同步；同步完成后 Agent 会出现在世界里。",
        "The claim has been submitted to the local world and is waiting for committed world sync; the Agent will appear after the synced snapshot lands.",
      )
      : participantEntry?.active
      ? participantEntry.nextStep
      : recentFeedbackRejectedOrExpired && recentStructuredReason?.hint
      ? recentStructuredReason.hint
      : emptyEntityBlocker
      ? emptyEntityBlocker.nextStepHint
      : gameplay.next_step_hint || resumeNextStep || null;
    const recoveryCueText = [
      resolvedBlockerKind,
      narrativeNextStep,
      resumeNextStep,
      statusReason,
      recentFeedback?.reason,
      recentFeedback?.hint,
    ]
      .filter(Boolean)
      .join(" ")
      .toLowerCase();
    const isRecoveryChoiceState =
      Boolean(resolvedBlockerKind)
      || executionState === "blocked"
      || (executionState !== "completed" && /\b(blocked|blocker|recover|recovery|repair|restore|replenish|refresh|snapshot|advance|confirm|prove|resume)\b/.test(recoveryCueText));
    const wantsSnapshotProof = emptyEntityBlocker || /\b(refresh|snapshot|fresh state|world state)\b/.test(recoveryCueText);
    const wantsAdvanceProof = /\b(advance|step|apply|confirm|prove|verify|check)\b/.test(recoveryCueText);
    const wantsResumeProof = /\b(resume|recover|restore|replenish|repair)\b/.test(recoveryCueText);
    const starterOcClaimAvailable = availableActions.some((action) => (
      action.executeKind === "claim_starter_oc"
      && !action.disabledReason
    ));
    const starterOcBlocksChat = starterOcClaimAvailable && availableActions.some((action) => (
      action.executeKind === "agent_chat"
      && String(action.disabledReason || "").toLowerCase().includes("starter oc")
    ));
    const genericRecommendedAction = availableActions
      .filter((action) => !action.disabledReason)
      .sort((left, right) => {
        const priority = (action) => {
          if (starterOcBlocksChat && action.executeKind === "claim_starter_oc") return -1;
          if (isRecoveryChoiceState) {
            if (action.executeKind === "claim_first_agent") return -1;
            return {
              request_snapshot: wantsSnapshotProof ? 0 : 2,
              step: wantsAdvanceProof ? 0 : 1,
              play: wantsResumeProof ? 1 : 2,
              claim_first_agent: 1,
              claim_starter_oc: 1,
              gameplay_action: 4,
              agent_chat: 5,
            }[action.executeKind] ?? 6;
          }
          return {
            claim_first_agent: 0,
            claim_starter_oc: 0,
            gameplay_action: 0,
            step: 1,
            play: 2,
            request_snapshot: 3,
            agent_chat: 4,
          }[action.executeKind] ?? 5;
        };
        return priority(left) - priority(right);
      })[0] || null;
    const factoryFailureRecoveryAction = factoryProductionFailureDisposition?.recoveryAction;
    const recommendedAction = factoryProductionFailureDisposition
      ? factoryFailureRecoveryAction?.executeKind === "none" ? null : availableActions.find((action) => (
        action.actionId === factoryProductionFailureDisposition.recoveryActionId
        && action.executeKind === factoryFailureRecoveryAction?.executeKind && !action.disabledReason
      )) || null
      : genericRecommendedAction;
    const recoveryActionDetail = (action, economicSurface) => {
      if (!action) return null;
      if (action.disabledReason) return action.disabledReason;
      if (action.executeKind === "request_snapshot") {
        if (firstAgentClaimSyncPending) {
          return localeText(
            locale,
            "只读状态查询：刷新玩法快照，核对原认领请求的权威结果；不改变世界时钟与 Agent 归属。",
            "Read-only query: refresh the gameplay snapshot to check the original claim's authoritative result; does not advance world clock or alter Agent ownership.",
          );
        }
        return localeText(
          locale,
          "刷新快照，先确认阻塞项是否仍存在，再决定是否提交新的玩法动作。",
          "Refresh the snapshot to confirm whether the blocker is still present before submitting another gameplay action.",
        );
      }
      if (action.executeKind === "step") {
        if (firstAgentClaimSyncPending) {
          return localeText(
            locale,
            "观察器时钟控制：推进一个已确认世界节拍；认领结果待确认前不代表已获得玩家入场或 Agent 控制权。",
            "Observer clock control: advance one committed step; does not grant player entry or Agent authority while claim outcome is unconfirmed.",
          );
        }
        return localeText(
          locale,
          "推进一个已确认世界节拍，再检查提交结果及阻塞项是否变化。",
          "Advance one committed step, then inspect the committed result and whether the blocker changed.",
        );
      }
      if (action.executeKind === "play") {
        if (firstAgentClaimSyncPending) {
          return localeText(
            locale,
            "观察器时钟控制：恢复实时推进；认领结果待确认前不代表已获得玩家入场或 Agent 控制权。",
            "Observer clock control: resume live progression; does not grant player entry or Agent authority while claim outcome is unconfirmed.",
          );
        }
        return localeText(
          locale,
          "恢复实时推进，再检查实际回执和当前世界状态。",
          "Resume live progression, then inspect the actual receipts and current world state.",
        );
      }
      if (!isRecoveryChoiceState) {
        return localeText(
          locale,
          "可以直接从正式网页入口执行。",
          "Playable directly from the formal Web entry.",
        );
      }
      if (economicSurface?.repairAction) {
        return localeText(
          locale,
          `下一步操作指引：${economicSurface.repairAction}`,
          `Next action guidance: ${economicSurface.repairAction}`,
        );
      }
      return narrativeNextStep
        || localeText(
          locale,
          "先读取当前指引并检查世界状态，再决定下一步。",
          "Read the current guidance and inspect the world state before choosing the next action.",
        );
    };
    const acceptedIntentSummary = intentSummary
      || acceptedIntentId
      || (pendingEmptyWorldClaimSync ? recentFeedback?.effect || recentFeedback?.action : null)
      || localeText(
        locale,
        "还没有一条被正式接受的玩家意图",
        "No player-facing accepted intent yet",
      );
    const acceptedIntentDetail = (() => {
      if (lastWorldChange) {
        return lastWorldChange;
      }
      if (statusReason) {
        return statusReason;
      }
      if (recentFeedback?.hint) {
        return recentFeedback.hint;
      }
      if (firstAgentClaimSyncPending && ["received", "pending", "unknown"].includes(pendingClaim?.stage)) {
        return localeText(
          locale,
          "认领请求结果待确认，请刷新快照或继续等待链上已确认快照同步；请勿重复提交认领。",
          "Claim request outcome is unconfirmed; refresh the snapshot or keep waiting for the committed chain snapshot to sync. Do not resubmit.",
        );
      }
      if (pendingEmptyWorldClaimSync) {
        return localeText(
          locale,
          "系统已经收到认领请求，正在等待链上已确认快照把新 Agent 同步到观察器。",
          "The system has accepted the claim and is waiting for the committed chain snapshot to sync the new Agent into the viewer.",
        );
      }
      return localeText(
        locale,
        "先提交一个玩法动作，再看系统如何确认、推进或阻塞它。",
        "Submit one gameplay action first, then read how the system confirms, advances, or blocks it.",
      );
    })();
    const narrativeBlockerDetail = pendingEmptyWorldClaimSync
      ? recentFeedback?.hint || resolvedBlockerDetail || statusReason || null
      : resolvedBlockerDetail || statusReason || recentFeedback?.reason || null;
    const economicSurface = buildGameplayEconomicSurface({
      locale,
      localeText,
      gameplay,
      availableActions,
      recommendedAction,
      recentFeedback,
      blockerLabel,
      narrativeNextStep,
      lastWorldChange,
    });
    const enrichedAvailableActions = availableActions.map((action) => ({
      ...action,
      playerDetail: recoveryActionDetail(action, economicSurface),
    }));
    const enrichedRecommendedAction = recommendedAction
      ? enrichedAvailableActions.find((action) => action.actionId === recommendedAction.actionId && action.executeKind === recommendedAction.executeKind)
        || {
          ...recommendedAction,
          playerDetail: recoveryActionDetail(recommendedAction, economicSurface),
        }
      : null;
    const controlProofConsequence = [
      executionCauseLabel,
      executionCauseDetail,
    ].filter(Boolean).join(": ") || executionSummary || lastWorldChange || null;
    const controlProofRecovery = enrichedRecommendedAction?.label
      || enrichedRecommendedAction?.actionId
      || economicSurface?.repairAction
      || blockerLabel
      || null;
    const primaryIntent = gameplay.primary_intent || {};
    const receipt = primaryIntent.agency_read_model?.causal_receipt;
    const matchingReceipt = receipt?.intent_id === primaryIntent.intent_id && primaryIntent.intent_id
      && primaryIntent.agent_id && isAgentVisibleToCurrentSession(primaryIntent.agent_id)
      && Number.isSafeInteger(receipt?.action_id) && receipt.action_id >= 0
      && displayableString(receipt.receipt_id) && displayableString(receipt.commit_id);
    const recentIntentReceipt = buildRecentIntentReceipt({
      isGoalAffectingRecentFeedback,
      recentFeedback,
      recentStage,
      recentFeedbackRejectedOrExpired,
      recentFeedbackPendingOrUnknown,
      recentStructuredReason,
    });
    const controlProofSummary = resolveControlProofSummary(matchingReceipt, receipt, recentIntentReceipt, locale, localeText);
    const controlProof = {
      intentId: displayableString(gameplay.primary_intent?.intent_id),
      agentId: displayableString(gameplay.primary_intent?.agent_id),
      primaryNextStep: displayableString(primaryIntent.next_step),
      agency: gameplay.primary_intent?.intent_id && gameplay.primary_intent?.agent_id && isAgentVisibleToCurrentSession(gameplay.primary_intent.agent_id)
        ? clone(gameplay.primary_intent.agency_read_model || null)
        : null,
      recentReceipt: recentIntentReceipt,
      intent: displayableString(primaryIntent.message) || acceptedIntentSummary,
      consequence: controlProofConsequence,
      recovery: participantEntry?.active ? participantEntry.ctaLabel : controlProofRecovery,
      nextMove: narrativeNextStep,
      summary: controlProofSummary,
      state: executionState,
    };
    const availabilityLabel = (value) => (
      value === true
        ? "available"
        : value === false
          ? "unavailable"
          : "unverified"
    );
    const agencyMoves = {
      interrupt: availabilityLabel(gameplay.can_interrupt),
      reprioritize: availabilityLabel(gameplay.can_reprioritize),
      correction: gameplay.replacement_intent_summary
        || gameplay.reprioritize_hint
        || gameplay.escalation_hint
        || null,
      handoff: gameplay.handoff_result
        || gameplay.override_reason
        || null,
      summary: localeText(
        locale,
        "核心能动性动词：不要只等 AI 自动继续，优先提供打断、重排、纠偏与新旧意图交接。",
        "P1 player verbs: do not only wait for AI to continue; expose interrupt, reprioritize, correction, and handoff.",
      ),
    };
    const sameLoopRepeatCount = Number(gameplay.same_loop_repeat_count);
    const normalizedRepeatCount = Number.isFinite(sameLoopRepeatCount)
      ? Math.max(0, Math.floor(sameLoopRepeatCount))
      : null;
    const grindOnlyFlag = gameplay.grind_only_flag === true;
    const leverageClass = gameplay.leverage_class || gameplay.player_leverage_class || null;
    const progressionProof = {
      firstWinGoal: gameplay.first_win_goal_id
        || gameplay.first_win_definition
        || null,
      playerAction: gameplay.player_action || null,
      worldChange: gameplay.world_change_due_to_player || null,
      leverageVerdict: gameplay.player_leverage_verdict
        || gameplay.player_leverage_score
        || null,
      leverageClass,
      antiGrind: leverageClass
        ? `${leverageClass}${normalizedRepeatCount == null ? "" : ` · repeat=${normalizedRepeatCount}`}${grindOnlyFlag ? " · grind_only" : ""}`
        : grindOnlyFlag
          ? localeText(locale, "纯重复刷取风险已触发", "grind_only risk is active")
          : localeText(locale, "等待杠杆类型与反刷验证数据", "Waiting for leverage_class / anti-grind truth"),
      summary: localeText(
        locale,
        "首场胜利验证：证明玩家动作带来可恢复、可复用或可议价的新杠杆，而不只是增加产量。",
        "P1 first win: prove the player action creates recoverable, reusable, or negotiable leverage, not just more output.",
      ),
    };
    // The current domain query has no sponsorship evaluator. Legacy display
    // flags cannot establish a current dependency or an independent path.
    const dependencyStatus = "unverified";
    const fallbackTradeoffPreview = (
      Array.isArray(gameplay.fallback_tradeoff_preview)
        ? gameplay.fallback_tradeoff_preview
        : Array.isArray(gameplay.fallbackTradeoffPreview)
          ? gameplay.fallbackTradeoffPreview
          : []
    )
      .filter(isRecord)
      .map((option) => ({
        valueClass: option.value_class || option.valueClass || null,
        available: option.available === true,
        cost: displayableString(option.cost) || null,
        progressKept: displayableString(option.progress_kept ?? option.progressKept) || null,
        opportunityCost: displayableString(option.opportunity_cost ?? option.opportunityCost) || null,
        reason: displayableString(option.reason) || null,
        recommended: option.recommended === true,
      }));
    if (factoryProductionFailureDisposition) {
      fallbackTradeoffPreview.length = 0;
    }
    const waitResolutionQuote = factoryProductionFailureDisposition
      ? null
      : buildWaitResolutionQuoteDisplayModel(
        gameplay.wait_resolution_quote ?? gameplay.waitResolutionQuote,
        locale,
        localeText,
      );
    if (waitResolutionQuote) {
      const safeWaitIndex = fallbackTradeoffPreview.findIndex((option) => option.valueClass === "safe_wait");
      fallbackTradeoffPreview.splice(safeWaitIndex < 0 ? fallbackTradeoffPreview.length : safeWaitIndex, safeWaitIndex < 0 ? 0 : 1, waitResolutionQuote.fallbackTradeoffOption);
    }
    const noSafeFallbackReason = displayableString(
      gameplay.no_safe_fallback_reason ?? gameplay.noSafeFallbackReason,
    );
    const requiredNextDecisionActionId = displayableString(
      gameplay.required_next_decision_action_id ?? gameplay.requiredNextDecisionActionId,
    );
    const requiredNextDecisionClass = displayableString(
      gameplay.required_next_decision_class ?? gameplay.requiredNextDecisionClass,
    );
    const noSafeFallbackHandoff = !factoryProductionFailureDisposition && (noSafeFallbackReason
      || requiredNextDecisionActionId
      || requiredNextDecisionClass
      ? {
        reason: noSafeFallbackReason,
        requiredNextDecisionActionId,
        requiredNextDecisionClass,
      }
      : null);
    // Legacy presentation flags/cost strings have no canonical action evidence.
    // They cannot recover executable options after reconnect or version upgrade.
    const recoveryOptionComparisons = [];
    const capabilityRecovery = Array.isArray(gameplay.gameplay_capability?.recovery)
      ? gameplay.gameplay_capability.recovery.filter(isRecord).map((option) => ({
        kind: displayableString(option.kind) || "unknown",
        status: displayableString(option.status) || "unknown",
        reasonCode: displayableString(option.reason_code) || "evidence_unavailable",
        summary: `${({repair: "Repair", rebuild: "Rebuild", pivot: "Pivot", current_recipe_run: "Run the current recipe"})[option.kind] || "Recovery"}: ${displayableString(option.status) || "unknown"} · ${({
          unsupported_recovery_action: "This recovery action is not supported.",
          spectator_has_no_personal_capability: "Select an owned Agent to inspect personal capability.",
          personal_owner_unavailable: "The current owner could not be resolved.",
          current_line_evidence_unavailable: "Current line evidence is unavailable.",
          current_execution_authority_unavailable: "Current execution authority could not be verified.",
          canonical_recipe_quote_unavailable: "A current recipe quote is unavailable.",
          canonical_recipe_admission_rejected: "Current rules or resources block this recipe run.",
          canonical_recipe_quote_available: "A current quote supports this run; submission will recheck it.",
        })[option.reason_code] || "Current evidence is unavailable."}`,

      }))
      : [];
    const canonicalRecoveryDescription = capabilityRecovery.length > 0
      ? capabilityRecovery.map((option) => option.summary).join(" / ")
      : localeText(locale, "恢复可行性未知：缺少当前权威证据", "Recovery feasibility unknown: current canonical evidence unavailable");
    const matureWorldContinuation = {
      dependencyStatus,
      recoveryOptions: canonicalRecoveryDescription,
      recoveryOptionComparisons,
      recoveryAssessments: capabilityRecovery.map(({kind, status, reasonCode}) => ({kind, status, reasonCode})),
      recoveryPath: canonicalRecoveryDescription,
      summary: localeText(locale,
        "当前恢复选项依赖权威证据；未支持或未确认的选项保持未知。",
        "Current recovery options require canonical evidence; unsupported or unconfirmed options remain unknown."),
    };
    const enabledGameplayActions = enrichedAvailableActions
      .filter((action) => !action.disabledReason && action.executeKind === "gameplay_action");
    const attractionCaused = gameplay.player_action && gameplay.world_change_due_to_player
      ? `${gameplay.player_action} -> ${gameplay.world_change_due_to_player}`
      : gameplay.player_action
        ? `${gameplay.player_action} -> ${localeText(locale, "等待玩家导致的世界变化", "waiting for player-caused world change")}`
        : localeText(locale, "等待玩家导致的世界变化", "waiting for player-caused world change");
    const attractionNewOption = leverageClass
      || gameplay.player_leverage_verdict
      || gameplay.first_win_goal_id
      || gameplay.branch_hint
      || enabledGameplayActions.map((action) => action.label || action.actionId).filter(Boolean).join(" / ")
      || localeText(locale, "等待新选择", "waiting for new option");
    const attractionWhyContinue = gameplay.branch_hint
      || narrativeNextStep
      || gameplay.resume_next_step
      || localeText(locale, "等待下一分支", "waiting for next branch");
    const attractionWaitingCostParts = [
      resolvedBlockerDetail || blockerLabel || statusReason || recentFeedback?.reason || null,
      normalizedRepeatCount != null ? `repeat=${normalizedRepeatCount}` : null,
      grindOnlyFlag ? "grind_only" : null,
    ].filter(Boolean);
    const attractionWaitingCost = attractionWaitingCostParts.length > 0
      ? attractionWaitingCostParts.join(" · ")
      : localeText(locale, "等待 / 未验证：尚未发布等待成本", "waiting/unverified: no waiting cost published");
    const attractionRecovery = capabilityRecovery.length > 0
      ? canonicalRecoveryDescription
      : localeText(locale, "等待恢复路径", "waiting for recovery path");
    const hasPlayerCausedWorldChange = Boolean(gameplay.player_action && gameplay.world_change_due_to_player);
    const hasNewOption = attractionNewOption !== localeText(locale, "等待新选择", "waiting for new option");
    const hasWhyContinue = attractionWhyContinue !== localeText(locale, "等待下一分支", "waiting for next branch");
    const hasAvailableRecovery = capabilityRecovery.some((option) => option.status === "available");
    const hasRecoveryPath = hasAvailableRecovery || Boolean(factoryFailureRecoveryAction
      && factoryFailureRecoveryAction.executeKind !== "none");
    const missingAttractionSignals = [
      !hasPlayerCausedWorldChange,
      !hasNewOption,
      !hasWhyContinue,
      !hasRecoveryPath,
    ].filter(Boolean).length;
    const attractionWeak =
      grindOnlyFlag
      || (normalizedRepeatCount != null && normalizedRepeatCount >= 3)
      || (progressPercent != null && progressPercent >= 80 && missingAttractionSignals >= 2)
      || missingAttractionSignals >= 3;
    const attractionVerdict = attractionWeak
      ? "progression_pass_but_attraction_weak"
      : hasPlayerCausedWorldChange && hasNewOption
        ? "attraction_evidence_present"
        : "attraction_watch";
    const attractionProof = {
      verdict: attractionVerdict,
      whatICaused: attractionCaused,
      newOption: attractionNewOption,
      whyContinue: attractionWhyContinue,
      waitingCost: attractionWaitingCost,
      recovery: attractionRecovery,
      summary: attractionWeak
        ? localeText(
          locale,
          "前 10/30 分钟吸引力预警：进度可以通过，但玩家造成的变化、新选择或恢复理由不足。",
          "First 10/30-minute attraction warning: progression can pass while attraction is weak because player-caused change, new option, or recovery reason is missing.",
        )
        : localeText(
          locale,
          "前 10/30 分钟吸引力证据：玩家能看到自己造成了什么、解锁了什么、为什么继续、等待代价和恢复路径。",
          "First 10/30-minute attraction proof: the player can see what they caused, what opened up, why to continue, the waiting cost, and the recovery path.",
        ),
    };
    const replayPlayerIntent = gameplay.player_action || null;
    const replayWorldResult = gameplay.world_change_due_to_player || null;
    const shareReplaySnippet = replayPlayerIntent && replayWorldResult
      ? [
        replayPlayerIntent,
        executionCauseLabel || executionStateLabel || executionState,
        replayWorldResult,
      ].filter(Boolean).join(" -> ")
      : null;
    const shareReplay = {
      playerIntent: replayPlayerIntent,
      agentExecution: executionCauseLabel || executionStateLabel || executionState || null,
      worldResult: replayWorldResult,
      nextBranch: gameplay.branch_hint || narrativeNextStep || null,
      snippet: shareReplaySnippet,
      summary: localeText(
        locale,
        "复盘分享片段：把玩家意图、世界执行、实际结果和下一分支组成一段可复盘的短故事。",
        "P2 share unit: player intent, AI/world execution, world result, and next branch should form a replayable short story.",
      ),
    };
    const branchRecommendations = (
      Array.isArray(gameplay.branch_recommendations)
        ? gameplay.branch_recommendations
        : Array.isArray(gameplay.branchRecommendations)
          ? gameplay.branchRecommendations
          : []
    ).map((recommendation) => {
      const rawPreview = recommendation.first_delivery_preview || recommendation.firstDeliveryPreview;
      return {
        actionId: recommendation.action_id || recommendation.actionId || null,
        routeLabel: recommendation.route_label || recommendation.routeLabel || null,
        immediateGain: recommendation.immediate_gain || recommendation.immediateGain || null, futureBeatChanged: recommendation.future_beat_changed || recommendation.futureBeatChanged || null,
        futureBeats: Array.isArray(recommendation.future_beats) ? recommendation.future_beats : Array.isArray(recommendation.futureBeats) ? recommendation.futureBeats : [],
        riskOrLockin: recommendation.risk_or_lockin || recommendation.riskOrLockin || null,
        nextSessionHook: recommendation.next_session_hook || recommendation.nextSessionHook || null,
        firstDeliveryPreview: normalizeFirstDeliveryPreview(rawPreview),
      };
    });
    const rawMicroDepotFacilities = (
      Array.isArray(gameplay.micro_depot_facilities)
        ? gameplay.micro_depot_facilities
        : Array.isArray(gameplay.microDepotFacilities)
          ? gameplay.microDepotFacilities
          : []
    );
    const microDepotFacilities = rawMicroDepotFacilities
      .filter(isRecord)
      .map((facility) => {
        const rawInventory = facility.available_units_by_kind ?? facility.availableUnitsByKind;
        const inventory = isRecord(rawInventory) ? clone(rawInventory) : {};
        return {
          facilityId: facility.facility_id || facility.facilityId || null,
          ownerClaimId: facility.owner_claim_id || facility.ownerClaimId || null,
          status: facility.status || null,
          locationId: facility.location_id || facility.locationId || null,
          serviceRadiusCm: facility.service_radius_cm ?? facility.serviceRadiusCm ?? null,
          inventoryRevision: facility.inventory_revision ?? facility.inventoryRevision ?? null,
          availableUnitsByKind: isRecord(inventory) ? inventory : {},
          throughputEpoch: facility.throughput_epoch ?? facility.throughputEpoch ?? null,
          throughputRemainingUnits: facility.throughput_remaining_units ?? facility.throughputRemainingUnits ?? null,
          throughputLimitUnitsPerEpoch: facility.throughput_limit_units_per_epoch ?? facility.throughputLimitUnitsPerEpoch ?? null,
          supportedResourceKinds: displayableStrings(
            facility.supported_resource_kinds ?? facility.supportedResourceKinds,
          ),
          moduleId: facility.module_id || facility.moduleId || null,
          moduleVersion: facility.module_version || facility.moduleVersion || null,
          wasmHash: facility.wasm_hash || facility.wasmHash || null,
          upkeepPaid: facility.upkeep_paid ?? facility.upkeepPaid ?? null,
          lastReceiptId: facility.last_receipt_id || facility.lastReceiptId || null,
          lastProposalHash: facility.last_proposal_hash || facility.lastProposalHash || null,
          availableActions: displayableStrings(facility.available_actions ?? facility.availableActions),
        };
      });
    const validationUnlockPreview = buildValidationUnlockPreviewDisplayModel(
      gameplay.validation_unlock_preview ?? gameplay.validationUnlockPreview,
      locale,
      isLocaleZh,
    );

    return localizeGameplaySnapshotProjection({
      personalSubjectDetail,
      stageId: gameplay.stage_id || null,
      stageStatus: resolvedStageStatus,
      acceptedIntentId,
      acceptedIntentSummary,
      acceptedIntentScope: intentScope,
      acceptedIntentTarget: intentTarget,
      receiptTargetAgentId: localGameplayFeedback ? localGameplayFeedback.agentId : intentTarget,
      acceptedIntentDetail,
      statusReason,
      lastWorldChange,
      resumeAnchor,
      resumeNextStep,
      executionState,
      executionStateLabel,
      executionStateMachine,
      executionSummary,
      executionCauseKind,
      executionCauseLabel,
      executionCauseDetail,
      goalId: gameplay.goal_id || null,
      goalKind: gameplay.goal_kind || null,
      goalTitle: gameplay.goal_title || null,
      objective: gameplay.objective || null,
      progressDetail: gameplay.progress_detail || null,
      progressPercent,
      blockerKind: resolvedBlockerKind,
      blockerLabel,
      blockerDetail: resolvedBlockerDetail,
      blockerSupplementalDetail: emptyEntityBlocker && runtimeBlockerDetail && !runtimeAlreadyPublishedEmptyEntityBlocker
        ? runtimeBlockerDetail
        : null,
      nextStepHint: firstAgentClaimSyncPending ? emptyEntityBlocker.nextStepHint : participantEntry?.active
        ? participantEntry.nextStep
        : runtimeAlreadyPublishedEmptyEntityBlocker
        ? gameplay.next_step_hint || emptyEntityBlocker?.nextStepHint || resumeNextStep || null
        : emptyEntityBlocker
          ? emptyEntityBlocker.nextStepHint
          : gameplay.next_step_hint || resumeNextStep || null,
      participantEntry,
      branchHint: gameplay.branch_hint || null,
      branchRecommendations,
      microDepotFacilities,
      validationUnlockPreview,
      factoryProductionFailureDisposition,
      factoryCapabilityBackpressure: deriveFactoryCapabilityBackpressureView(state.snapshot, gameplay), phase4Wave1Frontier: normalizePhase4Wave1Surface(state.snapshot, gameplay), phase4Wave2Veteran: normalizePhase4Wave2Surface(state.snapshot, gameplay), phase4Wave3Peacetime: normalizePhase4Wave3Surface(state.snapshot, gameplay),
      industrialStarterProfile: normalizeIndustrialStarterProfile(gameplay.starter_industrial_feasibility, gameplay.gameplay_capability?.energy_loop),
      recipeSubstitution: normalizeRecipeSubstitution(gameplay.recipe_substitution),
      narrativeBlockerDetail,
      narrativeNextStep,
      economicSurface,
      controlProof,
      attractionProof,
      agencyMoves,
      progressionProof,
      fallbackTradeoffPreview,
      waitResolutionQuote,
      noSafeFallbackHandoff,
      matureWorldContinuation,
      shareReplay,
      entityCounts: {
        agents: agents.length,
        locations: locations.length,
      },
      dilemmaTargetAgentIds: Array.isArray((gameplay.dilemma_inbox ?? gameplay.dilemmaInbox)?.cards)
        ? [...new Set((gameplay.dilemma_inbox ?? gameplay.dilemmaInbox).cards.map((c) => c?.agent_id ?? c?.agentId ?? c?.escalation_cause?.agent_id ?? c?.escalationCause?.agentId).filter((id) => typeof id === "string" && id.length > 0))]
        : [],
      availableActions: enrichedAvailableActions,
      recommendedAction: enrichedRecommendedAction,
      recentFeedback,
      agentClaim: clone(gameplay.agent_claim),
      assetGovernanceHandoff: isLocaleZh(locale)
        ? "资产 / 治理动作仍在独立通道处理；观察器这里不会直接暴露主代币转账表单。"
        : "Asset/governance actions remain a separate lane. viewer exposes no main token transfer form here.",
    }, locale);
  }

  return {
    buildGameplaySummary,
    describePromptVersionState,
    describeSemanticFeedback,
    snapshotControlFeedback,
    snapshotSemanticFeedback,
  };
}
