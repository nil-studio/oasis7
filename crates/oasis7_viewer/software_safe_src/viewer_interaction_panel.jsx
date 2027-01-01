import { tr } from "./viewer_i18n.js";
import { localizeAuthSurfaceReason } from "./viewer_auth_notice_i18n.js";
import { For, Show, createEffect, createSignal } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { AgentChatDeferredDossier, AgentChatOwnerControls } from "./agent_chat_owner_controls.jsx";
import { AgentContextLite } from "./agent_context_lite.jsx";
import { AgentTacticalLoadoutCard, StationTopologyLinks, dispatchStagePanToTarget } from "./viewer_command_tactical_cards.jsx";
import { formatBilingualResourceToken } from "./pixel_world_bilingual_labels.js";
import { focusViewerPanel } from "./viewer_navigation.jsx";
import { buildAgentContextDisplayModel } from "./viewer_agent_context_display_model.js";
import { InteractionAdvancedPanels, localizeAssetPolicyToken } from "./viewer_interaction_advanced_panels.jsx";
import {
  pixelWorldReadableAgentLabel,
  pixelWorldReadableLocationLabel,
} from "./pixel_world_identity.js";
import { formatWorldAxisDistance } from "./pixel_world_radar_minimap.jsx";
import { formatLocalizedTargetResources } from "./viewer_targets_panel.jsx";
import {
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionButtonDisabled,
  gameplayActionDisplayLabel,
} from "./viewer_gameplay_action_helpers.js";
import {
  shouldShowStarterOcRequiredGate,
  starterOcAction,
} from "./viewer_starter_oc_controller.js";

function uiLocale() {
  return core.state.uiLocale;
}


function normalizedId(value) {
  return String(value || "").trim();
}

function localizedAuthSourceLabel(source, locale) {
  const key = String(source || "").trim();
  if (key === "local_test_api_ephemeral" || key === "local_dev_bootstrap") {
    return tr(locale, "本地测试会话", "Local Test Session");
  }
  if (key === "hosted_account_cookie") {
    return tr(locale, "托管账号会话", "Hosted Account");
  }
  if (key === "visual_fixture_projection") {
    return tr(locale, "视觉演示会话", "Visual Fixture Session");
  }
  if (key === "guest_only") {
    return tr(locale, "访客只读会话", "Guest Session");
  }
  return tr(locale, "已认证会话", "Authenticated Session");
}

function formatLocationCoords(pos) {
  if (!pos || typeof pos !== "object") return "";
  const xDist = formatWorldAxisDistance(pos.x_cm ?? pos.xCm);
  const yDist = formatWorldAxisDistance(pos.y_cm ?? pos.yCm);
  return xDist && yDist ? `${xDist}, ${yDist}` : "";
}

function buildLocationTacticalModel(locationObj, locale) {
  if (!locationObj) return null;
  const isZh = core.isLocaleZh(locale);
  const rawDepots = core.state.snapshot?.player_gameplay?.micro_depot_facilities || [];
  const depot = rawDepots.find((d) => (d.location_id || d.locationId) === locationObj.id) || null;
  const coords = formatLocationCoords(locationObj.pos) || tr(locale, "待发布", "Pending");
  const rawRadiusCm = locationObj.profile?.radius_cm ?? depot?.service_radius_cm ?? depot?.serviceRadiusCm;
  const radius = core.formatPhysicalDistanceCm?.(rawRadiusCm, locale) || formatWorldAxisDistance(rawRadiusCm) || "-";
  const resources = formatLocalizedTargetResources(
    locationObj.resources,
    locale,
    (res) => {
      const entries = res && typeof res === "object" ? Object.entries(res).filter(([, v]) => Number(v) > 0) : [];
      if (!entries.length) return "Empty stockpile";
      return entries.map(([k, v]) => formatBilingualResourceToken(k, v, false, false)).join(" · ");
    },
  );
  const rawAgents = core.entityCollections?.().agents || Object.values(core.state.snapshot?.model?.agents || {});
  const stationedAgents = rawAgents
    .filter((a) => a?.id && a.location_id === locationObj.id && core.isAgentVisibleToCurrentSession(a.id))
    .map((a) => ({
      id: a.id,
      label: pixelWorldReadableAgentLabel(a, a.id, isZh),
    }));
  let depotSummary = tr(locale, "未部署区域微仓", "No micro-depot deployed");
  let depotPct = null;
  let depotDegraded = false;
  if (depot) {
    const rem = Number(depot.throughput_remaining_units ?? depot.throughputRemainingUnits);
    const lim = Number(depot.throughput_limit_units_per_epoch ?? depot.throughputLimitUnitsPerEpoch);
    const unpaid = (depot.upkeep_paid ?? depot.upkeepPaid) === false;
    depotPct = Number.isFinite(rem) && Number.isFinite(lim) && lim > 0
      ? Math.max(0, Math.min(100, Math.round((rem / lim) * 100)))
      : null;
    depotDegraded = String(depot.status || "").toLowerCase() === "degraded" || unpaid || (depotPct !== null && depotPct < 30);
    depotSummary = isZh
      ? `${depotDegraded ? "降级受限" : "运行中"} · 周期吞吐 ${Number.isFinite(rem) ? rem : "-"}/${Number.isFinite(lim) ? lim : "-"}${depotPct !== null ? ` (${depotPct}%)` : ""}${unpaid ? " · 维护费未付" : ""}`
      : `${depotDegraded ? "Degraded" : "Active"} · ${Number.isFinite(rem) ? rem : "-"}/${Number.isFinite(lim) ? lim : "-"}${depotPct !== null ? ` (${depotPct}%)` : ""}${unpaid ? " · unpaid" : ""}`;
  }
  const landmarks = [];
  if (locationObj.active_smelter_hearth) landmarks.push(tr(locale, "⌂ 热态精炼炉口", "⌂ Active Hearth"));
  if (locationObj.slag_subgrade_backfilled) landmarks.push(tr(locale, "▦ 炉渣回填路基", "▦ Slag Subgrade"));
  if (locationObj.meteor_crater_rimmed) landmarks.push(tr(locale, "△ 陨坑加固环壁", "△ Crater Rim"));
  if (locationObj.subsurface_pocket_revealed) landmarks.push(tr(locale, "⬡ 地下富集矿穴", "⬡ Subsurface Pocket"));
  const landmarkSummary = landmarks.length
    ? landmarks.join(" · ")
    : tr(locale, "标准工业锚点", "Standard industrial anchor");
  return {
    coords,
    radius,
    resources,
    stationedAgents,
    depotSummary,
    depotPct,
    depotDegraded,
    landmarkSummary,
  };
}

function localizedInteractionChatTitle(entry, locale, fallbackFn) {
  if (!core.isLocaleZh(locale)) return fallbackFn(entry, locale);
  const resolveAgent = (rawId) => {
    const id = normalizedId(rawId);
    if (!id) return "行动体";
    const entity = core.state.snapshot?.model?.agents?.[id] || null;
    return pixelWorldReadableAgentLabel(entity, id, true) || id;
  };
  const target = resolveAgent(entry.targetAgentId || entry.agentId);
  if (entry.source === "error") return `${target} 回复失败`;
  if (entry.source === "player") return `玩家 -> ${target}`;
  return `${resolveAgent(entry.agentId || entry.targetAgentId)} 回应`;
}

function localizedInteractionChatMeta(entry, locale, fallbackFn) {
  if (!core.isLocaleZh(locale)) return fallbackFn(entry, locale);
  const tickNum = Number(entry.tick || 0);
  if (entry.source === "error") {
    const code = entry.code ? ` · code=${entry.code}` : "";
    return `${entry.speaker || "runtime"}${code} · 世界 Tick ${tickNum}`;
  }
  let speaker = entry.speaker || entry.playerId || "未知发言者";
  if (entry.source === "agent" && core.state.snapshot?.model?.agents?.[speaker]) {
    speaker = pixelWorldReadableAgentLabel(core.state.snapshot.model.agents[speaker], speaker, true);
  } else if (entry.source === "player" && speaker === normalizedId(core.state.auth?.playerId)) {
    speaker = "当前玩家";
  }
  const locId = normalizedId(entry.locationId);
  const locEntity = locId ? core.state.snapshot?.model?.locations?.[locId] : null;
  const locLabel = locId ? pixelWorldReadableLocationLabel(locEntity, locId, true) : "未知地点";
  return `${speaker} · ${locLabel} · 世界 Tick ${tickNum}`;
}

export function handleAgentChatComposerKeyDown(event, { enabled, onSubmit }) {
  if (
    event.key !== "Enter"
    || (!event.ctrlKey && !event.metaKey)
    || event.isComposing
    || event.keyCode === 229
    || !enabled
  ) {
    return;
  }
  event.preventDefault();
  onSubmit();
}

export function InteractionPanel(props) {
  const {
    observeViewerStateRevision,
    describeAgentSessionStatus,
    readAgentContextFixtureMetadata,
    readAgentContextFixtureGameplay,
    viewerVisualFixtureNameFromQuery,
    viewerTestApiEnabled,
    renderGameplayAction,
    EmptyEntityRecoveryCard,
    PanelSection,
    FeedbackCard,
    EventCard,
    DiagnosticDetails,
    chatEntryCardClass,
    chatEntryTitle,
    chatEntryMeta,
    chatEntryMessage,
  } = props;
  const revision = () => observeViewerStateRevision();
  const locale = () => uiLocale();
  const selectedAgentId = () => {
    revision();
    return core.selectedAgentId();
  };
  const agentId = () => {
    const id = normalizedId(selectedAgentId());
    if (!id || !core.isAgentVisibleToCurrentSession(id)) {
      return null;
    }
    return id;
  };
  const selectedTarget = () => {
    revision();
    return core.state.selectedKind && core.state.selectedId
      ? { kind: core.state.selectedKind, id: core.state.selectedId }
      : null;
  };
  const selectedTargetLabel = () => core.state.selectedObject?.name || core.state.selectedObject?.label || core.state.selectedId;
  const locationTacticalModel = () => {
    revision();
    if (selectedTarget()?.kind !== "location") return null;
    const locObj = core.state.snapshot?.model?.locations?.[selectedTarget().id] || core.state.selectedObject;
    return buildLocationTacticalModel(locObj, locale());
  };
  const gameplaySummary = () => {
    revision();
    return core.buildGameplaySummary(locale());
  };
  const authSurface = () => {
    revision();
    return core.buildAuthSurfaceModel();
  };
  const promptCapability = () => authSurface().capabilities.prompt_control;
  const chatCapability = () => authSurface().capabilities.agent_chat;
  const mainTokenTransferCapability = () => authSurface().capabilities.main_token_transfer;
  const mainTokenTransferPolicy = () => core.hostedActionPolicy("main_token_transfer");
  const binding = () => {
    revision();
    return core.selectedAgentBindingInfo();
  };
  const selectedAgentLabel = () => {
    const selected = core.state.snapshot?.model?.agents?.[agentId()];
    return selected?.name || selected?.label || agentId();
  };
  const selectedAgentIntent = () => core.state.snapshot?.player_gameplay?.primary_intent;
  const selectedAgentIntentConnectionStatus = () => {
    const status = core.state.connectionStatus;
    if (status === "error" && String(core.state.lastError || "").startsWith("pixel_world_host:")) {
      return "connected";
    }
    return status;
  };
  const selectedAgentFreshness = () => {
    revision();
    const selected = core.state.snapshot?.model?.agents?.[agentId()];
    const intent = selectedAgentIntent();
    const intentMatches = normalizedId(intent?.agent_id) === normalizedId(agentId())
      && (!intent?.target_agent_id || normalizedId(intent.target_agent_id) === normalizedId(agentId()));
    return selected?.freshness || (intentMatches ? intent?.freshness : null) || null;
  };
  const selectedAgentContextFixtureMetadata = () => readAgentContextFixtureMetadata(core.state.snapshot, viewerVisualFixtureNameFromQuery(), viewerTestApiEnabled());
  const selectedAgentContextFixtureGameplay = () => readAgentContextFixtureGameplay(core.state.snapshot, agentId(), selectedAgentContextFixtureMetadata());
  const selectedAgentContextModel = () => buildAgentContextDisplayModel({
    snapshot: core.state.snapshot,
    selected: { kind: core.state.selectedKind, id: core.state.selectedId },
    agent: agentId() ? core.state.snapshot?.model?.agents?.[agentId()] : null,
    agentVisible: Boolean(agentId()),
    gameplay: selectedAgentContextFixtureGameplay(),
    intent: selectedAgentIntent(),
    freshness: selectedAgentFreshness(),
    connectionStatus: selectedAgentIntentConnectionStatus(),
    feedback: selectedAgentFeedback(),
    receipt: null,
    locale: locale(),
  });
  const selectedAgentStatus = () => describeAgentSessionStatus(agentId(), locale());
  const canControlSelectedAgent = () => selectedAgentStatus().isCurrentSessionAgent;
  const selectedAgentControlReason = () => selectedAgentStatus().detail;
  const matchesSelectedAgentFeedback = (feedback) => {
    if (!feedback) return false;
    const fbAgent = normalizedId(feedback.agentId || feedback.targetAgentId || feedback.agent_id);
    if (!fbAgent) return true;
    const curAgent = normalizedId(agentId());
    return Boolean(curAgent) && fbAgent === curAgent;
  };
  const rawPromptFeedback = () => {
    revision();
    return core.snapshotSemanticFeedback(core.state.lastPromptFeedback);
  };
  const rawChatFeedback = () => {
    revision();
    return core.snapshotSemanticFeedback(core.state.lastChatFeedback);
  };
  const promptFeedback = () => {
    const fb = rawPromptFeedback();
    return matchesSelectedAgentFeedback(fb) ? fb : null;
  };
  const chatFeedback = () => {
    const fb = rawChatFeedback();
    return matchesSelectedAgentFeedback(fb) ? fb : null;
  };
  const promptFeedbackDisplay = () => core.describeSemanticFeedback(promptFeedback(), locale());
  const chatFeedbackDisplay = () => core.describeSemanticFeedback(chatFeedback(), locale());
  const selectedAgentFeedback = () => {
    const selectedId = normalizedId(agentId());
    if (!selectedId) {
      return null;
    }
    return [rawChatFeedback(), rawPromptFeedback()]
      .find((feedback) => normalizedId(feedback?.agentId || feedback?.targetAgentId || feedback?.agent_id) === selectedId) || null;
  };
  const promptVersionState = () => core.describePromptVersionState(promptFeedback(), locale());
  const chatHistory = () => {
    revision();
    return core.state.chatHistory
      .filter((entry) => entry.agentId === agentId() || entry.targetAgentId === agentId())
      .slice(0, 12);
  };
  const promptControlsEnabled = () => promptCapability().enabled && canControlSelectedAgent();
  const isChatInFlight = () => {
    revision();
    return Boolean(core.isAgentChatInFlight());
  };
  const chatControlsEnabled = () => {
    revision();
    return chatCapability().enabled && canControlSelectedAgent() && !isChatInFlight();
  };
  const commandStarterOcAction = () => starterOcAction(gameplaySummary());
  const starterOcGateOpen = () => shouldShowStarterOcRequiredGate(gameplaySummary());
  const promptOverridesVisible = () => {
    revision();
    return !!core.state.promptOverridesVisible;
  };
  const assetLaneStatusText = () =>
    mainTokenTransferCapability().enabled
      ? tr(locale(), "仅预览", "Preview only")
      : localizeAssetPolicyToken(mainTokenTransferCapability().code || "blocked", locale());
  const assetLaneDetail = () =>
    mainTokenTransferCapability().enabled
      ? tr(
          locale(),
          "契约表明该通道支持强认证主代币转账能力，但观察器不会在此直接开放转账表单。",
          "Contract marks main-token transfer as strong-auth capable on this lane, while the Viewer exposes no transfer form here.",
        )
      : mainTokenTransferCapability().reason;
  const promptSettingsSummary = () =>
    promptOverridesVisible()
      ? tr(
          locale(),
          "提示词覆盖已展开，可预览、应用或回滚版本。",
          "Prompt Overrides are expanded for preview, apply, and rollback.",
        )
      : tr(
          locale(),
          "按需展开可预览、应用或回滚提示词版本。",
          "Expand on demand to preview, apply, or roll back prompt versions.",
        );
  const promptSettingsButtonLabel = () =>
    promptOverridesVisible()
      ? tr(locale(), "收起提示词覆盖", "Hide Prompt Overrides")
      : tr(locale(), "显示提示词覆盖", "Show Prompt Overrides");
  const commandBoundaryCopy = () =>
    canControlSelectedAgent()
      ? localizeAuthSurfaceReason(chatCapability().reason, locale(), chatCapability().code)
      : selectedAgentControlReason();
  const promptControlDisabledReason = () => {
    if (!canControlSelectedAgent()) return selectedAgentControlReason();
    const { code, reason } = promptCapability();
    return localizeAuthSurfaceReason(reason, locale(), code);
  };
  const promptRecoveryRequired = () => {
    const feedback = promptFeedback();
    return feedback?.kind === "prompt" && feedback?.stage === "blocked"
      && (feedback?.response?.value_visibility === "hidden" || !!String(feedback?.response?.next_step || "").trim());
  };
  const [draftRevision, setDraftRevision] = createSignal(0);
  const [localSendError, setLocalSendError] = createSignal("");
  let previousAgentId;
  createEffect(() => {
    const currentAgentId = normalizedId(agentId());
    if (previousAgentId !== undefined && currentAgentId !== previousAgentId) {
      setLocalSendError("");
    }
    previousAgentId = currentAgentId;
  });
  const chatDraftMessage = () => {
    revision();
    draftRevision();
    return String(core.state.chatDraft.message || "");
  };
  const canSendChat = () => chatControlsEnabled() && chatDraftMessage().trim().length > 0;
  const updateChatDraft = (nextText) => {
    if (localSendError()) setLocalSendError("");
    core.updateChatDraftIntent({ message: nextText });
    setDraftRevision((n) => n + 1);
  };
  const submitInteractionChat = () => {
    const text = chatDraftMessage();
    if (!text.trim()) {
      setLocalSendError(tr(locale(), "请先输入聊天指令后再发送。", "Enter a chat command before sending."));
      return;
    }
    setLocalSendError("");
    const res = core.sendAgentChat(agentId(), core.state.chatDraft.message);
    if (res && res.ok === false && res.reason) {
      setLocalSendError(String(res.reason));
    }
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
  return (
    <Show
      when={agentId()}
      fallback={
        selectedTarget()?.kind === "location"
          ? (
            <div class="stack command-surface command-surface--non-agent" data-command-target-kind="location">
              <div class="badge-row command-surface__target-row" data-command-continuity="target">
                <span class="sr-only">{selectedTargetLabel()}</span>
                <Badge class="badge badge--accent">
                  {(core.state.snapshot?.model?.locations?.[selectedTarget()?.id]?.marker_role === "primary_hub")
                    ? tr(locale(), "核心枢纽站点", "Primary Hub")
                    : tr(locale(), "前哨工业锚点", "Outpost Anchor")}
                </Badge>
                <Show when={locationTacticalModel()?.depotPct !== null && locationTacticalModel()?.depotPct !== undefined}>
                  <Badge class={locationTacticalModel()?.depotDegraded ? "badge badge--warn" : "badge badge--good"}>
                    {locationTacticalModel()?.depotDegraded
                      ? tr(locale(), `⚠ 微仓限流 ${locationTacticalModel().depotPct}%`, `! Depot ${locationTacticalModel().depotPct}%`)
                      : tr(locale(), `● 微仓在线 ${locationTacticalModel().depotPct}%`, `● Depot ${locationTacticalModel().depotPct}%`)}
                  </Badge>
                </Show>
              </div>
              <Show when={locationTacticalModel()}>
                {(locInfo) => (
                  <section
                    class="command-location-tactical-card"
                    data-testid="command-location-tactical-card"
                    aria-label={tr(locale(), "地点战术态势摘要", "Location tactical overview")}
                  >
                    <div class="command-location-tactical-card__header">
                      <span class="command-location-tactical-card__eyebrow">
                        {tr(locale(), "站点战术态势", "Station Telemetry")}
                      </span>
                      <div class="command-tactical-card__header-actions">
                        <span class="target-card__coords-pill">{locInfo().coords}</span>
                        <button
                          type="button"
                          class="route-handoff-btn command-tactical-card__pan-btn"
                          data-testid="command-location-pan-stage"
                          onClick={() => selectedTarget()?.id && dispatchStagePanToTarget({ kind: "location", id: selectedTarget().id })}
                        >
                          {tr(locale(), "⊕ 视野居中", "⊕ Center")}
                        </button>
                        <button
                          type="button"
                          class="route-handoff-btn command-tactical-card__map-btn"
                          data-testid="command-location-view-map"
                          onClick={() => focusViewerPanel("viewer-stage-panel")}
                        >
                          {tr(locale(), "查看地图", "View Map")}
                        </button>
                      </div>
                    </div>
                    <div class="command-location-tactical-card__grid">
                      <div class="command-location-tactical-card__cell">
                        <span class="metric__label">{tr(locale(), "覆盖半径", "Service Radius")}</span>
                        <strong>{locInfo().radius}</strong>
                        <em>{locInfo().landmarkSummary}</em>
                      </div>
                      <div class={`command-location-tactical-card__cell${locInfo().depotDegraded ? " command-location-tactical-card__cell--warn" : ""}`}>
                        <span class="metric__label">{tr(locale(), "区域微仓负载", "Micro-Depot Load")}</span>
                        <strong>{locInfo().depotSummary}</strong>
                        <Show when={locInfo().depotPct !== null}>
                          <div class="command-location-tactical-card__bar" aria-hidden="true">
                            <div
                              class={`command-location-tactical-card__bar-fill${locInfo().depotDegraded ? " command-location-tactical-card__bar-fill--warn" : ""}`}
                              style={{ width: `${locInfo().depotPct}%` }}
                            />
                          </div>
                        </Show>
                      </div>
                      <div class="command-location-tactical-card__cell command-location-tactical-card__cell--wide">
                        <span class="metric__label">{tr(locale(), "站点资源储备", "Local Stockpile")}</span>
                        <strong>{locInfo().resources}</strong>
                      </div>
                    </div>
                    <StationTopologyLinks
                      locationObj={() => core.state.snapshot?.model?.locations?.[selectedTarget()?.id] || core.state.selectedObject}
                      locale={locale}
                    />
                    <Show when={locInfo().stationedAgents.length > 0}>
                      <div class="command-location-tactical-card__agents">
                        <span class="metric__label">
                          {tr(locale(), `驻留行动体 (${locInfo().stationedAgents.length})`, `Stationed Agents (${locInfo().stationedAgents.length})`)}
                        </span>
                        <div class="command-location-tactical-card__agent-btns">
                          <For each={locInfo().stationedAgents}>
                            {(stationed) => (
                              <button
                                type="button"
                                class="route-handoff-btn route-handoff-btn--primary"
                                data-testid={`command-location-jump-agent-${stationed.id}`}
                                onClick={() => core.applySelection({ kind: "agent", id: stationed.id })}
                              >
                                {tr(locale(), `指挥 ${stationed.label} →`, `Command ${stationed.label} →`)}
                              </button>
                            )}
                          </For>
                        </div>
                      </div>
                    </Show>
                  </section>
                )}
              </Show>
              <AgentContextLite model={selectedAgentContextModel()} locale={locale()} fixtureMetadata={selectedAgentContextFixtureMetadata()} />
            </div>
          )
          : (
            <Show
              when={selectedAgentId()}
              fallback={
                <Show
                  when={gameplaySummary()?.blockerKind === "runtime_snapshot_empty_entities"}
                  fallback={<EmptyState>{tr(locale(), "先选中一个行动体，才能解锁提示词和聊天控制。", "Select an agent to unlock prompt/chat controls.")}</EmptyState>}
                >
                  <EmptyEntityRecoveryCard locale={locale()} gameplay={gameplaySummary} />
                </Show>
              }
            >
              <div class="stack" data-testid="interaction-unbound-guidance">
                <EmptyState>
                  {gameplaySummary()?.participantEntry?.active
                    ? gameplaySummary().participantEntry.summary
                    : tr(
                      locale(),
                      "当前账号还没有可操作的 Agent。请先认领你的第一个 Agent，或等待绑定同步完成。",
                      "This account has no controllable Agent yet. Claim your first Agent, or wait for binding sync to complete.",
                    )}
                </EmptyState>
                <Show when={(() => {
                  const fb = gameplaySummary()?.recentFeedback;
                  const stage = String(fb?.stage || "").trim().toLowerCase();
                  const action = String(fb?.action || "").replace(/^gameplay_action:/, "").trim();
                  return fb && action && action !== "request_snapshot" && ["rejected", "expired", "error", "pending", "received", "unknown"].includes(stage) ? fb : null;
                })()}>
                  {(fb) => (
                    <div class="feedback-detail" data-testid="interaction-gameplay-receipt-feedback" data-receipt-code={fb().code || ""}>
                      {[
                        fb().action ? `${tr(locale(), "动作", "action")}: ${fb().action}` : null,
                        fb().code ? tr(locale(), `状态码：${fb().code}`, `Code: ${fb().code}`) : null,
                        fb().reason || fb().effect || null,
                      ].filter(Boolean).join(" · ")}
                    </div>
                  )}
                </Show>
              </div>
            </Show>
          )
      }
    >
      <div class="stack command-surface" data-command-agent={agentId()} data-command-chat-history={String(chatHistory().length)}>
        <div class="badge-row command-surface__target-row" data-command-continuity="target">
          <span class="sr-only">{selectedAgentLabel()}</span>
          <Badge class={`${selectedAgentStatus().badgeClass} command-surface__target-secondary`}>{selectedAgentStatus().badge}</Badge>
          <Badge class={`${chatControlsEnabled() ? "badge badge--good" : "badge badge--warn"} command-surface__target-secondary`}>
            {chatControlsEnabled() ? tr(locale(), "聊天可用", "Chat Ready") : tr(locale(), "聊天受限", "Chat Limited")}
          </Badge>
          <Show when={chatCapability().enabled && canControlSelectedAgent()}>
            <span class={`command-surface__session-inline${chatControlsEnabled() ? " sr-only" : ""}`} data-testid="command-auth-ready-badges">
              <Badge class="badge badge--good">{tr(locale(), "玩家会话已就绪", "Player Session Ready")}</Badge>
              <Badge>{localizedAuthSourceLabel(authSurface().source, locale())}</Badge>
            </span>
          </Show>
          <div
            class={
              ((selectedAgentContextModel().state?.kind && selectedAgentContextModel().state.kind !== "unavailable")
                || (selectedAgentContextModel().freshness?.kind && selectedAgentContextModel().freshness.kind !== "unavailable")
                || (selectedAgentContextModel().objective?.state === "published" && Boolean(selectedAgentContextModel().objective.value)))
                ? "command-surface__continuity-summary"
                : "command-surface__continuity-summary sr-only"
            }
            data-command-continuity="summary"
            role="group"
            aria-label={tr(locale(), "指挥连续性摘要", "Command continuity summary")}
          >
            <Show when={selectedAgentContextModel().state?.kind && selectedAgentContextModel().state.kind !== "unavailable"}>
              <span><span class="metric__label">{tr(locale(), "状态", "Status")}</span> {selectedAgentContextModel().state.label}</span>
            </Show>
            <Show when={selectedAgentContextModel().freshness?.kind && selectedAgentContextModel().freshness.kind !== "unavailable"}>
              <span><span class="metric__label">{tr(locale(), "新鲜度", "Freshness")}</span> {selectedAgentContextModel().freshness.label}</span>
            </Show>
            <Show when={selectedAgentContextModel().objective?.state === "published" && selectedAgentContextModel().objective.value}>
              <span class="command-surface__continuity-objective"><span class="metric__label">{tr(locale(), "目标", "Objective")}</span> {selectedAgentContextModel().objective.value}</span>
            </Show>
          </div>
        </div>
        <Show when={!starterOcGateOpen() && canControlSelectedAgent() && commandStarterOcAction()}>
          {(action) => (
            <div class="toolbar">
              <button
                type="button"
                class={gameplayActionButtonClass(action())}
                aria-busy={gameplayActionButtonBusyAttrs(action())}
                disabled={gameplayActionButtonDisabled(action(), gameplaySummary(), locale())}
                onClick={() => renderGameplayAction(action())}
              >
                {gameplayActionDisplayLabel(action(), locale())}
              </button>
            </div>
          )}
        </Show>
        <PanelSection
          class="command-surface__chat-panel"
          title={tr(locale(), "行动体聊天", "Agent Chat")}
          eyebrow={tr(locale(), "指挥面板", "Command Surface")}
          meta={tr(locale(), "向当前目标下达指令并查看实时回传。", "Dispatch direct commands and read live replies.")}
        >
          <div class="field">
            <Show when={chatControlsEnabled()}>
              <div class="chat-quick-prompts" data-testid="agent-chat-quick-prompts" role="group" aria-label={tr(locale(), "快捷指令模板", "Quick command templates")}>
                <For each={quickChatPrompts()}>
                  {(preset, index) => (
                    <button
                      type="button"
                      class="chat-quick-prompt-chip"
                      data-testid={`agent-chat-quick-prompt-${index()}`}
                      onClick={() => {
                        updateChatDraft(preset.text);
                        document.getElementById("agent-chat-message")?.focus();
                      }}
                    >
                      {preset.label}
                    </button>
                  )}
                </For>
              </div>
            </Show>
            <label for="agent-chat-message">{tr(locale(), "消息", "Message")}</label>
            <textarea
              id="agent-chat-message"
              rows="2"
              placeholder={tr(locale(), "给当前选中的行动体发一条消息", "Send a message to the selected agent")}
              disabled={!chatControlsEnabled()}
              aria-invalid={localSendError() ? "true" : undefined}
              aria-describedby={localSendError() ? "interaction-chat-send-error" : undefined}
              aria-keyshortcuts="Control+Enter Meta+Enter"
              value={chatDraftMessage()}
              onInput={(event) => updateChatDraft(event.currentTarget.value)}
              onKeyDown={(event) => handleAgentChatComposerKeyDown(event, {
                enabled: canSendChat(),
                onSubmit: submitInteractionChat,
              })}
            />
          </div>
          <Show when={localSendError()}>
            <div id="interaction-chat-send-error" role="alert" class="feedback-detail" data-testid="interaction-chat-send-error">
              {localSendError()}
            </div>
          </Show>
          <div class="toolbar chat-submit-toolbar">
            <button
              type="button"
              data-chat-send="1"
              aria-busy={isChatInFlight() ? "true" : undefined}
              disabled={!canSendChat()}
              onClick={submitInteractionChat}
            >
              {tr(locale(), "发送聊天", "Send Chat")}
            </button>
            <Show when={isChatInFlight()}>
              <span class="badge badge--accent" role="status" data-testid="agent-chat-inflight-status">
                {tr(locale(), "发送中…", "Sending…")}
              </span>
            </Show>
            <Show when={chatControlsEnabled() && chatDraftMessage().trim().length > 0}>
              <button
                type="button"
                class="chat-clear-draft-btn"
                data-testid="agent-chat-clear-draft"
                onClick={() => {
                  updateChatDraft("");
                  document.getElementById("agent-chat-message")?.focus();
                }}
              >
                {tr(locale(), "清空草稿", "Clear draft")}
              </button>
            </Show>
            <span class="chat-shortcut-hint" data-chat-shortcut-hint="true">
              {tr(locale(), "Ctrl / ⌘ + Enter 快速发送", "Ctrl / ⌘ + Enter to send")}
            </span>
          </div>
          <Show when={chatFeedback()}>
            {(feedback) => <FeedbackCard feedback={feedback()} display={chatFeedbackDisplay()} recoveryAction={() => void core.refreshPromptControlBinding()} recoveryLabel={tr(locale(), "刷新权限与 Agent 绑定", "Refresh authority and Agent binding")} />}
          </Show>
          <Show
            when={chatHistory().length > 0}
            fallback={<div class="feedback-detail command-chat-empty-hint">{tr(locale(), "暂无对话记录 · 可点击上方快捷指令一键下达。", "No chat history for this agent yet · pick a quick template or send a command.")}</div>}
          >
            <div>
              <div class="panel__title panel__title--spaced">{tr(locale(), "消息流", "Message Flow")}</div>
              <div class="event-list">
                <For each={chatHistory()}>
                  {(entry) => (
                    <EventCard
                      class={chatEntryCardClass(entry)}
                      title={localizedInteractionChatTitle(entry, locale(), chatEntryTitle)}
                      badge={core.isLocaleZh(locale()) ? `世界 Tick ${Number(entry.tick || 0)}` : `tick=${Number(entry.tick || 0)}`}
                      meta={localizedInteractionChatMeta(entry, locale(), chatEntryMeta)}
                    >
                      <div class="feedback-summary">{chatEntryMessage(entry, locale())}</div>
                      <DiagnosticDetails value={entry} />
                    </EventCard>
                  )}
                </For>
              </div>
            </div>
          </Show>
          <AgentChatOwnerControls
            core={core}
            agentId={agentId()}
            locale={locale()}
            draftText={chatDraftMessage()}
            compactCallsign={true}
            deferSecondary={true}
            onPostureChange={(next) => {
              core.updateChatDraftIntent({
                riskPosture: next.posture,
                candidateGuardrails: next.guardrails || null,
              });
            }}
          />
        </PanelSection>
        <AgentTacticalLoadoutCard agentId={agentId} locale={locale} />
        <AgentChatDeferredDossier core={core} agentId={agentId()} locale={locale()} compactCallsign={true} />
        <Show when={!(chatCapability().enabled && canControlSelectedAgent())}>
          <EmptyState class="command-surface__auth-boundary">
            {commandBoundaryCopy()}
          </EmptyState>
        </Show>
        <details class="diagnostic command-surface__capability-details">
          <summary class="diagnostic-summary-row">
            <span>{tr(locale(), "能力诊断", "Capability Diagnostics")}</span>
            <span
              class={`badge ${chatControlsEnabled() && promptControlsEnabled() ? "badge--good" : chatControlsEnabled() ? "badge--diagnostic" : "badge--warn"} diagnostic-summary-row__pill`}
              data-testid="capability-diagnostics-summary-pill"
            >
              {chatControlsEnabled() && promptControlsEnabled()
                ? tr(locale(), "聊天与提示词就绪", "Chat & Prompt Ready")
                : chatControlsEnabled()
                  ? tr(
                    locale(),
                    promptCapability().code === "prompt_protocol_negotiating" ? "聊天就绪 · 提示词协商中" : "聊天就绪 · 提示词受限",
                    promptCapability().code === "prompt_protocol_negotiating" ? "Chat Ready · Prompt Negotiating" : "Chat Ready · Prompt Limited",
                  )
                  : tr(locale(), "控制受限", "Controls Limited")}
            </span>
          </summary>
          <div class="badge-row command-surface__capability-human-row">
            <Badge class={chatControlsEnabled() ? "badge badge--good" : "badge badge--warn"}>
              {chatControlsEnabled()
                ? tr(locale(), "聊天指令: 已开放", "Chat: Ready")
                : tr(locale(), "聊天指令: 受限", "Chat: Limited")}
            </Badge>
            <Badge class={promptControlsEnabled() ? "badge badge--good" : "badge badge--warn"}>
              {promptControlsEnabled()
                ? tr(locale(), "提示词覆盖: 已开放", "Prompt: Ready")
                : promptCapability().code === "prompt_protocol_negotiating"
                  ? tr(locale(), "提示词覆盖: 协议协商中", "Prompt: Negotiating")
                  : tr(locale(), "提示词覆盖: 未就绪", "Prompt: Blocked")}
            </Badge>
            <Badge class={mainTokenTransferCapability().enabled ? "badge badge--good" : "badge"}>
              {tr(locale(), `资产通道: ${assetLaneStatusText()}`, `Asset Lane: ${assetLaneStatusText()}`)}
            </Badge>
          </div>
          <div class="badge-row command-surface__capability-row command-surface__diagnostic-strip">
            <Show when={authSurface().currentTier}>
              <Badge class="badge badge--diagnostic">{`tier=${authSurface().currentTier}`}</Badge>
            </Show>
            <Show when={core.state.auth.playerId}>
              <Badge class="badge badge--diagnostic">{`player=${core.state.auth.playerId}`}</Badge>
            </Show>
            <Show when={authSurface().source}>
              <Badge class="badge badge--diagnostic">{`source=${authSurface().source}`}</Badge>
            </Show>
            <Show when={binding()?.playerId}>
              <Badge class="badge badge--diagnostic">{`boundPlayer=${binding().playerId}`}</Badge>
            </Show>
            <Show when={binding()?.publicKey}>
              <Badge class="badge badge--diagnostic">{`boundKey=${binding().publicKey.slice(0, 10)}…`}</Badge>
            </Show>
            <Badge class={promptControlsEnabled() ? "badge badge--good" : "badge badge--warn"}>
              {tr(
                locale(),
                `提示词控制：${promptControlsEnabled() ? "已启用" : promptCapability().code || "未绑定"}`,
                `prompt=${promptControlsEnabled() ? "enabled" : promptCapability().code || "agent_not_bound"}`,
              )}
            </Badge>
            <Badge class={chatControlsEnabled() ? "badge badge--good" : "badge badge--warn"}>
              {tr(
                locale(),
                `对话通道：${chatControlsEnabled() ? "已启用" : chatCapability().code || "未绑定"}`,
                `chat=${chatControlsEnabled() ? "enabled" : chatCapability().code || "agent_not_bound"}`,
              )}
            </Badge>
            <Badge class={mainTokenTransferCapability().enabled ? "badge badge--good" : "badge badge--warn"}>
              {tr(locale(), `主代币通道：${assetLaneStatusText()}`, `mainToken=${assetLaneStatusText()}`)}
            </Badge>
          </div>
        </details>
        <AgentContextLite model={selectedAgentContextModel()} locale={locale()} fixtureMetadata={selectedAgentContextFixtureMetadata()} compactWhenPartial={true} />
        <InteractionAdvancedPanels
          locale={locale}
          PanelSection={PanelSection}
          FeedbackCard={FeedbackCard}
          promptVersionState={promptVersionState}
          promptOverridesVisible={promptOverridesVisible}
          promptSettingsSummary={promptSettingsSummary}
          canControlSelectedAgent={canControlSelectedAgent}
          promptSettingsButtonLabel={promptSettingsButtonLabel}
          promptControlsEnabled={promptControlsEnabled}
          promptControlDisabledReason={promptControlDisabledReason}
          authSurface={authSurface}
          promptFeedback={promptFeedback}
          promptFeedbackDisplay={promptFeedbackDisplay}
          promptRecoveryRequired={promptRecoveryRequired}
          mainTokenTransferCapability={mainTokenTransferCapability}
          assetLaneStatusText={assetLaneStatusText}
          mainTokenTransferPolicy={mainTokenTransferPolicy}
          assetLaneDetail={assetLaneDetail}
        />
      </div>
    </Show>
  );
}
