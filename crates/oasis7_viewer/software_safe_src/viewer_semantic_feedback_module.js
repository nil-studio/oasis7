import { feedbackForScope } from "./viewer_feedback_scope.js";
import { createViewerPromptFeedbackModule } from "./viewer_prompt_feedback_module.js";
import {
  localizeStructuredGameplayReason,
  normalizeStructuredGameplayCode,
} from "./viewer_gameplay_snapshot_i18n.js";

export function createViewerSemanticFeedbackModule({
  clone,
  feedbackBadgeClass,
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

  return {
    describePromptVersionState,
    describeSemanticFeedback,
    snapshotControlFeedback,
    snapshotSemanticFeedback,
  };
}
