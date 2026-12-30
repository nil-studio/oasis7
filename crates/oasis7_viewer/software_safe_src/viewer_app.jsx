import { formatLocaleNumber, localeCode, tr, trPlural } from "./viewer_i18n.js";
import { localizeAuthNoticeText, localizeAuthSurfaceReason } from "./viewer_auth_notice_i18n.js";
import { createHostedMapAdmission } from "./viewer_hosted_map_admission.js";
import { WorldDiagnosticsSection } from "./viewer_world_diagnostics_section.jsx";
import { AttractionAndProgressionProofSections, CapabilityEconomicsDisclosureSection, RuntimeTransportAndExecutionLanes } from "./viewer_summary_diagnostics_sections.jsx";
import {
  CalloutCard,
  ClaimAgentChoiceCard,
  DiagnosticDetails,
  EntityListPendingState,
  EventCard,
  ExpansionTradeoffCards,
  FeedbackCard,
  InlineHelpTip,
  JsonBlock,
  MetricCard,
  PanelSection,
  normalizedFeedbackStage,
} from "./viewer_ui_cards.jsx";
import { TargetsPanel as TargetsPanelView } from "./viewer_targets_panel.jsx";
import {
  EmptyEntityRecoveryCard as EmptyEntityRecoveryCardView,
  HostedLoginForm,
  HostedLoginGate as HostedLoginGateView,
  ViewerEntryMenu as ViewerEntryMenuView,
  shouldShowHostedLoginGate,
} from "./viewer_hosted_login_gate.jsx";
import { WorldStageHero as WorldStageHeroView } from "./viewer_world_stage_hero.jsx";
import {
  StarterOcGuide,
  StarterOcOnboardingPanel as StarterOcOnboardingPanelView,
  StarterOcRequiredGate as StarterOcRequiredGateView,
} from "./viewer_starter_oc_panels.jsx";
import {
  AgentClaimPanel as AgentClaimPanelView,
  AgentClaimSessionBoundaryCard as AgentClaimSessionBoundaryCardView,
} from "./viewer_agent_claim_panel.jsx";
import { InteractionPanel as InteractionPanelView } from "./viewer_interaction_panel.jsx";
import { InteractionAdvancedPanels } from "./viewer_interaction_advanced_panels.jsx";
import { DetailsPanel } from "./viewer_details_panel.jsx";
import {
  claimField,
  compactValue,
  claimMoney,
  claimQuoteRows,
  claimQuoteMetricClass,
  claimTarget,
  claimStatusText,
  claimOwnedDetail,
  releaseClaimActionState,
  expansionBranchCards,
} from "./viewer_claim_formatters.js";
import {
  starterOcAction,
  touchStarterOcOnboardingState,
  markStarterOcClaimPending,
  scheduleStarterOcBackgroundConfirmation,
  clearStarterOcClaimPending,
  completeStarterOcOnboarding,
  __markStarterOcOnboardingCompleteForTest,
  starterOcClaimPendingForCurrentAgent,
  starterOcOnboardingCompletedForCurrentAgent,
  starterOcCreditVisibleForCurrentAgent,
  rawStarterOcActionAvailable,
  starterOcSubmittedFeedback,
  starterOcFeedbackNeedsLocalAdvance,
  shouldShowStarterOcRequiredGate,
  visibleGameplayActionsForPanels,
  gameplayProgressionAction,
  firstAgentChatAction,
} from "./viewer_starter_oc_controller.js";
export { __markStarterOcOnboardingCompleteForTest };
import {
  gameplayStatusBadgeClass,
  gameplayStageToneClass,
  gameplayStageLabel,
  goalExecutionBadgeClass,
  gameplayActionKey,
  gameplayActionBlockedReasonId,
  gameplayActionFeedbackMatches,
  clearGameplayActionPending,
  markGameplayActionPending,
  gameplayActionFeedbackInFlight,
  gameplayActionPendingFor,
  isPendingFirstAgentClaimSync,
  gameplayActionControlBoundaryReason,
  gameplayActionDisabledReason,
  gameplayActionButtonLabel,
  gameplayActionBusyLabel,
  gameplayActionDisplayLabel,
  gameplayActionButtonClass,
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonDisabled,
  gameplayActionTestId,
  gameplayActionDetail,
} from "./viewer_gameplay_action_helpers.js";
import { targetSyncProgressLines } from "./viewer_target_sync_progress.js";
import { LiveControlStatus } from "./viewer_live_control_status.jsx";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { RecipeSubstitutionPanel } from "./recipe_substitution_panel.jsx";
import { viewerRuntimeConfig } from "./viewer_runtime_config_module.js"; import { authSigningIdentity } from "./viewer_auth_session_module.js";
import { AgentChatOwnerControls } from "./agent_chat_owner_controls.jsx";
import { IndustrialStarterOutcomeCard } from "./industrial_starter_outcome_card.jsx";
import { createEffect, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { TargetListWindow, createTargetListProjection } from "./target_list_window.jsx";
import { render as mount } from "solid-js/web";
import * as core from "./domain_models/viewer_state_selectors.js";
import { FirstChatUnlockPreview } from "./first_chat_unlock_preview.jsx";
import { PixelWorldHost } from "./pixel_world_host.jsx"; import { WorldFeedSurface } from "./world_feed_integration.jsx";
import { GlobalViewerLocaleSwitch, MobileJumpRail, SecondaryViewerNavigation, closeWorldSummaryOverlay, focusViewerAnchor, installViewerRouteController, jumpToWorldSummarySection } from "./viewer_navigation.jsx";
import { DirectorEntryCard, DirectorSurface } from "./director_surface.jsx"; import { createViewerDirectorSession } from "./director_viewer_integration.js";
import { MicroDepotFacilitiesPanel } from "./micro_depot_facilities_panel.jsx";
import { FactoryCapabilityBackpressureCard } from "./factory_capability_backpressure_card.jsx";
import { Phase4Wave1IndustrialFrontierCard } from "./phase4_wave1_industrial_frontier_card.jsx"; import { Phase4Wave2VeteranCorridorCard } from "./phase4_wave2_veteran_corridor_card.jsx"; import { Phase4Wave3PeacetimeMonumentCard } from "./phase4_wave3_peacetime_monument_card.jsx";
import { RecoveryOptionComparisonPanel } from "./recovery_option_comparison_panel.jsx"; import { FallbackTradeoffPanel } from "./fallback_tradeoff_panel.jsx"; import { WaitResolutionQuoteCard } from "./wait_resolution_quote_card.jsx";
import { GameplayQuoteSimulatorsSection } from "./gameplay_quote_panels.jsx";
import { ReprioritizeActionForm } from "./reprioritize_action_form.jsx";
import { createViewerAgentClaimDisplayModel } from "./viewer_agent_claim_display_model.js";
import { AgentClaimChoiceCard } from "./agent_claim_choice_card.jsx";
import { FirstDeliveryPreview } from "./first_delivery_preview.jsx";
import {
  HOSTED_PUBLIC_JOIN_DEPLOYMENT_MODE,
  LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE,
  isHostedPublicJoinDeploymentMode,
} from "./software_safe_constants.js";
import { AgentActivitySurface } from "./agent_activity_surface.jsx"; import { HostedTestLoginOptIn } from "./viewer_hosted_test_login_view.jsx";
import { AgentIntentSurface } from "./agent_intent_surface.jsx";
import { FactoryProductionFailureDispositionCard } from "./factory_production_failure_disposition_card.jsx";
import { ControlProofPanel } from "./control_proof_panel.jsx";
import { PasskeyAccountSurface, hostedAccountGateCopy } from "./viewer_passkey_account_surface.jsx";
import { keepFocusInDialog } from "./viewer_modal_focus.js";
import { AgentContextLite } from "./agent_context_lite.jsx";
import { buildAgentContextDisplayModel } from "./viewer_agent_context_display_model.js";
import { pixelWorldBlockerPresentation, pixelWorldConnectionPresentation } from "./pixel_world_presentation.js";
import { pixelWorldReadableAgentLabel, pixelWorldReadableModuleLabel, pixelWorldSelectedEntityLabel } from "./pixel_world_identity.js";
const [viewerStateRevision, setViewerStateRevision] = createSignal(0);
function observeViewerStateRevision() {
  viewerStateRevision();
}
function uiLocale() { return core.state.uiLocale; }
function buildViewerEntryUrls(locale) {
  const softwareSafeUrl = new URL(window.location.href);
  softwareSafeUrl.searchParams.set("locale", localeCode(locale));
  return {
    softwareSafeUrl: softwareSafeUrl.toString(),
  };
}
const {
  agentBindingForId,
  agentClaimUsesCurrentBoundAgent,
  buildAgentClaimAction,
  buildAgentClaimTargets,
  describeAgentSessionStatus,
  hasAgentClaimSessionBoundary,
  hasExecutableAgentClaim,
  normalizedId,
  publishedClaimChoiceCandidates,
  slot1ClaimChoiceQuote,
} = createViewerAgentClaimDisplayModel({ state: core.state, tr });

function HostedLoginGate(props) {
  return <HostedLoginGateView mapConfig={props.admission && viewerRuntimeConfig().browserGameClient}
    requestAdmission={props.admission?.admit} admissionRequired={props.required} openAccount={viewerVisualFixtureNameFromQuery() === "hosted_login_gate"} />;
}
function EmptyEntityRecoveryCard(props) {
  return <EmptyEntityRecoveryCardView {...props} CalloutCard={CalloutCard} />;
}
function ViewerEntryMenu() {
  return <ViewerEntryMenuView observeViewerStateRevision={observeViewerStateRevision} buildViewerEntryUrls={buildViewerEntryUrls} />;
}
function StarterOcOnboardingPanel(props) {
  return <StarterOcOnboardingPanelView {...props} FeedbackCard={FeedbackCard} renderGameplayAction={renderGameplayAction} />;
}
function StarterOcRequiredGate() {
  return <StarterOcRequiredGateView observeViewerStateRevision={observeViewerStateRevision} FeedbackCard={FeedbackCard} renderGameplayAction={renderGameplayAction} />;
}
function renderGameplayAction(action) {
  if (action.executeKind === "agent_chat") {
    core.applySelection({ kind: "agent", id: action.targetAgentId });
    return;
  }
  markGameplayActionPending(action, gameplayActionButtonLabel(action, uiLocale()));
  if (action.actionId === "claim_starter_oc") {
    markStarterOcClaimPending(action);
  }
  const result = core.sendGameplayAction(action);
  if (result && result.ok === false) {
    clearGameplayActionPending(action);
  } else if (
    result
    && result.ok === true
    && !result.feedback
    && action.executeKind !== "request_snapshot"
    && !(starterOcClaimPendingForCurrentAgent() && ["step", "play"].includes(action.executeKind))
  ) {
    clearGameplayActionPending(action);
  }
  if (action.actionId === "claim_starter_oc" && result && result.ok === false) {
    clearStarterOcClaimPending();
  } else if (action.actionId === "claim_starter_oc") {
    scheduleStarterOcBackgroundConfirmation();
    core.requestRender();
  }
  return result;
}

function AgentClaimSessionBoundaryCard(props) {
  return <AgentClaimSessionBoundaryCardView {...props} CalloutCard={CalloutCard} />;
}
function AgentClaimPanel(props) {
  return <AgentClaimPanelView {...props} CalloutCard={CalloutCard} renderGameplayAction={renderGameplayAction} />;
}
function gameplayProgressLabel(progressPercent, locale) {
  return progressPercent == null
    ? tr(locale, "进度待发布", "Progress Pending")
    : tr(locale, `进度 ${progressPercent}%`, `Progress ${progressPercent}%`);
}

function chatEntryTitle(entry, locale) {
  const target = entry.targetAgentId || entry.agentId || "agent";
  if (entry.source === "error") {
    return `${target} ${tr(locale, "回复失败", "reply failed")}`;
  }
  if (entry.source === "player") {
    return `${tr(locale, "玩家", "Player")} -> ${target}`;
  }
  return `${entry.agentId || target} ${tr(locale, "回应", "Reply")}`;
}

function chatEntryCardClass(entry) {
  if (entry.source === "error") return "event-card event-card--chat-error";
  if (entry.source === "player") return "event-card event-card--chat-player";
  return "event-card event-card--chat-agent";
}

function chatEntryMeta(entry, locale) {
  if (entry.source === "error") {
    const code = entry.code ? ` · code=${entry.code}` : "";
    return `${entry.speaker || "runtime"}${code} · tick=${Number(entry.tick || 0)}`;
  }
  const speaker = entry.source === "player"
    ? entry.playerId || entry.speaker || tr(locale, "玩家", "Player")
    : entry.speaker || entry.agentId || "agent";
  const location = entry.locationId || tr(locale, "未知位置", "unknown location");
  return `${speaker} · ${location}`;
}

function chatEntryMessage(entry, locale) {
  const message = String(entry.message || "").trim();
  if (entry.source === "error") {
    const prefix = tr(locale, "Agent 回复没有完成", "Agent reply did not complete");
    return message ? `${prefix}: ${message}` : prefix;
  }
  return message || tr(locale, "这条消息没有可读正文。", "This message has no readable text.");
}

function connectionStatusLabel(status, locale) {
  return pixelWorldConnectionPresentation(status, locale).label;
}

function renderResourceSummary(resources) {
  return core.resourceSummary(resources);
}

function WorldStageHero() {
  return (
    <WorldStageHeroView
      observeViewerStateRevision={observeViewerStateRevision}
      CalloutCard={CalloutCard}
      EmptyEntityRecoveryCard={EmptyEntityRecoveryCard}
      InlineHelpTip={InlineHelpTip}
      ViewerEntryMenu={ViewerEntryMenu}
      connectionStatusLabel={connectionStatusLabel}
      gameplayProgressLabel={gameplayProgressLabel}
      renderGameplayAction={renderGameplayAction}
    />
  );
}
function TargetsPanel() {
  return (
    <TargetsPanelView
      observeViewerStateRevision={observeViewerStateRevision}
      StarterOcOnboardingPanel={StarterOcOnboardingPanel}
      renderGameplayAction={renderGameplayAction}
      describeAgentSessionStatus={describeAgentSessionStatus}
      renderResourceSummary={renderResourceSummary}
    />
  );
}

function WorldSummaryPanel(props = {}) {
  observeViewerStateRevision();
  const locale = () => uiLocale();
  const state = core.state;
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const starterOcGateOpen = () => shouldShowStarterOcRequiredGate(gameplaySummary());
  const gameplayActionFeedback = () => core.snapshotSemanticFeedback(state.lastGameplayActionFeedback);
  const promptFeedback = () => core.snapshotSemanticFeedback(state.lastPromptFeedback);
  const chatFeedback = () => core.snapshotSemanticFeedback(state.lastChatFeedback);
  const gameplayActionFeedbackDisplay = () => core.describeSemanticFeedback(gameplayActionFeedback(), locale());
  const promptFeedbackDisplay = () => core.describeSemanticFeedback(promptFeedback(), locale());
  const chatFeedbackDisplay = () => core.describeSemanticFeedback(chatFeedback(), locale());
  const authSurface = () => core.buildAuthSurfaceModel();
  const hostedActionMatrixView = () => core.buildHostedActionMatrixView();
  const hostedRecoveryHint = () => core.buildHostedRecoveryHint(locale());
  const tierBadgeClass = (status) =>
    status === "active"
      || status === "active_legacy_preview"
      || status === "active_hosted_issue"
      || status === "active_hosted_session"
      || status === "preview_backend_reauth_available"
      ? "badge badge--good"
      : status === "issued_pending_register" || status === "upgrade_after_player_session" || status === "preview_only"
        ? "badge badge--accent"
      : status === "superseded"
        ? "badge"
        : "badge badge--warn";
  const showRebindNotice = () =>
    Boolean(state.auth.pendingRequestedAgentId)
      && (state.auth.pendingForceRebind
        || state.auth.runtimeStatus === "rebind_retrying"
        || state.auth.runtimeStatus === "rebind_registering");
  const showPlayerSessionSurface = () =>
    !!hostedRecoveryHint()
      || (
        !state.auth.available
        && isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)
      )
      || showRebindNotice();
  const [summarySection, setSummarySection] = createSignal(
    typeof window !== "undefined" && window.location.hash === "#viewer-diagnostics-panel" ? "diagnostics" : "gameplay",
  );
  const syncSummarySectionFromDom = () => {
    if (typeof document === "undefined") return;
    const hash = typeof window !== "undefined" ? window.location.hash : "";
    if (hash === "#viewer-gameplay-details") { setSummarySection("gameplay"); return; }
    if (hash === "#viewer-diagnostics-panel") { setSummarySection("diagnostics"); return; }
    const diag = document.getElementById("viewer-diagnostics-panel");
    setSummarySection(diag?.open ? "diagnostics" : "gameplay");
  };
  onMount(() => {
    syncSummarySectionFromDom();
    const diag = document.getElementById("viewer-diagnostics-panel");
    const gp = document.getElementById("viewer-gameplay-details");
    window.addEventListener("hashchange", syncSummarySectionFromDom);
    diag?.addEventListener("toggle", syncSummarySectionFromDom);
    gp?.addEventListener("toggle", syncSummarySectionFromDom);
    onCleanup(() => {
      window.removeEventListener("hashchange", syncSummarySectionFromDom);
      diag?.removeEventListener("toggle", syncSummarySectionFromDom);
      gp?.removeEventListener("toggle", syncSummarySectionFromDom);
    });
  });
  const selectSummarySection = (key) => { setSummarySection(key); jumpToWorldSummarySection(key); };
  const diagnosticsSummaryBadges = () => {
    const raw = state.auth.available ? state.auth.registrationStatus || "ready" : "missing";
    const zhAuth = { registered: "已注册", ready: "已就绪", pending: "注册中", unverified: "待核验", missing: "未登录" }[raw] || raw;
    return [
      tr(locale(), `认证：${zhAuth}`, `auth=${raw}`),
      tr(locale(), `近期事件 ${state.recentEvents.length}`, `events=${state.recentEvents.length}`),
    ];
  };
  const gameplaySummaryBadges = () => {
    const gp = gameplaySummary();
    if (!gp) return [tr(locale(), "等待玩法快照", "awaiting snapshot")];
    const actionsCount = visibleGameplayActionsForPanels(gp).length;
    return [
      gameplayStageLabel(gp.stageStatus, locale()),
      tr(locale(), `动作 ${actionsCount} 项`, `actions=${actionsCount}`),
    ];
  };

  return (
    <div data-viewer-overlay="world-summary">
      <div class="world-summary-overlay__toolbar">
        <span class="world-summary-overlay__eyebrow">{tr(locale(), "玩法明细与运行诊断", "Gameplay & Diagnostics")}</span>
        <div class="world-summary-overlay__jumps" role="group" aria-label={tr(locale(), "分区快速定位", "Section quick jump")}>
          <button type="button" class={summarySection() === "gameplay" ? "world-summary-overlay__jump world-summary-overlay__jump--active" : "world-summary-overlay__jump"} data-testid="world-summary-jump-gameplay" onClick={() => selectSummarySection("gameplay")}>{tr(locale(), "玩法明细", "Gameplay")}</button>
          <button type="button" class={summarySection() === "diagnostics" ? "world-summary-overlay__jump world-summary-overlay__jump--active" : "world-summary-overlay__jump"} data-testid="world-summary-jump-diagnostics" onClick={() => selectSummarySection("diagnostics")}>{tr(locale(), "运行诊断", "Diagnostics")}</button>
        </div>
        <button type="button" class="panel__route-close world-summary-overlay__close" data-testid="world-summary-overlay-close" onClick={closeWorldSummaryOverlay}>
          {tr(locale(), "返回世界", "Back to World")}
        </button>
      </div>
      <Show when={!starterOcGateOpen() && starterOcAction(gameplaySummary())}>
        <CalloutCard
          title={tr(locale(), "领取第一笔 OC", "Claim Your First OC")}
          badge={tr(locale(), "就绪", "ready")}
          badgeClass="badge badge--good"
        >
          <StarterOcOnboardingPanel gameplay={gameplaySummary()} locale={locale()} />
        </CalloutCard>
      </Show>
      <details class="gameplay-details-surface" id="viewer-gameplay-details">
      <summary class="gameplay-details-surface__summary">
        <div class="diagnostic-surface__title">
          <span>{tr(locale(), "玩法明细", "Gameplay Details")}</span>
          <span class="diagnostic-surface__meta">
            {tr(locale(), "世界棋盘上方已保留目标、下一步和回执；这里展开看完整状态机与经济明细。", "The world board already carries objective, next move, and receipt; expand here for the full state machine and economy details.")}
          </span>
        </div>
        <Badge class="badge badge--accent">{gameplaySummaryBadges().join(" · ")}</Badge>
      </summary>
      <div class="stack flow-top">
        <PanelSection
          title={tr(locale(), "正式玩法摘要", "Formal Gameplay Summary")}
          eyebrow={tr(locale(), "玩家主路径", "Player Path")}
          meta={tr(locale(), "先看目标、阻塞和下一步，再决定是否进入指挥面板。", "Read the goal, blocker, and next step first, then decide whether to enter the command surface.")}
        >
        <Show
          when={gameplaySummary()}
          fallback={<EmptyState>{tr(locale(), "等待首条规范玩法快照…", "Waiting for the first canonical gameplay snapshot…")}</EmptyState>}
        >
          {(gameplay) => (
            <>
              <div class="badge-row">
                <Badge class={gameplayStatusBadgeClass(gameplay().stageStatus)}>
                  {gameplayStageLabel(gameplay().stageStatus, locale())}
                </Badge>
                <Badge class="badge badge--accent">
                  {gameplayProgressLabel(gameplay().progressPercent, locale())}
                </Badge>
              </div>
              <Show when={Number.isFinite(Number(gameplay().progressPercent))}>
                <div class="gameplay-progress-meter gameplay-progress-meter--summary" role="progressbar" aria-label={tr(locale(), "阶段进度", "Stage progress")} aria-valuemin="0" aria-valuemax="100" aria-valuenow={Math.max(0, Math.min(100, Math.round(Number(gameplay().progressPercent))))}>
                  <div class="gameplay-progress-meter__fill" style={{ width: `${Math.max(0, Math.min(100, Math.round(Number(gameplay().progressPercent))))}%` }} />
                </div>
              </Show>
              <RecipeSubstitutionPanel model={gameplay().recipeSubstitution} locale={locale()} />
              <FactoryProductionFailureDispositionCard
                disposition={gameplay().factoryProductionFailureDisposition}
                locale={locale()}
                localeText={tr}
                onAction={renderGameplayAction}
              />
              <WaitResolutionQuoteCard quote={gameplay().waitResolutionQuote} locale={locale()} tr={tr} />
              <FallbackTradeoffPanel options={gameplay().fallbackTradeoffPreview} noSafeFallbackHandoff={gameplay().noSafeFallbackHandoff} locale={locale()} tr={tr} />
              <FactoryCapabilityBackpressureCard view={gameplay().factoryCapabilityBackpressure} actions={gameplay().availableActions} locale={locale} tr={tr} onAction={renderGameplayAction} />
              <Phase4Wave1IndustrialFrontierCard surface={gameplay().phase4Wave1Frontier} locale={locale} /> <Phase4Wave2VeteranCorridorCard surface={gameplay().phase4Wave2Veteran} locale={locale} /> <Phase4Wave3PeacetimeMonumentCard surface={gameplay().phase4Wave3Peacetime} locale={locale} />
              <IndustrialStarterOutcomeCard profile={gameplay().industrialStarterProfile} locale={locale} onLearnDelegation={() => {
                document.querySelector("[data-preflight-intent-echo], #viewer-focus-command-drawer #agent-chat-message, #viewer-details-panel #agent-chat-message, #agent-chat-message")?.scrollIntoView?.({ block: "nearest" });
                document.querySelector("#viewer-focus-command-drawer #agent-chat-message, #viewer-details-panel #agent-chat-message, #agent-chat-message")?.focus?.();
              }} />
              <Show when={gameplay().validationUnlockPreview}>
                {(preview) => (
                  <EventCard
                    title={tr(locale(), "产品验证预览", "Product Validation Preview")}
                    badge={preview().stageStatusLabel || "unknown"}
                    badgeClass={preview().stageStatus === "available" ? "badge badge--good" : "badge badge--warn"}
                    meta={preview().localizedValueSummary || tr(locale(), "验证结果未声明新的能力；请根据现有角色和阶段决定下一步。", "The validation result declares no new capability; use the existing role and stage to choose the next move.")}
                  >
                    <div class="feedback-summary" data-testid="validation-unlock-preview">
                      {`${preview().productId || tr(locale(), "未知产品", "Unknown product")} · ${preview().roleLabel || tr(locale(), "未知", "unknown")} · ${preview().tradable ? tr(locale(), "可交易", "tradable") : tr(locale(), "不可交易", "not tradable")}`}
                    </div>
                    <div class="feedback-detail">
                      {`${tr(locale(), "阶段", "Stage")}: ${preview().currentStageLabel || tr(locale(), "未知", "unknown")} / ${preview().requiredStageLabel || tr(locale(), "未知", "unknown")}`}
                    </div>
                    <Show when={preview().localizedNextStepHint}>
                      <div class="feedback-detail">{preview().localizedNextStepHint}</div>
                    </Show>
                  </EventCard>
                )}
              </Show>
              <Show when={gameplay().agentClaim}>
                <ClaimAgentChoiceCard
                  locale={locale()}
                  claim={gameplay().agentClaim}
                  availableActions={gameplay().availableActions}
                />
              </Show>
              <Show when={expansionBranchCards(gameplay(), locale()).length > 0}>
                <ExpansionTradeoffCards gameplay={gameplay()} locale={locale()} />
              </Show>
              <Show when={gameplay().recentFeedback}>
                {(feedback) => {
                  const stageNorm = () => String(feedback().stage || "").trim().toLowerCase();
                  const badgeTone = () => (
                    ["blocked", "rejected", "expired", "error"].includes(stageNorm())
                      ? "badge badge--warn"
                      : ["pending", "received", "unknown", "sent", "queued", "submitted"].includes(stageNorm())
                        ? "badge badge--accent"
                        : "badge badge--good"
                  );
                  const metaParts = () => [
                    feedback().action ? tr(locale(), `来自动作 ${feedback().action}`, `From action ${feedback().action}`) : tr(locale(), "最近一条玩法回执", "Most recent gameplay feedback"),
                    feedback().targetAgentId ? tr(locale(), `目标 ${feedback().targetAgentId}`, `target=${feedback().targetAgentId}`) : null,
                    feedback().requestId ? tr(locale(), `请求 ${feedback().requestId}`, `request=${feedback().requestId}`) : null,
                    feedback().code ? `code=${feedback().code}` : null,
                  ].filter(Boolean).join(" · ");
                  return (
                    <EventCard
                      title={tr(locale(), "最近玩法反馈", "Recent Gameplay Feedback")}
                      badge={feedback().codeLabel || tr(
                        locale(),
                        ({
                          accepted: "已接受",
                          submitted: "已提交",
                          queued: "已入队",
                          ack: "已受理",
                          completed: "已完成",
                          committed: "已生效",
                          blocked: "受阻",
                          rejected: "已拒绝",
                          expired: "已过期",
                          pending: "待确认",
                          received: "已接收",
                          sent: "已发送",
                          error: "异常",
                          unknown: "待确认",
                        })[stageNorm()] || feedback().stage || "-",
                        feedback().stage || "-",
                      )}
                      badgeClass={badgeTone()}
                      meta={metaParts()}
                    >
                      <div class="feedback-summary">
                        {feedback().reason || feedback().effect || tr(locale(), "最新回执已更新，但还没有新的世界级后果。", "The latest feedback is in, but there is no new world-level consequence yet.")}
                      </div>
                      <Show when={feedback().reason && feedback().effect && feedback().reason !== feedback().effect}>
                        <div class="feedback-detail">{feedback().effect}</div>
                      </Show>
                      <Show when={feedback().hint}><div class="feedback-detail">{feedback().hint}</div></Show>
                    </EventCard>
                  );
                }}
              </Show>
              <Show when={!starterOcGateOpen() && gameplayActionFeedback()}>
                {(feedback) => <FeedbackCard locale={locale()} feedback={feedback()} feedbackStage={feedback().stage} display={gameplayActionFeedbackDisplay()} liveRegion />}
              </Show>
              <Show when={!shouldShowStarterOcRequiredGate(gameplay()) && !starterOcAction(gameplay()) && gameplay().recommendedAction?.actionId === "claim_starter_oc"}>
                <CalloutCard title={tr(locale(), "领取第一笔 OC", "Claim Your First OC")} badge={tr(locale(), "下一步", "next")} badgeClass="badge badge--accent">
                  <StarterOcOnboardingPanel gameplay={gameplay()} locale={locale()} />
                </CalloutCard>
              </Show>
              <Show when={hasExecutableAgentClaim(core.state.snapshot, gameplay().agentClaim)}>
                <AgentClaimPanel gameplay={gameplay()} locale={locale()} />
              </Show>
              <Show when={hasAgentClaimSessionBoundary(gameplay().agentClaim)}>
                <AgentClaimSessionBoundaryCard gameplay={gameplay()} locale={locale()} />
              </Show>
              <div>
                <div class="panel__title panel__title--spaced">{tr(locale(), "可用玩法动作", "Available Gameplay Actions")}</div>
                <div class="action-grid">
                  <Show
                    when={visibleGameplayActionsForPanels(gameplay()).length > 0}
                    fallback={<EmptyState>{tr(locale(), "当前还没有发布规范玩法动作。", "No canonical gameplay actions published yet.")}</EmptyState>}
                  >
                    <For each={visibleGameplayActionsForPanels(gameplay())}>
                      {(action) => {
                        const disabledReason = () => gameplayActionDisabledReason(action, gameplay(), locale());
                        const actionState = () => (disabledReason() ? "blocked" : "ready");
                        const blockedReasonId = gameplayActionBlockedReasonId(action);
                        const targetAgentLabel = () => {
                          observeViewerStateRevision();
                          const id = action.targetAgentId;
                          if (!id) return "";
                          const entity = core.state.snapshot?.model?.agents?.[id];
                          return pixelWorldReadableAgentLabel(entity, id, core.isLocaleZh(locale())) || id;
                        };
                        return (
                        <EventCard
                          class="event-card event-card--action"
                          actionState={actionState()}
                          title={action.label || action.actionId || "unknown_action"}
                          badge={gameplay().recommendedAction?.actionId === action.actionId
                            ? tr(locale(), "推荐", "recommended")
                            : disabledReason() ? tr(locale(), "受阻", "Blocked") : tr(locale(), "就绪", "ready")}
                          badgeClass={gameplay().recommendedAction?.actionId === action.actionId
                            ? "badge badge--accent"
                            : disabledReason() ? "badge badge--warn" : "badge badge--good"}
                          meta={action.targetAgentId ? tr(locale(), `作用对象：${targetAgentLabel()}`, `Acts on ${targetAgentLabel()}`) : tr(locale(), "世界级动作", "World-level action")}
                        >
                          <Show when={disabledReason()} fallback={<div class="feedback-detail">{gameplayActionDetail(action, gameplay(), locale())}</div>}>
                            <div class="feedback-detail" id={blockedReasonId}>{disabledReason()}</div>
                            <Show when={gameplay().nextStepHint}><div class="feedback-detail">{gameplay().nextStepHint}</div></Show>
                            <div class="feedback-summary">
                              <a href="#viewer-details-panel">{tr(locale(), "重试前先查看下一步或玩法详情。", "Review Next Move or Gameplay Details before retrying.")}</a>
                            </div>
                          </Show>
                          <Show when={action.executeKind === "request_snapshot" || action.executeKind === "step" || action.executeKind === "play" || action.executeKind === "pause" || action.executeKind === "gameplay_action" || action.executeKind === "claim_first_agent" || action.executeKind === "claim_starter_oc"}>
                            <div class="toolbar">
                              <button
                                data-testid={gameplayActionTestId(action)}
                                aria-label={action.label || action.actionId || undefined}
                                class={gameplayActionButtonClass(action)}
                                aria-busy={gameplayActionButtonBusyAttrs(action)}
                                disabled={gameplayActionButtonDisabled(action, gameplay(), locale())}
                                aria-describedby={disabledReason() ? blockedReasonId : undefined}
                                onClick={() => renderGameplayAction(action)}
                              >
                                {gameplayActionDisplayLabel(action, locale())}
                              </button>
                            </div>
                          </Show>
                          <Show when={action.executeKind === "reprioritize" && !disabledReason()}>
                            <ReprioritizeActionForm action={action} locale={locale()} tr={tr} observeState={observeViewerStateRevision} />
                          </Show>
                          <Show when={action.executeKind === "agent_chat"}>
                            <div class="toolbar">
                              <button
                                data-testid={gameplayActionTestId(action)}
                                aria-label={action.label || action.actionId || undefined}
                                class={gameplayActionButtonClass(action)}
                                aria-busy={gameplayActionButtonBusyAttrs(action)}
                                disabled={gameplayActionButtonDisabled(action, gameplay(), locale())}
                                aria-describedby={disabledReason() ? blockedReasonId : undefined}
                                onClick={() => renderGameplayAction(action)}
                              >
                                {gameplayActionDisplayLabel(action, locale())}
                              </button>
                            </div>
                          </Show>
                        </EventCard>
                        );
                      }}
                    </For>
                  </Show>
                </div>
              </div>
              <ControlProofPanel proof={gameplay().controlProof} locale={locale()} tr={tr} fixture={viewerVisualFixtureNameFromQuery() === "control_proof_applied"} />
              <AttractionAndProgressionProofSections gameplay={gameplay()} locale={locale()} />
              <details
                class="diagnostic gameplay-proof-disclosure"
                data-testid="gameplay-intent-state-disclosure"
                open={(Boolean(gameplay().acceptedIntentTarget) || Boolean(gameplay().executionCauseLabel) || ["blocked", "rejected"].includes(String(gameplay().executionState || "").toLowerCase())) ? true : undefined}
              >
                <summary>
                  <span>{tr(locale(), "意图与状态机明细", "Intent & State Machine Details")}</span>
                  <Badge class="badge badge--diagnostic">
                    {gameplay().executionStateLabel || gameplay().executionState || tr(locale(), "待提交意图", "Awaiting intent")}
                  </Badge>
                </summary>
                <div class="stack flow-top">
                  <EventCard
                    title={tr(locale(), "已接受意图", "Accepted Intent")}
                    badge={gameplay().acceptedIntentScope || gameplay().executionStateLabel || "-"}
                    badgeClass={goalExecutionBadgeClass(gameplay().executionState)}
                    meta={gameplay().acceptedIntentTarget ? tr(locale(), `当前作用对象 ${gameplay().acceptedIntentTarget}`, `Current target ${gameplay().acceptedIntentTarget}`) : tr(locale(), "当前主意图", "Current primary intent")}
                  >
                    <div class="feedback-summary">{gameplay().acceptedIntentSummary}</div>
                    <div class="feedback-detail">{gameplay().acceptedIntentDetail}</div>
                    <Show when={gameplay().resumeAnchor}>
                      <div class="badge-row"><Badge>{tr(locale(), "续玩锚点", "Resume Anchor")}</Badge></div>
                      <div class="feedback-detail">{gameplay().resumeAnchor}</div>
                    </Show>
                  </EventCard>
                  <EventCard
                    title={tr(locale(), "目标执行状态", "Goal Execution")}
                    badge={gameplay().executionStateLabel || gameplay().executionState || "-"}
                    badgeClass={goalExecutionBadgeClass(gameplay().executionState)}
                    meta={tr(locale(), "统一状态机：已接受 -> 执行中 -> 受阻 / 已完成 / 已拒绝", "Unified state machine: Accepted -> Executing -> Blocked / Completed / Rejected")}
                  >
                    <div class="badge-row">
                      <For each={gameplay().executionStateMachine || []}>
                        {(item) => <Badge class={gameplay().executionState === item.id ? goalExecutionBadgeClass(item.id) : "badge"}>{item.label}</Badge>}
                      </For>
                    </div>
                    <div class="feedback-summary">{gameplay().executionSummary || tr(locale(), "等待目标执行状态更新。", "Waiting for goal execution state updates.")}</div>
                    <Show when={gameplay().executionCauseLabel}><div class="badge-row"><Badge>{gameplay().executionCauseLabel}</Badge></div></Show>
                    <Show when={gameplay().executionCauseDetail}><div class="feedback-detail">{gameplay().executionCauseDetail}</div></Show>
                  </EventCard>
                </div>
              </details>
              <details class="diagnostic gameplay-proof-disclosure" data-testid="gameplay-current-goal-disclosure">
                <summary>
                  <span>{tr(locale(), "当前目标与世界规模对照", "Current Goal & World Counts")}</span>
                  <Badge class="badge badge--diagnostic">
                    {`${gameplay().goalTitle || tr(locale(), "当前目标", "Current Goal")} · ${gameplay().progressPercent == null ? tr(locale(), "待发布", "pending") : `${gameplay().progressPercent}%`}`}
                  </Badge>
                </summary>
                <EventCard
                  title={gameplay().goalTitle || tr(locale(), "当前目标", "Current Goal")}
                  badge={gameplay().progressPercent == null ? tr(locale(), "待发布", "pending") : `${gameplay().progressPercent}%`}
                  badgeClass="badge badge--accent"
                  meta={gameplay().objective || tr(locale(), "当前还没有目标说明。", "No objective text yet.")}
                >
                  <Show when={gameplay().progressDetail}><div class="feedback-detail">{gameplay().progressDetail}</div></Show>
                  <Show when={gameplay().blockerKind || gameplay().narrativeBlockerDetail}>
                    <div class="badge-row badge-row--spaced"><Badge class="badge badge--warn">{pixelWorldBlockerPresentation(gameplay().blockerKind, locale()).label}</Badge></div>
                    <div class="feedback-detail">{gameplay().narrativeBlockerDetail || tr(locale(), "当前玩法被阻塞，需要显式恢复。", "Gameplay is blocked and needs explicit recovery.")}</div>
                  </Show>
                  <Show when={gameplay().blockerSupplementalDetail}><div class="feedback-detail">{gameplay().blockerSupplementalDetail}</div></Show>
                  <div class="badge-row badge-row--spaced"><Badge class="badge badge--accent">{tr(locale(), "下一步", "Next Step")}</Badge></div>
                  <div class="feedback-summary">{gameplay().narrativeNextStep || tr(locale(), "等待下一次运行时指引更新。", "Wait for the next runtime guidance update.")}</div>
                  <Show when={gameplay().branchHint}><div class="feedback-detail">{gameplay().branchHint}</div></Show>
                  <Show when={gameplay().entityCounts}>
                    <div class="badge-row">
                      <Badge>{tr(locale(), `行动体 ${gameplay().entityCounts.agents}`, `agents=${gameplay().entityCounts.agents}`)}</Badge>
                      <Badge>{tr(locale(), `地点 ${gameplay().entityCounts.locations}`, `locations=${gameplay().entityCounts.locations}`)}</Badge>
                    </div>
                  </Show>
                </EventCard>
              </details>
              <CapabilityEconomicsDisclosureSection gameplay={gameplay()} locale={locale()} />
              <Show when={Array.isArray(gameplay().microDepotFacilities) && gameplay().microDepotFacilities.length > 0}>
                <details class="diagnostic gameplay-proof-disclosure" data-testid="gameplay-micro-depots-disclosure">
                  <summary>
                    <span>{tr(locale(), "区域微仓设施明细", "Micro-Depot Facilities")}</span>
                    <Badge class="badge badge--diagnostic">
                      {(() => {
                        const list = gameplay().microDepotFacilities || [];
                        const deg = list.filter((d) => String(d?.status || "").toLowerCase() === "degraded" || d?.upkeepPaid === false || d?.upkeep_paid === false).length;
                        const hubsLabel = trPlural(locale(), list.length, { zh: "# 处", one: "# hub", other: "# hubs" });
                        return deg > 0
                          ? tr(locale(), `${hubsLabel} · ${formatLocaleNumber(locale(), deg)} 处降级`, `${hubsLabel} · ${formatLocaleNumber(locale(), deg)} degraded`)
                          : tr(locale(), `${formatLocaleNumber(locale(), list.length)} 处在线`, `${formatLocaleNumber(locale(), list.length)} active`);
                      })()}
                    </Badge>
                  </summary>
                  <MicroDepotFacilitiesPanel facilities={gameplay().microDepotFacilities} locations={state.snapshot?.model?.locations} locale={locale} tr={tr} />
                </details>
              </Show>
              <GameplayQuoteSimulatorsSection core={core} locale={locale()} tr={tr} />
              <details class="diagnostic gameplay-proof-disclosure" data-testid="gameplay-unexposed-lanes-disclosure">
                <summary>
                  <span>{tr(locale(), "独立通道边界 · 资产与治理", "Dedicated Lane Boundary · Assets & Governance")}</span>
                  <Badge class="badge badge--diagnostic">{tr(locale(), "独立通道", "handoff")}</Badge>
                </summary>
                <CalloutCard
                  title={tr(locale(), "未在此页暴露的动作", "Actions Not Exposed On This Page")}
                  badge={tr(locale(), "独立通道", "handoff")}
                  badgeClass="badge badge--warn"
                >
                  <div class="feedback-summary">{gameplay().assetGovernanceHandoff}</div>
                  <div class="feedback-detail">
                    {tr(
                      locale(),
                      "资产 / 治理相关能力请走独立通道；这张主入口页面只保留正式玩法所需的最小动作面。",
                      "Asset and governance actions stay on their dedicated lane; this primary entry only keeps the minimum surface needed for formal gameplay.",
                    )}
                  </div>
                </CalloutCard>
              </details>
            </>
          )}
        </Show>
      </PanelSection>
      <Show when={showPlayerSessionSurface()}>
        <PanelSection
          title={tr(locale(), "进入会话", "Player Access")}
          eyebrow={tr(locale(), "只在需要时出现", "Only When Needed")}
          meta={tr(locale(), "只有当玩家会话缺失、重绑中或需要恢复时，这里才会打断主玩法路径。", "This only interrupts the main path when the player session is missing, rebinding, or needs recovery.")}
        >
          <div class="badge-row">
            <Badge class={state.auth.available ? "badge badge--good" : "badge badge--warn"}>
              {(() => {
                const rawAuth = state.auth.available ? state.auth.registrationStatus || "ready" : "missing";
                const authZh = ({
                  ready: "就绪",
                  missing: "缺失",
                  registered: "已注册",
                  bound: "已绑定",
                  unverified: "未核验",
                  pending: "待确认",
                })[rawAuth] || rawAuth;
                return tr(locale(), `认证：${authZh}`, `auth=${rawAuth}`);
              })()}
            </Badge>
            <Badge class="badge badge--accent">
              {(() => {
                const rawTier = authSurface().currentTier;
                const tierZh = ({
                  guest: "访客",
                  observer: "观察者",
                  player_session: "玩家会话",
                  hosted_account: "托管账号",
                  operator: "操作员",
                })[rawTier] || rawTier;
                return tr(locale(), `层级：${tierZh}`, `tier=${rawTier}`);
              })()}
            </Badge>
            <Badge>{tr(locale(), `玩家：${state.auth.playerId || "未分配"}`, `player=${state.auth.playerId || "-"}`)}</Badge>
            <Badge>{tr(locale(), `绑定行动体：${state.auth.boundAgentId || "未绑定"}`, `boundAgent=${state.auth.boundAgentId || "-"}`)}</Badge>
          </div>
          <EmptyState>
            {hostedRecoveryHint()?.detail
              || localizeAuthNoticeText(state.auth.rebindNotice, locale())
              || localizeAuthSurfaceReason(authSurface().currentTierReason, locale())}
          </EmptyState>
          <Show when={hostedRecoveryHint()}>
            {(hint) => <EmptyState>{hint().detail}</EmptyState>}
          </Show>
          <Show
            when={
              !state.auth.available
              && isHostedPublicJoinDeploymentMode(state.hostedAccess?.deployment_mode)
            }
          >
            <HostedLoginForm locale={locale()} onAccountState={(next) => core.syncHostedAccountSignInIntent(next)} />
          </Show>
          <Show when={state.auth.available && state.auth.source !== LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE}>
            <div class="toolbar">
              <button
                data-auth-action="logout"
                onClick={() => {
                  void core.logoutHostedPlayerSession();
                }}
              >
                {tr(locale(), "释放玩家会话", "Release Player Session")}
              </button>
            </div>
          </Show>
        </PanelSection>
      </Show>
      <details id="viewer-diagnostics-panel" class="panel diagnostic-surface" data-viewer-surface="diagnostics">
        <summary class="panel__header diagnostic-surface__summary">
          <div class="diagnostic-surface__title">
            <div class="panel__title">{tr(locale(), "运行诊断", "Runtime Diagnostics")}</div>
            <div class="diagnostic-surface__meta">
              {tr(
                locale(),
                "执行通道、认证/会话、托管矩阵与最近事件都收在这里，避免它们继续抢占主玩法首屏。",
                "Execution lanes, auth/session truth, hosted matrix, and recent events live here so they no longer dominate the primary gameplay viewport.",
              )}
            </div>
          </div>
          <div class="badge-row">
            <For each={diagnosticsSummaryBadges()}>
              {(label) => <Badge class="badge badge--diagnostic">{label}</Badge>}
            </For>
          </div>
        </summary>
        <div class="panel__body stack">
          <RuntimeTransportAndExecutionLanes locale={locale} state={state} selectedDebugContext={() => core.selectedAgentExecutionDebugContext()} />
          <WorldDiagnosticsSection
            locale={locale}
            authSurface={authSurface}
            hostedRecoveryHint={hostedRecoveryHint}
            showRebindNotice={showRebindNotice}
            hostedActionMatrixView={hostedActionMatrixView}
            tierBadgeClass={tierBadgeClass}
            promptFeedback={promptFeedback}
            promptFeedbackDisplay={promptFeedbackDisplay}
            chatFeedback={chatFeedback}
            chatFeedbackDisplay={chatFeedbackDisplay}
          />
          <details class="diagnostic diagnostics-telemetry-disclosure" data-testid="diagnostics-director-disclosure">
            <summary>
              <span>{tr(locale(), "操作员只读密度视图 · 导演台", "Operator Visibility · Director")}</span>
              <Badge class="badge badge--diagnostic">{tr(locale(), "服务器核验", "server-gated")}</Badge>
            </summary>
            <div class="flow-top">
              <DirectorEntryCard controller={props.directorController} locale={locale} onRequest={props.onRequestDirector} />
            </div>
          </details>
        </div>
      </details>
      </div>
      </details>
    </div>
  );
}
function InteractionPanel() {
  return (
    <InteractionPanelView
      observeViewerStateRevision={observeViewerStateRevision}
      describeAgentSessionStatus={describeAgentSessionStatus}
      readAgentContextFixtureMetadata={readAgentContextFixtureMetadata}
      readAgentContextFixtureGameplay={readAgentContextFixtureGameplay}
      viewerVisualFixtureNameFromQuery={viewerVisualFixtureNameFromQuery}
      viewerTestApiEnabled={viewerTestApiEnabled}
      renderGameplayAction={renderGameplayAction}
      EmptyEntityRecoveryCard={EmptyEntityRecoveryCard}
      PanelSection={PanelSection}
      FeedbackCard={FeedbackCard}
      EventCard={EventCard}
      DiagnosticDetails={DiagnosticDetails}
      chatEntryCardClass={chatEntryCardClass}
      chatEntryTitle={chatEntryTitle}
      chatEntryMeta={chatEntryMeta}
      chatEntryMessage={chatEntryMessage}
    />
  );
}
function AppShell(props = {}) {
  observeViewerStateRevision();
  const locale = () => uiLocale();
  // #10343. Only a trusted host can opt in. Never derive this decision from
  // a query string, local storage, account state, or a successful login.
  const [mapPlayer, setMapPlayer] = createSignal(null);
  const admission = props.hostedMapEntry === true && viewerRuntimeConfig().deploymentMode === "hosted_public_join"
    ? createHostedMapAdmission({ core, config: viewerRuntimeConfig().browserGameClient, publish: setMapPlayer })
    : null;
  if (admission) {
    createEffect(() => { observeViewerStateRevision(); admission.observe(); });
    onCleanup(() => admission.dispose());
  }
  const entryPending = () => !!admission && !mapPlayer();
  const directorSession = createViewerDirectorSession({ core });
  createEffect(() => { observeViewerStateRevision(); directorSession.observeRuntime(); });
  const diagnosticsVisualFixture = () => viewerVisualFixtureNameFromQuery() === "gameplay_diagnostics_expanded";
  const starterOcGateOpen = () => shouldShowStarterOcRequiredGate(core.buildGameplaySummary(locale()));
  onMount(() => onCleanup(installViewerRouteController()));
  return (
    <div class="viewer-shell" data-viewer-shell="player-fullscreen">
      <MobileJumpRail locale={locale} tr={tr} data-viewer-overlay="navigation" />
      <GlobalViewerLocaleSwitch locale={locale} onToggleLocale={() => core.toggleViewerLocale()} />
      <SecondaryViewerNavigation locale={locale} tr={tr} />
      <LiveControlStatus state={core.state} locale={locale} tr={tr} />
      <HostedLoginGate admission={admission} required={admission ? entryPending() : undefined} />
      <Show when={!entryPending()}><StarterOcRequiredGate /></Show>
      <section
        class="panel panel--targets"
        id="viewer-targets-panel"
        data-viewer-route-panel="targets" data-viewer-overlay="targets"
        tabIndex="-1"
        data-viewer-surface="targets"
        aria-hidden={entryPending() || starterOcGateOpen() ? "true" : undefined}
        inert={entryPending() || starterOcGateOpen() ? true : undefined}
      >
        <div class="panel__header panel__header--stack">
          <div class="panel__eyebrow">{tr(locale(), "导航", "Navigate")}</div>
          <div class="panel__title">{tr(locale(), "目标", "Targets")}</div>
          <div class="panel__meta-copy">{tr(locale(), "先在「目标」中锁定对象，再进入世界舞台或指挥面板。", "Lock onto a target in Targets first, then move into the stage or command surface.")}</div>
          <a class="panel__route-close" href="#viewer-stage-panel" onClick={focusViewerAnchor}>
            {tr(locale(), "返回世界", "Back to World")}
          </a>
        </div>
        <div class="panel__body">
          <TargetsPanel />
        </div>
      </section>
      <section
        class="panel panel--stage"
        id="viewer-stage-panel"
        tabIndex="-1" data-viewer-map-layer="base"
        data-viewer-surface="stage"
        aria-hidden={entryPending() || starterOcGateOpen() ? "true" : undefined}
        inert={entryPending() || starterOcGateOpen() ? true : undefined}
      >
        <div class="panel__body panel__body--stage">
          <div class="stack">
            <Show when={diagnosticsVisualFixture()}>
              <WorldSummaryPanel directorController={directorSession.controller} onRequestDirector={directorSession.request} />
            </Show>
            <WorldStageHero />
            <Show when={props.pixelWorldReady !== false}>
              <PixelWorldHost locale={locale()} onAdmissionSurface={admission?.surface} />
            </Show>
            <Show when={!diagnosticsVisualFixture()}>
              <WorldSummaryPanel directorController={directorSession.controller} onRequestDirector={directorSession.request} />
            </Show>
            <WorldFeedSurface core={core} locale={locale} tr={tr} observeState={observeViewerStateRevision} onReloadSnapshot={() => core.reloadWorldFeedFromAuthoritativeSnapshot()} />
          </div>
        </div>
      </section>
      <section
        class="panel panel--details"
        id="viewer-details-panel"
        data-viewer-route-panel="command" data-viewer-overlay="command"
        tabIndex="-1"
        data-viewer-surface="command"
        aria-hidden={entryPending() || starterOcGateOpen() ? "true" : undefined}
        inert={entryPending() || starterOcGateOpen() ? true : undefined}
      >
        <div class="panel__header panel__header--stack command-route-chrome">
          <div class="panel__eyebrow">{tr(locale(), "指挥与核查", "Command and Inspect")}</div>
          <div class="panel__title">{tr(locale(), "交互与明细", "Interact and Inspect")}</div>
          <div class="panel__meta-copy">
            {tr(locale(), "只有锁定目标后才进入「指令」。聊天优先，提示词与对象核查继续后置。", "Enter Command only after locking a target. Chat comes first; prompt controls and raw inspection stay behind it.")}
          </div>
          <a class="panel__route-close" href="#viewer-stage-panel" onClick={focusViewerAnchor}>
            {tr(locale(), "返回世界", "Back to World")}
          </a>
        </div>
        <div class="panel__body">
          <DetailsPanel requireMapAdmission={!!admission} mapPlayer={mapPlayer()} observeViewerStateRevision={observeViewerStateRevision} InteractionPanel={InteractionPanel} EmptyEntityRecoveryCard={EmptyEntityRecoveryCard} DiagnosticDetails={DiagnosticDetails} />
        </div>
      </section>
      <DirectorSurface controller={directorSession.controller} core={core} locale={locale} />
    </div>
  );
}
export { AppShell };

let visualTestAdapter = null;
export function configureViewerVisualTest(adapter) { visualTestAdapter = adapter; }
function viewerVisualFixtureNameFromQuery() { return visualTestAdapter?.fixtureName() || null; }
function viewerTestApiEnabled() { return visualTestAdapter?.enabled() === true; }
function readAgentContextFixtureMetadata(...args) { return visualTestAdapter?.readMetadata(...args) || null; }
function readAgentContextFixtureGameplay(...args) { return visualTestAdapter?.readGameplay(...args) || null; }

export function mountViewerApp(root = document.getElementById("app"), { hostedMapEntry = viewerRuntimeConfig().hostedMapEntry === true } = {}) {
  if (!root) {
    throw new Error("viewer root #app is missing");
  }

  const initialized = core.initializeSoftwareSafeCore();
  // Keep the shell interactive; construct the world scope guard after bootstrap and fixtures.
  const [pixelWorldReady, setPixelWorldReady] = createSignal(false);
  let dispose = mount(() => <AppShell hostedMapEntry={hostedMapEntry} pixelWorldReady={pixelWorldReady()} />, root);
  core.setRenderHook(() => setViewerStateRevision((revision) => revision + 1));
  let disposed = false;
  void Promise.resolve(initialized).then(() => {
    if (disposed) return;
    const fixtureName = visualTestAdapter?.install() || null;
    if (fixtureName) root.setAttribute("data-viewer-visual-fixture", fixtureName);
    else root.removeAttribute("data-viewer-visual-fixture");
    if (visualTestAdapter) window.__OASIS7_VIEWER_FIXTURE_READY__ = true;
    setPixelWorldReady(true);
    core.requestRender();
  }).catch(() => {});

  return () => {
    disposed = true;
    core.setRenderHook(null);
    dispose();
    root.textContent = "";
  };
}
