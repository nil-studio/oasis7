import { tr } from "./viewer_i18n.js";
import { localizeAuthReconnectCopy } from "./viewer_auth_notice_i18n.js";
import { For, Show, createSignal } from "solid-js";
import { localizeAssetPolicyToken } from "./viewer_interaction_advanced_panels.jsx";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { EventCard, JsonBlock, MetricCard } from "./viewer_ui_cards.jsx";
import { HostedLoginForm } from "./viewer_hosted_login_gate.jsx";
import {
  LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE,
  isHostedPublicJoinDeploymentMode,
} from "./software_safe_constants.js";


const TIER_TITLE_ZH = {
  guest_session: "访客只读会话",
  player_session: "玩家控制会话",
  strong_auth: "强认证升级通道",
};

const TIER_STATUS_ZH = {
  active_guest: "当前为访客",
  superseded: "已由玩家会话接替",
  active_hosted_session: "当前生效会话",
  active_local_preview: "本地预览生效",
  issued_pending_register: "已签发待注册",
  pending_issue: "待领取会话",
  separate_upgrade_plane: "独立升级通道",
  upgrade_after_player_session: "登录后可升级",
  blocked_until_strong_auth: "需强认证解锁",
  preview_only: "仅本地预览",
};

const CAPABILITY_CODE_ZH = {
  enabled: "已启用",
  prompt_protocol_negotiating: "协议协商中",
  agent_not_bound: "未绑定行动体",
  player_session_required: "需玩家会话",
  strong_auth_required: "需强认证",
  preview_only: "仅预览",
  unavailable: "未启用",
};

const FEEDBACK_STAGE_ZH = {
  idle: "空闲",
  queued: "排队中",
  registering: "会话注册中",
  authorizing: "权限核验中",
  signing: "签名中",
  sent: "已发送",
  ack: "已确认",
  applied: "已生效",
  completed: "已完成",
  blocked: "受阻",
  rejected: "已拒绝",
  stale: "已过期",
  error: "错误",
};

function localizeTierReasonZh(tierId, rawReason) {
  const reason = String(rawReason || "");
  if (!reason) return "暂无说明";
  if (tierId === "guest_session") {
    return /superseded/i.test(reason)
      ? "当前已取得玩家会话身份，访客只读态已自动升级。"
      : "尚未签发玩家会话，当前浏览器保持只读观察模式。";
  }
  if (tierId === "player_session") {
    if (/hosted-issued player_id/i.test(reason)) return "已通过托管签发的玩家身份与内存 Ed25519 会话密钥解锁玩家交互控制。";
    if (/legacy viewer auth bootstrap/i.test(reason)) return "当前通过本地预览引导身份激活玩家会话控制。";
    if (/finishes runtime registration/i.test(reason)) return "已领取玩家会话，正在等待运行时完成会话注册。";
  }
  if (tierId === "strong_auth") {
    if (/separate upgrade plane/i.test(reason)) return "资产与高敏治理属于独立强认证平面；当前观察器仅保留正式玩法所需动作。";
    if (/completed runtime registration/i.test(reason)) return "玩家会话已完成注册，可按需发起提示词控制的后端二次核验。";
    if (/after the browser acquires a player_session/i.test(reason)) return "先领取玩家会话后，方可在该通道按需发起后端强认证升级。";
  }
  return reason;
}

const EVENT_KIND_ZH = {
  AgentMoved: "行动体移动",
  agent_moved: "行动体移动",
  ActionAccepted: "动作已受理",
  action_accepted: "动作已受理",
  RecipeScheduled: "产线配方已排程",
  recipe_scheduled: "产线配方已排程",
  PowerAlert: "电力告警",
  power_alert: "电力告警",
  ResourceTransferred: "物资转运",
  resource_transferred: "物资转运",
};

function formatRecentEventTitle(event, isZh) {
  const base = core.summarizeEventTitle(event);
  if (base && base !== "unknown") {
    if (!isZh) return base;
    const key = base.replace(/\s+/g, "_");
    return EVENT_KIND_ZH[key] || EVENT_KIND_ZH[base] || base;
  }
  const summary = typeof event?.summary === "string" && event.summary.trim() ? event.summary.trim() : "";
  const rawKind = typeof event?.kind === "string"
    ? event.kind.trim()
    : event?.kind && typeof event.kind === "object" && !Array.isArray(event.kind)
      ? Object.keys(event.kind)[0] || ""
      : typeof event?.type === "string"
        ? event.type.trim()
        : "";
  if (summary && rawKind) {
    const zhKind = isZh ? EVENT_KIND_ZH[rawKind] || rawKind : rawKind;
    return `${zhKind} · ${summary}`;
  }
  if (summary) return summary;
  if (rawKind) return isZh ? (EVENT_KIND_ZH[rawKind] || rawKind) : rawKind.replace(/_/g, " ");
  return isZh ? "运行时事件" : "unknown";
}

const RUNTIME_STATUS_ZH = {
  guest: "访客只读",
  ready: "已就绪",
  active: "已就绪",
  registered: "已注册",
  pending: "注册中",
  rebind_retrying: "重绑重试中",
  rebind_registering: "重绑注册中",
  disconnected: "未连接",
};

const DEFAULT_VISIBLE_RECENT_EVENTS = 8;

function readableAgentLabel(state, agentId, isZh, emptyFallback = null) {
  if (!agentId) return emptyFallback ?? (isZh ? "未绑定" : "none");
  if (!isZh) return agentId;
  const name = state.snapshot?.model?.agents?.[agentId]?.name;
  return typeof name === "string" && name.trim() && name.trim() !== agentId ? `${name.trim()} (${agentId})` : agentId;
}

export function WorldDiagnosticsSection(props) {
  const [confirmLogout, setConfirmLogout] = createSignal(false);
  const [logoutBusy, setLogoutBusy] = createSignal(false);
  const [eventFilter, setEventFilter] = createSignal("");
  const [showAllEvents, setShowAllEvents] = createSignal(false);
  let logoutBtnRef, cancelLogoutBtnRef;
  const state = core.state;
  const locale = () => props.locale();
  const isZh = () => core.isLocaleZh(locale());
  const authSurface = () => props.authSurface();
  const hostedRecoveryHint = () => props.hostedRecoveryHint();
  const showRebindNotice = () => props.showRebindNotice();
  const hostedActionMatrixView = () => props.hostedActionMatrixView();
  const tierBadgeClass = (status) => props.tierBadgeClass(status);
  const promptFeedback = () => props.promptFeedback();
  const promptFeedbackDisplay = () => props.promptFeedbackDisplay();
  const chatFeedback = () => props.chatFeedback();
  const chatFeedbackDisplay = () => props.chatFeedbackDisplay();

  const authStatusText = () => {
    const raw = state.auth.available ? state.auth.registrationStatus || "ready" : "missing";
    if (!isZh()) return `auth=${raw}`;
    const map = { registered: "已注册", ready: "已就绪", pending: "注册中", unverified: "待核验", missing: "未登录" };
    return `认证状态：${map[raw] || raw}`;
  };
  const mainTokenCap = () => authSurface().capabilities.main_token_transfer || {};
  const mainTokenCode = () => (mainTokenCap().enabled ? "enabled" : mainTokenCap().code || "unavailable");
  const feedbackStageLabel = (stage) => {
    const raw = stage || "idle";
    return isZh() ? FEEDBACK_STAGE_ZH[raw] || raw : raw;
  };
  const filteredRecentEvents = () => {
    const query = eventFilter().trim().toLowerCase();
    const events = Array.isArray(state.recentEvents) ? state.recentEvents : [];
    if (!query) return events;
    return events.filter((event) => {
      const title = formatRecentEventTitle(event, isZh()).toLowerCase();
      const idStr = String(event?.id ?? event?.event_id ?? "").toLowerCase();
      const tickStr = String(event?.time ?? event?.tick ?? "").toLowerCase();
      let payloadStr = "";
      try {
        payloadStr = JSON.stringify(event?.kind ?? "").toLowerCase();
      } catch {
        payloadStr = "";
      }
      return (
        title.includes(query)
        || idStr.includes(query)
        || tickStr.includes(query)
        || payloadStr.includes(query)
      );
    });
  };
  const visibleRecentEvents = () => {
    const list = filteredRecentEvents();
    return showAllEvents() ? list : list.slice(0, DEFAULT_VISIBLE_RECENT_EVENTS);
  };

  return (
    <>
      <div class="badge-row">
        <Badge class={state.auth.available ? "badge badge--good" : "badge badge--warn"}>{authStatusText()}</Badge>
        <Badge class="badge badge--accent">
          {isZh()
            ? `会话层级：${TIER_TITLE_ZH[authSurface().currentTier] || authSurface().currentTier}`
            : `tier=${authSurface().currentTier}`}
        </Badge>
        <Badge>
          {isZh()
            ? `绑定行动体：${readableAgentLabel(state, state.auth.boundAgentId, true, "未绑定")}`
            : `boundAgent=${readableAgentLabel(state, state.auth.boundAgentId, false, "none")}`}
        </Badge>
        <Badge>
          {isZh()
            ? `运行时：${(state.auth.runtimeStatus && RUNTIME_STATUS_ZH[state.auth.runtimeStatus]) || state.auth.runtimeStatus || "待机"}`
            : `runtime=${state.auth.runtimeStatus || "idle"}`}
        </Badge>
      </div>
      <details class="diagnostic diagnostics-telemetry-disclosure" data-testid="diagnostics-auth-telemetry">
        <summary>
          {isZh()
            ? `底层会话与重绑遥测（玩家 ${state.auth.playerId || "未分配"}${state.auth.sessionEpoch != null ? ` · 纪元 ${state.auth.sessionEpoch}` : ""}）`
            : `Low-level session & rebind telemetry (player ${state.auth.playerId || "unassigned"}${state.auth.sessionEpoch != null ? ` · epoch ${state.auth.sessionEpoch}` : ""})`}
        </summary>
        <div class="badge-row diagnostics-telemetry-disclosure__badges">
          <Badge>{isZh() ? `来源：${authSurface().source || "默认"}` : `source=${authSurface().source || "default"}`}</Badge>
          <Badge>{isZh() ? `部署模式：${authSurface().deploymentHint || "本地"}` : `deploymentHint=${authSurface().deploymentHint || "local"}`}</Badge>
          <Show when={state.auth.publicKey}>
            <Badge>{isZh() ? `公钥：${state.auth.publicKey.slice(0, 10)}…` : `pubkey=${state.auth.publicKey.slice(0, 10)}…`}</Badge>
          </Show>
          <Show when={state.auth.pendingRequestedAgentId}>
            <Badge>
              {isZh()
                ? `请求切换目标：${readableAgentLabel(state, state.auth.pendingRequestedAgentId, true)}`
                : `requestedAgent=${state.auth.pendingRequestedAgentId}`}
            </Badge>
          </Show>
          <Badge>
            {state.auth.pendingForceRebind
              ? tr(locale(), "重绑状态：强制切换中", "rebind=forcing")
              : tr(locale(), "重绑状态：空闲", "rebind=idle")}
          </Badge>
        </div>
      </details>
      <div class="toolbar">
        <Show when={state.auth.available && state.auth.source !== LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE}>
          <Show
            when={confirmLogout()}
            fallback={
              <button
                ref={logoutBtnRef}
                type="button"
                data-auth-action="logout"
                disabled={logoutBusy()}
                onClick={() => {
                  setConfirmLogout(true);
                  queueMicrotask(() => { if (cancelLogoutBtnRef?.isConnected) cancelLogoutBtnRef.focus(); });
                }}
              >
                {tr(locale(), "释放玩家会话", "Release Player Session")}
              </button>
            }
          >
            <button
              type="button"
              data-testid="diagnostics-confirm-logout"
              disabled={logoutBusy()}
              aria-busy={logoutBusy() ? "true" : undefined}
              onClick={() => {
                if (logoutBusy()) return;
                setLogoutBusy(true);
                void Promise.resolve(core.logoutHostedPlayerSession()).finally(() => {
                  setLogoutBusy(false);
                  setConfirmLogout(false);
                });
              }}
            >
              {logoutBusy() ? tr(locale(), "正在释放…", "Releasing…") : tr(locale(), "确认释放会话", "Confirm Release")}
            </button>
            <button
              ref={cancelLogoutBtnRef}
              type="button"
              data-testid="diagnostics-cancel-logout"
              disabled={logoutBusy()}
              onClick={() => {
                setConfirmLogout(false);
                queueMicrotask(() => { if (logoutBtnRef?.isConnected) logoutBtnRef.focus(); });
              }}
            >
              {tr(locale(), "取消", "Cancel")}
            </button>
          </Show>
        </Show>
      </div>
      <Show when={hostedRecoveryHint()}>
        {(hint) => <EmptyState>{hint().detail}</EmptyState>}
      </Show>
      <Show
        when={
          !state.auth.available
          && isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)
        }
      >
        <HostedLoginForm locale={locale()} />
      </Show>
      <Show when={state.auth.recoveryErrorCode || state.auth.recoveryErrorMessage}>
        <div class="badge-row" role="alert" data-testid="diagnostics-recovery-error">
          <Badge class="badge badge--warn">
            {isZh() ? `恢复错误：${state.auth.recoveryErrorCode || "-"}` : `recoveryError=${state.auth.recoveryErrorCode || "-"}`}
          </Badge>
          <Badge>{state.auth.recoveryErrorCode === "control_lost" ? tr(locale(), "Agent 控制权已失效；请重新认证并刷新当前绑定后再试。", "Agent control was lost; re-authenticate and refresh the current binding before retrying.") : (state.auth.recoveryErrorMessage || "-")}</Badge>
        </div>
      </Show>
      <Show when={showRebindNotice()}>
        <div class="badge-row">
          <Badge class="badge badge--accent">{tr(locale(), "会话重绑", "rebind")}</Badge>
          <Badge>{isZh() ? `目标：${readableAgentLabel(state, state.auth.pendingRequestedAgentId, true)}` : `target=${state.auth.pendingRequestedAgentId || "-"}`}</Badge>
          <Badge>{state.auth.pendingForceRebind ? tr(locale(), "模式：强制重绑", "mode=force_rebind") : tr(locale(), "模式：等待重试", "mode=awaiting_retry")}</Badge>
        </div>
        <EmptyState>
          {tr(
            locale(),
            "玩家会话正在切换到请求的行动体；注册成功后，当前动作会继续执行。",
            "Player session is switching to the requested agent and the current action will continue after registration succeeds.",
          )}
        </EmptyState>
      </Show>
      <Show when={state.hostedAdmission?.runtime_probe_error}>
        <div
          class="badge-row"
          role={state.auth.recoveryErrorCode || state.auth.recoveryErrorMessage ? "status" : "alert"}
          data-testid="diagnostics-admission-probe-error"
        >
          <Badge class="badge badge--warn">
            {isZh() ? `探测异常：${state.hostedAdmission.runtime_probe_error}` : `runtimeProbeError=${state.hostedAdmission.runtime_probe_error}`}
          </Badge>
        </div>
      </Show>
      <Show when={state.hostedAdmission}>
        {(admission) => (
          <details
            class="diagnostic diagnostics-telemetry-disclosure"
            data-testid="diagnostics-admission-telemetry"
            open={Boolean(admission()?.runtime_probe_error) ? true : undefined}
          >
            <summary>
              <span>{tr(locale(), "托管席位准入遥测", "Hosted Slot Admission")}</span>
              <Badge class="badge badge--diagnostic">
                {isZh()
                  ? `活跃席位 ${admission().active_player_sessions}/${admission().max_player_sessions}`
                  : `activeSlots=${admission().active_player_sessions}/${admission().max_player_sessions}`}
              </Badge>
            </summary>
            <div class="badge-row diagnostics-telemetry-disclosure__badges">
              <Badge>
                {isZh()
                  ? `有效席位 ${admission().effective_player_sessions == null ? "-" : `${admission().effective_player_sessions}/${admission().max_player_sessions}`}`
                  : `effectiveSlots=${admission().effective_player_sessions == null ? "-" : `${admission().effective_player_sessions}/${admission().max_player_sessions}`}`}
              </Badge>
              <Badge>{isZh() ? `已绑定运行时 ${admission().runtime_bound_player_sessions ?? "-"}` : `runtimeBound=${admission().runtime_bound_player_sessions ?? "-"}`}</Badge>
              <Badge>{isZh() ? `仅运行时 ${admission().runtime_only_player_sessions ?? "-"}` : `runtimeOnly=${admission().runtime_only_player_sessions ?? "-"}`}</Badge>
              <Badge>{isZh() ? `探测状态：${admission().runtime_probe_status || "-"}` : `runtimeProbe=${admission().runtime_probe_status || "-"}`}</Badge>
              <Badge>{isZh() ? `剩余签发额度 ${admission().remaining_issue_budget}` : `issueBudget=${admission().remaining_issue_budget}`}</Badge>
              <Badge>{isZh() ? `租约 TTL ${admission().slot_lease_ttl_ms}ms` : `leaseTTL=${admission().slot_lease_ttl_ms}`}</Badge>
              <Badge>{isZh() ? `累计签发 ${admission().issued_players_total}` : `issued=${admission().issued_players_total}`}</Badge>
              <Badge>{isZh() ? `累计释放 ${admission().released_players_total}` : `released=${admission().released_players_total}`}</Badge>
            </div>
          </details>
        )}
      </Show>
      <div>
        <div class="diagnostics-recent-events__head">
          <div class="panel__title panel__title--spaced">{tr(locale(), "最近事件", "Recent Events")}</div>
          <Badge class="badge badge--diagnostic">
            {tr(locale(), `共 ${state.recentEvents.length} 条`, `${state.recentEvents.length} events`)}
          </Badge>
        </div>
        <Show when={state.recentEvents.length > 3}>
          <div class="field">
            <input
              type="search"
              data-testid="diagnostics-events-filter"
              aria-label={tr(locale(), "筛选最近事件", "Filter recent events")}
              placeholder={tr(locale(), "按事件类型、编号或 Tick 筛选…", "Filter by event kind, id, or tick…")}
              value={eventFilter()}
              onInput={(event) => {
                setEventFilter(event.currentTarget.value);
                setShowAllEvents(false);
              }}
            />
          </div>
        </Show>
        <div class="event-list">
          <Show
            when={state.recentEvents.length > 0}
            fallback={<EmptyState>{tr(locale(), "等待实时事件…", "Waiting for live events…")}</EmptyState>}
          >
            <Show
              when={filteredRecentEvents().length > 0}
              fallback={<EmptyState>{tr(locale(), "没有匹配的事件。", "No matching events.")}</EmptyState>}
            >
              <For each={visibleRecentEvents()}>
                {(event) => (
                  <EventCard
                    class="event-card diagnostics-recent-event-card"
                    title={formatRecentEventTitle(event, isZh())}
                    badge={event.id != null ? `#${Number(event.id || 0)}` : (event.event_id ? String(event.event_id) : "#0")}
                    meta={isZh() ? `世界 Tick ${Number(event.time ?? event.tick ?? 0)}` : `time=${Number(event.time ?? event.tick ?? 0)}`}
                  >
                    <details class="diagnostic recent-event__payload-disclosure" data-testid="recent-event-payload-disclosure">
                      <summary>{tr(locale(), "查看原始事件载荷", "View raw event payload")}</summary>
                      <JsonBlock value={event.kind} />
                    </details>
                  </EventCard>
                )}
              </For>
              <Show when={filteredRecentEvents().length > DEFAULT_VISIBLE_RECENT_EVENTS}>
                <div class="toolbar">
                  <button
                    type="button"
                    class="secondary"
                    data-testid="diagnostics-events-toggle-all"
                    aria-expanded={showAllEvents() ? "true" : "false"}
                    onClick={() => setShowAllEvents((v) => !v)}
                  >
                    {showAllEvents()
                      ? tr(locale(), `收起至前 ${DEFAULT_VISIBLE_RECENT_EVENTS} 条`, `Show latest ${DEFAULT_VISIBLE_RECENT_EVENTS}`)
                      : tr(locale(), `展开全部 (${filteredRecentEvents().length})`, `Show all (${filteredRecentEvents().length})`)}
                  </button>
                </div>
              </Show>
            </Show>
          </Show>
        </div>
      </div>
      <details
        class="diagnostic diagnostics-telemetry-disclosure"
        data-testid="diagnostics-idle-feedback-disclosure"
        open={Boolean(promptFeedback() || chatFeedback()) ? true : undefined}
      >
        <summary>
          <span>{tr(locale(), "指令与提示词通道回执", "Command & Prompt Channel Feedback")}</span>
          <Badge class="badge badge--diagnostic">
            {`${feedbackStageLabel(chatFeedback()?.stage)} · ${feedbackStageLabel(promptFeedback()?.stage)}`}
          </Badge>
        </summary>
        <div class="summary-grid flow-top">
          <MetricCard label={tr(locale(), "提示词反馈", "Prompt Feedback")} value={feedbackStageLabel(promptFeedback()?.stage)}>
            <Show when={promptFeedbackDisplay()}>
              <Badge class={promptFeedbackDisplay().badgeClass}>{promptFeedbackDisplay().label}</Badge>
            </Show>
          </MetricCard>
          <MetricCard label={tr(locale(), "聊天反馈", "Chat Feedback")} value={feedbackStageLabel(chatFeedback()?.stage)}>
            <Show when={chatFeedbackDisplay()}>
              <Badge class={chatFeedbackDisplay().badgeClass}>{chatFeedbackDisplay().label}</Badge>
            </Show>
          </MetricCard>
        </div>
      </details>
      <details class="diagnostic diagnostics-telemetry-disclosure" data-testid="diagnostics-session-ladder-disclosure">
        <summary>
          <span>{tr(locale(), "会话阶梯", "Session Ladder")}</span>
          <Badge class="badge badge--diagnostic">
            {isZh() ? TIER_TITLE_ZH[authSurface().currentTier] || authSurface().currentTier : authSurface().currentTier}
          </Badge>
        </summary>
        <div class="stack flow-top">
          <Show when={!isZh()}>
            <EmptyState>{authSurface().currentTierReason}</EmptyState>
          </Show>
          <div class="event-list diagnostics-ladder-list">
            <For each={authSurface().tiers}>
              {(tier) => (
                <EventCard
                  title={isZh() ? TIER_TITLE_ZH[tier.id] || tier.label : tier.label}
                  badge={isZh() ? TIER_STATUS_ZH[tier.status] || tier.status : tier.status}
                  badgeClass={tierBadgeClass(tier.status)}
                  meta={isZh() ? localizeTierReasonZh(tier.id, tier.reason) : tier.reason}
                />
              )}
            </For>
          </div>
          <div class="badge-row">
            <Badge class={authSurface().capabilities.prompt_control.enabled ? "badge badge--good" : "badge badge--warn"}>
              {isZh()
                ? `提示词控制：${authSurface().capabilities.prompt_control.enabled ? "已启用" : CAPABILITY_CODE_ZH[authSurface().capabilities.prompt_control.code] || authSurface().capabilities.prompt_control.code || "受限"}`
                : `prompt=${authSurface().capabilities.prompt_control.enabled ? "enabled" : authSurface().capabilities.prompt_control.code}`}
            </Badge>
            <Badge class={authSurface().capabilities.agent_chat.enabled ? "badge badge--good" : "badge badge--warn"}>
              {isZh()
                ? `对话通道：${authSurface().capabilities.agent_chat.enabled ? "已启用" : CAPABILITY_CODE_ZH[authSurface().capabilities.agent_chat.code] || authSurface().capabilities.agent_chat.code || "受限"}`
                : `chat=${authSurface().capabilities.agent_chat.enabled ? "enabled" : authSurface().capabilities.agent_chat.code}`}
            </Badge>
            <Badge class={mainTokenCap().enabled ? "badge badge--good" : "badge badge--warn"}>
              {isZh()
                ? `主代币转账：${CAPABILITY_CODE_ZH[mainTokenCode()] || mainTokenCode()}`
                : `mainToken=${mainTokenCode()}`}
            </Badge>
          </div>
          <Show when={authSurface().reconnect}>
            <EmptyState>{localizeAuthReconnectCopy(authSurface().reconnect, locale())}</EmptyState>
          </Show>
        </div>
      </details>
      <Show when={hostedActionMatrixView().length > 0}>
        <details class="diagnostic diagnostics-telemetry-disclosure" data-testid="diagnostics-hosted-matrix-disclosure">
          <summary>
            <span>{tr(locale(), "托管动作矩阵", "Hosted Action Matrix")}</span>
            <Badge class="badge badge--diagnostic">{`${hostedActionMatrixView().length}`}</Badge>
          </summary>
          <div class="stack flow-top">
            <EmptyState>
              {tr(
                locale(),
                "这里是启动器导出的托管公开加入真值面。质检应直接读取这些动作编号，而不是只靠按钮状态推断。",
                "This is the hosted public-join truth surface exported by the launcher. QA should read these action ids directly instead of inferring from button state alone.",
              )}
            </EmptyState>
            <div class="event-list">
              <For each={hostedActionMatrixView()}>
                {(item) => (
                  <EventCard
                    title={item.actionId}
                    badge={item.enabled ? tr(locale(), "已启用", "enabled") : (isZh() ? (CAPABILITY_CODE_ZH[item.code] || localizeAssetPolicyToken(item.code, locale()) || "受阻") : (item.code || "blocked"))}
                    badgeClass={item.enabled ? "badge badge--good" : "badge badge--warn"}
                    meta={isZh() ? `所需权限：${localizeAssetPolicyToken(item.requiredAuth, locale())} · 可用性：${localizeAssetPolicyToken(item.availability, locale())}` : `required_auth=${item.requiredAuth} · availability=${item.availability}`}
                  >
                    <EmptyState>{item.reason || "-"}</EmptyState>
                    <Show when={item.capabilityReason && item.capabilityReason !== item.reason}>
                      <EmptyState>{isZh() ? `观察器判定：${item.capabilityReason}` : `viewer=${item.capabilityReason}`}</EmptyState>
                    </Show>
                  </EventCard>
                )}
              </For>
            </div>
          </div>
        </details>
      </Show>
    </>
  );
}
