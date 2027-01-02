import { tr } from "./viewer_i18n.js";
import { describeFacilityRoleChip } from "./pixel_world_facility_hazards.js";
import { createEffect, createSignal, For, onCleanup, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { handleAgentChatComposerKeyDown } from "./viewer_interaction_panel.jsx";
import { SafeAlternativePanel, hasActiveSafeAlternativeState } from "./safe_alternative_panel.jsx";
import { PreFlightIntentEchoCard } from "./preflight_intent_echo_card.jsx";
import { StandingPolicyDilemmaSurface } from "./standing_policy_dilemma_surface.jsx";
import { CanonicalAgentGoal } from "./canonical_agent_goal.jsx";
import { AgentCallsignEditor, AgentServiceRecordBadges } from "./agent_service_record_badges.jsx";
import { resolveAgentServiceRecordView } from "./agent_service_record_model.js";
import { NextDispatchCliffhangerBar } from "./cliffhanger_relief_surface.jsx";
import { resolveCliffhangerView } from "./cliffhanger_relief_model.js";
import { HarvestUnpackHeader, OutcomeDispatchCard } from "./outcome_dispatch_surface.jsx";
import { SubsurfaceDiscoverySurface } from "./subsurface_discovery_surface.jsx";
import { resolveHarvestUnpackView, resolveOutcomeDispatchView } from "./outcome_dispatch_model.js";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
  pixelWorldReadableModuleLabel,
  pixelWorldSelectedEntityLabel,
} from "./pixel_world_identity.js";
import { BeaconCrisisInspectorCard } from "./beacon_crisis_inspector_card.jsx";
import { PixelWorldSpatialTargetCard, resolveSpatialOverlayModule, resolveSpatialOverlayTarget } from "./pixel_world_spatial_inspection.jsx";
import {
  AgentTacticalLoadoutCard,
  FacilityTacticalCard,
  FocusLocationTacticalCard,
} from "./viewer_command_tactical_cards.jsx";
import { pixelWorldBlockerPresentation } from "./pixel_world_presentation.js";
import { formatWorldAxisDistance } from "./pixel_world_radar_minimap.jsx";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { FirstSessionSmelterFocusCard } from "./first_session_smelter_focus_card.jsx";

function pixelWorldAgentIdentity(agent, fallbackId = "", isLocaleZh = false) {
  return pixelWorldReadableAgentLabel(agent, fallbackId, isLocaleZh) || "Agent";
}

function resolveSnapshotAgentDisplayName(rawId, locale) {
  const id = String(rawId || "").trim();
  if (!id) return "agent";
  const agent = core.state.snapshot?.model?.agents?.[id] || null;
  return pixelWorldReadableAgentLabel(agent, id, core.isLocaleZh(locale)) || id;
}

function resolveSnapshotLocationDisplayName(rawId, locale) {
  const id = String(rawId || "").trim();
  if (!id) return tr(locale, "未知地点", "unknown location");
  const loc = core.state.snapshot?.model?.locations?.[id] || null;
  return pixelWorldReadableLocationLabel(loc, id, core.isLocaleZh(locale)) || id;
}

function formatTickBadgeText(rawTick, locale) {
  const tickNum = Number(rawTick || 0);
  return core.isLocaleZh(locale) ? `世界 Tick ${tickNum}` : `Tick ${tickNum}`;
}

function chatEntryTitle(entry, locale) {
  if (!core.isLocaleZh(locale)) {
    if (entry.source === "error") return `${entry.targetAgentId || entry.agentId || "agent"} reply failed`;
    if (entry.source === "player") return `Player -> ${entry.targetAgentId || entry.agentId || "agent"}`;
    return `${entry.agentId || "agent"} spoke`;
  }
  const targetName = resolveSnapshotAgentDisplayName(entry.targetAgentId || entry.agentId, locale);
  if (entry.source === "error") return `${targetName} 回复失败`;
  if (entry.source === "player") return `玩家 -> ${targetName}`;
  const speakerName = resolveSnapshotAgentDisplayName(entry.agentId || entry.speaker, locale);
  return `${speakerName} 已发言`;
}

function chatEntryCardClass(entry) {
  if (entry.source === "error") return "event-card event-card--chat-error";
  if (entry.source === "player") return "event-card event-card--chat-player";
  return "event-card event-card--chat-agent";
}

function chatEntryMeta(entry, locale) {
  const tickText = formatTickBadgeText(entry.tick, locale);
  if (!core.isLocaleZh(locale)) {
    if (entry.source === "error") {
      const code = entry.code ? ` · Code: ${entry.code}` : "";
      return `${entry.speaker || "runtime"}${code} · ${tickText}`;
    }
    const speaker = entry.speaker || entry.playerId || "unknown speaker";
    const location = resolveSnapshotLocationDisplayName(entry.locationId, locale);
    return `${speaker} · ${location} · ${tickText}`;
  }
  if (entry.source === "error") {
    const code = entry.code ? ` · 状态码：${entry.code}` : "";
    return `${entry.speaker || "runtime"}${code} · ${tickText}`;
  }
  let speaker = entry.speaker || entry.playerId || "未知发言者";
  if (entry.source === "agent" && core.state.snapshot?.model?.agents?.[speaker]) {
    speaker = resolveSnapshotAgentDisplayName(speaker, locale);
  } else if (entry.source === "player") {
    const currentPlayerId = String(core.state.auth?.playerId || "").trim();
    if (speaker && speaker === currentPlayerId) {
      speaker = "当前玩家";
    }
  }
  const location = resolveSnapshotLocationDisplayName(entry.locationId, locale);
  return `${speaker} · ${location} · ${tickText}`;
}

function PixelRawDiagnostics(props) {
  const locale = () => props.locale();
  const [open, setOpen] = createSignal(false);
  const value = () => (typeof props.value === "function" ? props.value() : props.value);
  return (
    <details class="diagnostic" onToggle={(event) => setOpen(event.currentTarget.open)}>
      <summary>{tr(locale(), "原始诊断", "Raw diagnostics")}</summary>
      <Show when={open()}>
        <pre class="json">{JSON.stringify(value(), null, 2)}</pre>
      </Show>
    </details>
  );
}

export function PixelWorldFocusCommandSurface(props) {
  const locale = () => props.locale();
  const [draftRevision, setDraftRevision] = createSignal(0);
  const [selectionRevision, setSelectionRevision] = createSignal(0);
  const [focusPosture, setFocusPosture] = createSignal("balanced");
  const [focusGuardrails, setFocusGuardrails] = createSignal(null);
  const [localSendError, setLocalSendError] = createSignal("");
  const perAgentDrafts = new Map();
  const pendingDraftSendIds = new Map();
  const reconcilePendingDraftSends = () => {
    const fb = core.state.lastChatFeedback;
    if (!fb) return;
    const fbOwner = fb.agentId || fb.targetAgentId || null;
    if (!fbOwner || !pendingDraftSendIds.has(fbOwner)) return;
    const expectedId = pendingDraftSendIds.get(fbOwner);
    if (expectedId !== null && fb.id !== undefined && fb.id !== expectedId) return;
    if (fb.stage === "sent" || fb.stage === "acked") {
      pendingDraftSendIds.delete(fbOwner);
      perAgentDrafts.delete(fbOwner);
      setDraftRevision((n) => n + 1);
    } else if (fb.stage === "error" || fb.stage === "rejected" || fb.stage === "expired") {
      pendingDraftSendIds.delete(fbOwner);
    }
  };
  const unsubRenderHook = core.subscribeRenderHook?.(() => {
    reconcilePendingDraftSends();
    setSelectionRevision((n) => n + 1);
  });
  if (typeof unsubRenderHook === "function") onCleanup(unsubRenderHook);
  const visibleAgents = () => {
    selectionRevision();
    const rawAgents = core.entityCollections?.().agents
      || Object.values(core.state.snapshot?.model?.agents || {});
    return rawAgents
      .filter((candidate) => candidate?.id && core.isAgentVisibleToCurrentSession(candidate.id))
      .sort((a, b) => String(a.id).localeCompare(String(b.id)));
  };
  const activeSelection = () => {
    selectionRevision();
    const propSel = props.selection?.() || props.renderState?.()?.selection || null;
    if (propSel?.kind && propSel?.id) return propSel;
    if (core.state.selectedKind && core.state.selectedId) {
      return { kind: core.state.selectedKind, id: core.state.selectedId };
    }
    return null;
  };
  const agentId = () => {
    const sel = activeSelection();
    if (sel?.kind && sel.kind !== "agent") return null;
    const id = String(sel?.id || core.selectedAgentId() || "").trim();
    return id && core.isAgentVisibleToCurrentSession(id) ? id : null;
  };
  let prevTargetAgent = undefined;
  createEffect(() => {
    const cur = agentId();
    if (prevTargetAgent !== undefined && cur !== prevTargetAgent) {
      setLocalSendError("");
      if (cur && perAgentDrafts.has(cur) && (!core.state.chatDraft?.message || core.state.chatDraft?.agentId !== cur)) {
        core.updateChatDraftIntent({ agentId: cur, message: perAgentDrafts.get(cur) });
        setDraftRevision((n) => n + 1);
      }
    }
    prevTargetAgent = cur;
  });
  const boundControllableAgentId = () => {
    const bound = String(core.state.auth?.boundAgentId || "").trim();
    if (!bound || bound === agentId()) return null;
    return core.isAgentVisibleToCurrentSession?.(bound) ? bound : null;
  };
  const selectedFocusLocation = () => {
    const sel = activeSelection();
    if (sel?.kind !== "location" || !sel.id) return null;
    return core.state.snapshot?.model?.locations?.[sel.id]
      || (props.renderState?.()?.locations || []).find((l) => l.id === sel.id)
      || null;
  };
  const selectedFocusModule = () =>
    resolveSpatialOverlayModule(activeSelection(), props.renderState?.(), props.worldView?.());
  const selectedFocusSpatialTarget = () =>
    resolveSpatialOverlayTarget(activeSelection(), props.renderState?.(), props.worldView?.(), Boolean(props.worldViewStale?.()));
  const isFocusBeaconOrCrisis = () => {
    const k = activeSelection()?.kind;
    return k === "site_beacon" || k === "spatial_crisis";
  };
  const selectFocusTarget = (target) => {
    if (!target?.kind || !target?.id) return;
    if (typeof props.onSelect === "function") {
      props.onSelect(target);
    } else if (typeof core.applySelection === "function") {
      core.applySelection(target);
    } else {
      core.select?.(target);
    }
    setSelectionRevision((n) => n + 1);
  };
  const agentEntity = () => core.state.snapshot?.model?.agents?.[agentId()] || null;
  const agentName = () => pixelWorldAgentIdentity(agentEntity(), agentId(), core.isLocaleZh(locale()));
  const agentSpatialSummary = () => {
    const entity = agentEntity();
    if (!entity) return { locationLabel: tr(locale(), "待定位", "Unlocated"), coordsLabel: "" };
    const locId = String(entity.location_id || "").trim();
    const locationLabel = locId
      ? resolveSnapshotLocationDisplayName(locId, locale())
      : tr(locale(), "自由机动", "Open field");
    const xDist = formatWorldAxisDistance(entity.pos?.x_cm);
    const yDist = formatWorldAxisDistance(entity.pos?.y_cm);
    const coordsLabel = xDist && yDist ? `${xDist}, ${yDist}` : "";
    return { locationLabel, coordsLabel };
  };
  const switchTargetAgent = (targetId) => {
    if (!targetId) return;
    setLocalSendError("");
    selectFocusTarget({ kind: "agent", id: targetId });
  };
  const authSurface = () => core.buildAuthSurfaceModel();
  const chatCapability = () => {
    const base = authSurface().capabilities.agent_chat;
    const curId = agentId();
    const boundId = String(core.state.auth?.boundAgentId || "").trim();
    if (curId && core.state.selectedId && core.state.selectedId !== curId && boundId && curId !== boundId && base.enabled) {
      return {
        enabled: false,
        reason: tr(
          locale(),
          "当前舞台选中的行动体未绑定到你的控制会话。",
          "The stage-selected agent is not bound to your active control session.",
        ),
      };
    }
    return base;
  };
  const binding = () => {
    const curId = agentId();
    if (curId && core.state.selectedId !== curId) {
      return {
        playerId: core.state.snapshot?.model?.agent_player_bindings?.[curId] || null,
        publicKey: core.state.snapshot?.model?.agent_player_public_key_bindings?.[curId] || null,
      };
    }
    return core.selectedAgentBindingInfo();
  };
  const bindingBadgeLabel = () => {
    const boundId = String(binding()?.playerId || "").trim();
    if (!boundId) return null;
    const currentId = String(core.state.auth?.playerId || "").trim();
    return currentId && boundId === currentId
      ? tr(locale(), "已绑定当前玩家", "Bound to you")
      : tr(locale(), "已绑定玩家", "Bound player");
  };
  const chatFeedback = () => {
    selectionRevision();
    const fb = core.snapshotSemanticFeedback(core.state.lastChatFeedback);
    if (!fb) return null;
    const fbOwner = fb.agentId || fb.targetAgentId || null;
    return !fbOwner || fbOwner === agentId() ? fb : null;
  };
  const chatFeedbackDisplay = () => core.describeSemanticFeedback(chatFeedback(), locale());
  const chatControlsEnabled = () => chatCapability().enabled && !core.isAgentChatInFlight();
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const blockerLabel = () => {
    const kind = gameplaySummary()?.blockerKind;
    if (kind) return pixelWorldBlockerPresentation(kind, locale()).label;
    const surfaceBlocker = String(props.renderState()?.commercial_surface?.blocker?.label || "").trim();
    return surfaceBlocker || tr(locale(), "无阻塞", "No blocker");
  };
  const receiptLabel = () =>
    gameplaySummary()?.executionStateLabel
      || gameplaySummary()?.recentFeedback?.stage
      || tr(locale(), "等待回执", "Waiting");
  const chatHistory = () =>
    core.state.chatHistory
      .filter((entry) => entry.agentId === agentId() || entry.targetAgentId === agentId())
      .slice(0, 12);
  const chatDraftMessage = () => {
    draftRevision();
    selectionRevision();
    const curId = agentId();
    const draftOwner = core.state.chatDraft?.agentId;
    if (draftOwner && curId && draftOwner !== curId) {
      return String(perAgentDrafts.get(curId) || "");
    }
    if (curId && perAgentDrafts.has(curId) && !core.state.chatDraft?.message) {
      return String(perAgentDrafts.get(curId) || "");
    }
    return String(core.state.chatDraft?.message || "");
  };
  const updateChatDraft = (nextText) => {
    const curId = agentId();
    if (curId) perAgentDrafts.set(curId, nextText);
    setLocalSendError("");
    core.updateChatDraftIntent({ ...(curId ? { agentId: curId } : {}), message: nextText });
    setDraftRevision((n) => n + 1);
  };
  const canSendChat = () => chatControlsEnabled() && chatDraftMessage().trim().length > 0;
  const submitFocusChat = () => {
    const curId = agentId();
    const message = chatDraftMessage();
    if (!message.trim()) return;
    setLocalSendError("");
    if (curId) {
      perAgentDrafts.set(curId, message);
      core.updateChatDraftIntent({ agentId: curId, message });
    }
    const result = core.sendAgentChat(curId, message);
    if (result && result.ok === false) {
      setLocalSendError(String(result.reason || tr(locale(), "消息发送失败，请稍后重试。", "Message send failed; try again.")));
      return;
    }
    if (curId) {
      const fbId = result?.feedback?.id ?? core.state.lastChatFeedback?.id ?? null;
      pendingDraftSendIds.set(curId, fbId);
      reconcilePendingDraftSends();
    }
    setDraftRevision((n) => n + 1);
  };
  const composerDescribedBy = () => {
    if (!chatCapability().enabled) return "focus-chat-disabled-reason";
    if (localSendError()) return "focus-chat-send-error";
    return undefined;
  };
  const quickChatPrompts = () => [
    {
      label: tr(locale(), "汇报状态与阻塞", "Report status & blockers"),
      text: tr(locale(), "请汇报当前执行进度、所在位置与活跃阻塞原因。", "Report your current progress, location, and active blockers."),
    },
    {
      label: tr(locale(), "优先推进当前目标", "Prioritize current goal"),
      text: tr(locale(), "请优先推进当前主目标，并在关键节点回传执行进展。", "Prioritize advancing the primary objective and report key milestones."),
    },
    {
      label: tr(locale(), "核查资源与补给缺口", "Check supply gaps"),
      text: tr(locale(), "请核查周边资源与微仓补给缺口，给出可执行补救步骤。", "Check local resources and supply bottlenecks and propose actionable next steps."),
    },
  ];
  const focusComposer = () => {
    document.querySelector("#viewer-focus-command-drawer #agent-chat-message")?.focus();
  };
  return (
    <div id="viewer-command-console" class="pixel-world-focus-command-surface stack">
      <Show when={visibleAgents().length > 1 || (!agentId() && visibleAgents().length === 1)}>
        <div
          class="pixel-world-focus-agent-switcher"
          data-testid="focus-command-agent-switcher"
          role="group"
          aria-label={tr(locale(), "切换指挥行动体", "Switch command agent")}
        >
          <span class="pixel-world-focus-agent-switcher__label">
            {tr(locale(), "切换目标", "Switch Target")}
          </span>
          <div class="pixel-world-focus-agent-switcher__pills">
            <For each={visibleAgents()}>
              {(candidate) => {
                const isActive = () => agentId() === candidate.id;
                const label = () => pixelWorldAgentIdentity(candidate, candidate.id, core.isLocaleZh(locale()));
                return (
                  <button
                    type="button"
                    class={`pixel-world-focus-agent-pill${isActive() ? " pixel-world-focus-agent-pill--active" : ""}`}
                    data-focus-agent-pill={candidate.id}
                    aria-pressed={isActive() ? "true" : "false"}
                    onClick={() => switchTargetAgent(candidate.id)}
                  >
                    {label()}
                  </button>
                );
              }}
            </For>
          </div>
        </div>
      </Show>
      <Show
        when={agentId()}
        fallback={
          selectedFocusModule()
            ? (
              <div class="stack" data-testid="focus-command-facility-surface">
                <div class="badge-row sr-only">
                  <span class="badge badge--accent">{tr(locale(), "当前核查目标", "Current Inspect Target")}</span>
                  <span class="badge">{pixelWorldReadableModuleLabel(selectedFocusModule(), selectedFocusModule().id, core.isLocaleZh(locale()))}</span>
                  <span class="badge">{describeFacilityRoleChip(selectedFocusModule(), core.isLocaleZh(locale())).chip}</span>
                </div>
                <FacilityTacticalCard
                  module={selectedFocusModule}
                  locale={locale}
                  renderState={props.renderState}
                  onSelectTarget={selectFocusTarget}
                  onViewMap={props.onCloseDrawer}
                />
                <FirstSessionSmelterFocusCard
                  module={selectedFocusModule}
                  locale={locale}
                  source={props.firstSessionSource}
                  projectedProfile={() => gameplaySummary()?.industrialStarterProfile || null}
                />
              </div>
            )
            : selectedFocusLocation()
              ? (
                <div class="stack" data-testid="focus-command-location-surface">
                  <div class="badge-row sr-only">
                    <span class="badge badge--accent">{tr(locale(), "当前核查目标", "Current Inspect Target")}</span>
                    <span class="badge">{pixelWorldReadableLocationLabel(selectedFocusLocation(), selectedFocusLocation().id, core.isLocaleZh(locale()))}</span>
                    <span class="badge">{selectedFocusLocation().marker_role === "primary_hub" ? tr(locale(), "核心枢纽", "Primary Hub") : tr(locale(), "前哨锚点", "Outpost Hub")}</span>
                  </div>
                  <FocusLocationTacticalCard
                    locationObj={selectedFocusLocation}
                    locale={locale}
                    onSelectTarget={selectFocusTarget}
                    onViewMap={props.onCloseDrawer}
                  />
                </div>
              )
              : isFocusBeaconOrCrisis()
                ? (
                  <div class="stack" data-testid="focus-command-beacon-crisis-surface">
                    <div class="badge-row sr-only">
                      <span class="badge badge--accent">{tr(locale(), "当前核查目标", "Current Inspect Target")}</span>
                      <span class="badge">{pixelWorldSelectedEntityLabel(props.renderState?.() || core.entityCollections?.() || {}, activeSelection(), core.isLocaleZh(locale()))}</span>
                    </div>
                    <BeaconCrisisInspectorCard
                      locale={locale}
                      renderState={props.renderState}
                      selectedKind={() => activeSelection()?.kind}
                      selectedId={() => activeSelection()?.id}
                      onSelectTarget={selectFocusTarget}
                      onDraftPrefilled={(_, posture) => {
                        setDraftRevision((n) => n + 1);
                        if (posture) setFocusPosture(posture);
                      }}
                    />
                  </div>
                )
                : selectedFocusSpatialTarget()
                  ? (
                    <div class="stack" data-testid="focus-command-spatial-target-surface">
                      <PixelWorldSpatialTargetCard
                        target={selectedFocusSpatialTarget}
                        locale={locale}
                        onLocate={props.onLocate}
                        onDrilldown={props.onDrilldown}
                        onEventFeed={props.onEventFeed}
                        onViewMap={props.onCloseDrawer}
                      />
                    </div>
                  )
                  : <div class="empty">{tr(locale(), "先选中一个行动体，才能在电影视图里直接下指令。", "Select an agent to issue direct commands in Cinematic View.")}</div>
        }
      >
        <div class="badge-row focus-command-status-pills">
          <span class="badge badge--accent sr-only">{tr(locale(), "当前交互目标", "Current Target")}</span>
          <Show when={bindingBadgeLabel()}>
            <span class="badge" title={binding()?.playerId ? tr(locale(), `归属账号：${binding().playerId}`, `Owner: ${binding().playerId}`) : undefined}>{bindingBadgeLabel()}</span>
          </Show>
          <span class={chatCapability().enabled ? "badge badge--good" : "badge badge--warn"}>
            {chatCapability().enabled ? tr(locale(), "聊天可用", "Chat Ready") : tr(locale(), "聊天受限", "Chat Limited")}
          </span>
        </div>
        <div class="pixel-world-focus-command-tray pixel-world-focus-command-tray--compact" data-chat-ready={chatControlsEnabled() ? "true" : "false"}>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--target">
            <span>{tr(locale(), "目标", "Target")}</span>
            <strong>{agentName()}</strong>
          </div>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--blocker" data-blocker-present={blockerLabel() !== tr(locale(), "无阻塞", "No blocker") ? "true" : "false"}>
            <span>{tr(locale(), "阻塞", "Blocker")}</span>
            <strong>{blockerLabel()}</strong>
          </div>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--receipt">
            <span>{tr(locale(), "回执", "Receipt")}</span>
            <strong>{receiptLabel()}</strong>
          </div>
          <div class="pixel-world-focus-command-chip pixel-world-focus-command-chip--spatial sr-only" data-testid="focus-command-spatial-chip">
            <span>{tr(locale(), "所在位置", "Location")}</span>
            <strong>{agentSpatialSummary().locationLabel}</strong>
            <Show when={agentSpatialSummary().coordsLabel}>
              <em>{agentSpatialSummary().coordsLabel}</em>
            </Show>
          </div>
        </div>
        <Show when={!chatCapability().enabled}>
          <div id="focus-chat-disabled-reason" class="empty stack stack--compact">
            <span>{chatCapability().reason}</span>
            <Show
              when={boundControllableAgentId()}
              fallback={
                <Show when={typeof props.onCloseDrawer === "function"}>
                  <div>
                    <button
                      type="button"
                      class="route-handoff-btn"
                      data-testid="focus-open-details-unlock"
                      onClick={() => {
                        props.onCloseDrawer?.();
                        focusViewerPanel("viewer-details-panel");
                      }}
                    >
                      {tr(locale(), "前往详情面板解锁控制", "Open details to unlock control")}
                    </button>
                  </div>
                </Show>
              }
            >
              {(boundId) => (
                <div>
                  <button
                    type="button"
                    class="route-handoff-btn"
                    data-testid="focus-switch-bound-agent"
                    onClick={() => switchTargetAgent(boundId())}
                  >
                    {tr(locale(), "切换到受控行动体", "Switch to bound agent")}
                  </button>
                </div>
              )}
            </Show>
          </div>
        </Show>
        <div class="panel panel--nested focus-command-chat-card">
          <div class="panel__header sr-only">
            <div class="panel__eyebrow">{tr(locale(), "指挥面板", "Command Surface")}</div>
            <div class="panel__title">{tr(locale(), "行动体聊天", "Agent Chat")}</div>
          </div>
          <div class="panel__body stack">
            <div class="field">
              <PreFlightIntentEchoCard
                core={core}
                locale={locale()}
                draftText={chatDraftMessage()}
                posture={focusPosture()}
                onPostureChange={(next) => {
                  setFocusPosture(next.posture);
                  setFocusGuardrails(next.guardrails || null);
                  core.updateChatDraftIntent({
                    riskPosture: next.posture,
                    candidateGuardrails: next.guardrails || null,
                  });
                }}
              />
              <StandingPolicyDilemmaSurface
                core={core}
                agentId={agentId()}
                locale={locale()}
                candidateGuardrails={focusGuardrails()}
              />
              <Show when={hasActiveSafeAlternativeState(core)}><SafeAlternativePanel core={core} locale={locale()} /></Show>
              <CanonicalAgentGoal state={core.state} agentId={agentId()} locale={locale()} />
              <Show when={chatControlsEnabled()}>
                <div class="chat-quick-prompts" data-testid="focus-chat-quick-prompts" role="group" aria-label={tr(locale(), "快捷指令模板", "Quick command templates")}>
                  <For each={quickChatPrompts()}>
                    {(preset, index) => (
                      <button
                        type="button"
                        class="chat-quick-prompt-chip"
                        data-testid={`focus-chat-quick-prompt-${index()}`}
                        onClick={() => {
                          updateChatDraft(preset.text);
                          focusComposer();
                        }}
                      >
                        {preset.label}
                      </button>
                    )}
                  </For>
                </div>
              </Show>
              <label for="agent-chat-message" class="sr-only">{tr(locale(), "消息", "Message")}</label>
              <textarea
                id="agent-chat-message"
                rows="2"
                placeholder={tr(locale(), "给当前选中的行动体发一条消息", "Send a message to the selected agent")}
                disabled={!chatControlsEnabled()}
                value={chatDraftMessage()}
                aria-invalid={localSendError() ? "true" : undefined}
                aria-describedby={composerDescribedBy()}
                aria-keyshortcuts="Control+Enter Meta+Enter"
                onInput={(event) => updateChatDraft(event.currentTarget.value)}
                onKeyDown={(event) => handleAgentChatComposerKeyDown(event, {
                  enabled: canSendChat(),
                  onSubmit: submitFocusChat,
                })}
              />
            </div>
            <Show when={localSendError()}>
              <div id="focus-chat-send-error" role="alert" class="feedback-detail">
                {localSendError()}
              </div>
            </Show>
            <div class="toolbar chat-submit-toolbar">
              <button
                type="button"
                data-chat-send="1"
                disabled={!canSendChat()}
                aria-describedby={!chatCapability().enabled ? "focus-chat-disabled-reason" : undefined}
                onClick={submitFocusChat}
              >
                {tr(locale(), "发送聊天", "Send Chat")}
              </button>
              <Show when={chatControlsEnabled() && chatDraftMessage().trim().length > 0}>
                <button
                  type="button"
                  class="chat-clear-draft-btn"
                  data-testid="focus-chat-clear-draft"
                  onClick={() => {
                    updateChatDraft("");
                    focusComposer();
                  }}
                >
                  {tr(locale(), "清空草稿", "Clear draft")}
                </button>
              </Show>
              <span class="chat-shortcut-hint" data-chat-shortcut-hint="true">
                {tr(locale(), "Ctrl / ⌘ + Enter 快速发送", "Ctrl / ⌘ + Enter to send")}
              </span>
            </div>
            <Show
              when={chatFeedback()}
              fallback={<div class="empty pixel-world-focus-chat-feedback-empty sr-only">{tr(locale(), "还没有聊天反馈。", "No chat feedback yet.")}</div>}
            >
              {(feedback) => (
                <div
                  class="feedback-card"
                  data-testid="focus-chat-feedback-card"
                  role={!localSendError() && ["rejected", "error", "blocked", "failed", "expired"].includes(String(feedback()?.stage || "").toLowerCase()) ? "alert" : "status"}
                >
                  <div class="badge-row">
                    <span class={chatFeedbackDisplay().badgeClass}>{chatFeedbackDisplay().label}</span>
                    <Show when={chatFeedbackDisplay().code}>
                      <span class="badge">{tr(locale(), `状态码：${chatFeedbackDisplay().code}`, `Code: ${chatFeedbackDisplay().code}`)}</span>
                    </Show>
                  </div>
                  <div class="feedback-summary">{chatFeedbackDisplay().summary}</div>
                  <Show when={chatFeedbackDisplay().detail}>
                    <div class="feedback-detail">{chatFeedbackDisplay().detail}</div>
                  </Show>
                  <PixelRawDiagnostics locale={locale} value={feedback} />
                </div>
              )}
            </Show>
            <Show when={chatHistory().length > 0} fallback={<div class="sr-only">{tr(locale(), "这个行动体还没有聊天历史。", "No chat history for this agent yet.")}</div>}>
              <div>
                <div class="panel__title panel__title--spaced">{tr(locale(), "消息流", "Message Flow")}</div>
                <div class="event-list">
                  <For each={chatHistory()}>
                    {(entry) => (
                      <div class={chatEntryCardClass(entry)}>
                        <div class="event-card__title">
                          <span>{chatEntryTitle(entry, locale())}</span>
                        </div>
                        <div class="event-card__meta">{chatEntryMeta(entry, locale())}</div>
                        <div class="feedback-summary">{entry.message || tr(locale(), "没有消息正文。", "No message body.")}</div>
                        <PixelRawDiagnostics locale={locale} value={entry} />
                      </div>
                    )}
                  </For>
                </div>
              </div>
            </Show>
          </div>
        </div>
        <AgentTacticalLoadoutCard
          agentId={agentId}
          locale={locale}
          onSelectTarget={selectFocusTarget}
          onViewMap={props.onCloseDrawer}
        />
        <Show when={(() => {
          const rec = resolveAgentServiceRecordView(core.state.snapshot?.player_gameplay, locale());
          return rec && (!rec.agentId || rec.agentId === agentId()) ? rec : null;
        })()}>
          {(rec) => {
            const callsign = () => core.state.snapshot?.player_gameplay?.agent_service_record?.visible_custom_callsign || "";
            return (
              <div class="stack stack--compact">
                <AgentServiceRecordBadges view={rec()} locale={locale()} showSignature={true} />
                <details class="diagnostic focus-callsign-disclosure" data-testid="focus-callsign-disclosure">
                  <summary>
                    {callsign()
                      ? tr(locale(), `呼号设置 · 当前「${callsign()}」`, `Callsign settings · ${callsign()}`)
                      : tr(locale(), "呼号设置", "Callsign settings")}
                  </summary>
                  <AgentCallsignEditor
                    core={core}
                    agentId={agentId()}
                    currentCallsign={callsign()}
                    locale={locale()}
                  />
                </details>
              </div>
            );
          }}
        </Show>
        <NextDispatchCliffhangerBar view={resolveCliffhangerView(core.state.snapshot?.player_gameplay, locale())} locale={locale()} />
        <SubsurfaceDiscoverySurface
          core={core}
          agentId={agentId()}
          locale={locale()}
          onLocateSite={(siteId) => selectFocusTarget({ kind: "location", id: siteId })}
        />
        <Show when={(() => {
          const gp = core.state.snapshot?.player_gameplay;
          const hv = resolveHarvestUnpackView(gp, locale());
          const dv = resolveOutcomeDispatchView(gp, locale());
          return hv || dv ? { hv, dv, sr: resolveAgentServiceRecordView(gp, locale()) } : null;
        })()}>
          {(flywheel) => (
            <div class="pixel-world-focus-flywheel-cards" data-testid="focus-command-flywheel-cards">
              <HarvestUnpackHeader view={flywheel().hv} locale={locale()} />
              <OutcomeDispatchCard view={flywheel().dv} serviceRecord={flywheel().sr} locale={locale()} />
            </div>
          )}
        </Show>
        <Show when={!hasActiveSafeAlternativeState(core)}>
          <SafeAlternativePanel core={core} locale={locale()} />
        </Show>
      </Show>
    </div>
  );
}
