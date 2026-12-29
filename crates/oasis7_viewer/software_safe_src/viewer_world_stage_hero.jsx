import { tr } from "./viewer_i18n.js";
import { Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge } from "./viewer_ui_primitives.jsx";
import {
  gameplayActionBlockedReasonId,
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionButtonDisabled,
  gameplayActionDetail,
  gameplayActionDisabledReason,
  gameplayActionDisplayLabel,
  gameplayActionTestId,
  gameplayStageLabel,
  gameplayStageToneClass,
} from "./viewer_gameplay_action_helpers.js";
import { focusViewerAnchor, focusViewerPanel } from "./viewer_navigation.jsx";
import { LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE } from "./software_safe_constants.js";

function uiLocale() {
  return core.state.uiLocale;
}


function clampProgressPercent(raw) {
  const numeric = Number(raw);
  if (!Number.isFinite(numeric)) {
    return null;
  }
  return Math.max(0, Math.min(100, Math.round(numeric)));
}

export function WorldStageHero(props) {
  const {
    observeViewerStateRevision,
    CalloutCard,
    EmptyEntityRecoveryCard,
    InlineHelpTip,
    ViewerEntryMenu,
    connectionStatusLabel,
    gameplayProgressLabel,
    renderGameplayAction,
  } = props;
  observeViewerStateRevision();
  const locale = () => uiLocale();
  const gameplaySummary = () => core.buildGameplaySummary(locale());
  const authSurface = () => core.buildAuthSurfaceModel();
  const presentationScale = () => core.buildWorldScaleSurface(locale()).presentationScale;
  const selectedDescriptor = () => {
    const kind = core.state.selectedKind;
    const id = core.state.selectedId;
    if (!kind || !id) {
      return null;
    }
    const rawId = `${kind}:${id}`;
    const name = String(core.state.selectedObject?.name || "").trim();
    const kindCopy = kind === "agent"
      ? tr(locale(), "行动体", "Agent")
      : kind === "location"
        ? tr(locale(), "地点", "Location")
        : tr(locale(), "对象", "Entity");
    return {
      rawId,
      kindCopy,
      displayName: name && name !== id ? name : null,
    };
  };
  const identityKindLabel = () => {
    const source = String(authSurface().source || core.state.auth.source || "").trim();
    if (!core.state.auth.available) {
      return tr(locale(), "访客 / 未登录", "Guest / Not Signed In");
    }
    if (
      source === "hosted_browser_storage"
      || source === "hosted_player_session_issue"
      || source === "hosted_account_cookie"
    ) {
      return tr(locale(), "邮箱登录身份", "Hosted Account Identity");
    }
    if (source === "local_test_api_ephemeral" || source === LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE) {
      return tr(locale(), "本地测试身份", "Local Test Identity");
    }
    if (source === "visual_fixture_projection") {
      return tr(locale(), "视觉夹具会话", "Visual Fixture Session");
    }
    const tier = String(authSurface().currentTier || "").trim();
    if (tier === "player_session") {
      return tr(locale(), "玩家会话身份", "Player Session Identity");
    }
    return tier || tr(locale(), "玩家身份", "Player Identity");
  };
  const publicKeyShort = () =>
    core.state.auth.publicKey
      ? `${String(core.state.auth.publicKey).slice(0, 12)}...`
      : "-";
  const localizeIdentitySource = (rawSource) => {
    const src = String(rawSource || "").trim();
    const labels = {
      "-": "无",
      none: "无",
      unavailable: "未启用",
      hosted_browser_storage: "托管浏览器存储",
      hosted_player_session_issue: "托管会话签发",
      hosted_account_cookie: "托管账号会话",
      local_test_api_ephemeral: "本地临时测试会话",
      [LEGACY_VIEWER_AUTH_BOOTSTRAP_SOURCE]: "本地引导身份",
      visual_fixture_projection: "视觉夹具投影",
    };
    return labels[src] || src || "无";
  };
  const localizeSessionStatus = (rawStatus) => {
    const status = String(rawStatus || "").trim();
    const labels = {
      "-": "-",
      ready: "就绪",
      bound: "已绑定",
      registered: "已注册",
      guest: "访客",
      pending: "待确认",
      unverified: "未核验",
      missing: "缺失",
    };
    return labels[status] || status || "-";
  };
  const identityDetail = () => {
    if (!core.state.auth.available) {
      return tr(
        locale(),
        "当前尚未建立玩家会话；本地测试动作会按需生成临时玩家密钥，托管公开模式才需要邮箱登录。",
        "No player session is active yet. Local test actions generate an ephemeral player key on demand; only hosted public join requires email sign-in.",
      );
    }
    const rawSession = core.state.auth.registrationStatus || core.state.auth.runtimeStatus || "-";
    return tr(
      locale(),
      [
        `玩家：${core.state.auth.playerId || "-"}`,
        `公钥：${publicKeyShort()}`,
        `会话：${localizeSessionStatus(rawSession)}`,
        `行动体：${core.state.auth.boundAgentId || "-"}`,
      ].join(" · "),
      [
        `player=${core.state.auth.playerId || "-"}`,
        `pubkey=${publicKeyShort()}`,
        `session=${rawSession}`,
        `agent=${core.state.auth.boundAgentId || "-"}`,
      ].join(" · "),
    );
  };
  const identityMeta = () => {
    const source = authSurface().source || core.state.auth.source || "-";
    if (!core.state.auth.available) {
      return tr(locale(), `来源：${localizeIdentitySource(source)}`, `source=${source}`);
    }
    const loginNote = String(source) === "hosted_browser_storage"
      || String(source) === "hosted_player_session_issue"
      || String(source) === "hosted_account_cookie"
      ? tr(locale(), "已通过托管账号会话", "hosted account session")
      : tr(locale(), "非邮箱登录账号", "not an email login account");
    return tr(
      locale(),
      `来源：${localizeIdentitySource(source)} · ${loginNote}`,
      `source=${source} · ${loginNote}`,
    );
  };
  const selectionHint = () =>
    core.state.selectedKind && core.state.selectedId
      ? tr(locale(), "指挥面板会围绕这个对象展开。", "The command surface now follows this target.")
      : tr(locale(), "先在「目标」中锁定一个行动体或地点，再进入指挥面板。", "Lock onto an agent or location in Targets before entering the command surface.");
  const stageLabel = () => gameplayStageLabel(gameplaySummary()?.stageStatus, locale());
  const progressPercent = () => clampProgressPercent(gameplaySummary()?.progressPercent);
  const nextStepCopy = () =>
    gameplaySummary()?.narrativeNextStep
    || tr(locale(), "先读世界状态，再决定是否推进、恢复或对目标发消息。", "Read the world first, then decide whether to advance, resume, or message the target.");
  const acceptedIntentTitle = () =>
    gameplaySummary()?.acceptedIntentSummary
    || tr(locale(), "先提交一条明确意图", "Commit one clear intent first");
  const acceptedIntentDetail = () =>
    gameplaySummary()?.acceptedIntentTarget
      ? tr(
        locale(),
        `当前意图正围绕 ${gameplaySummary().acceptedIntentTarget} 展开。`,
        `The current intent is centered on ${gameplaySummary().acceptedIntentTarget}.`,
      )
      : selectionHint();
  const participantEntry = () => gameplaySummary()?.participantEntry || null;
  const recommendedAction = () => {
    const action = gameplaySummary()?.recommendedAction || null;
    if (participantEntry()?.active && action?.actionId === "claim_first_agent") {
      return null;
    }
    return action;
  };
  const openCanonicalParticipantEntry = () => {
    focusViewerPanel("viewer-details-panel");
    if (typeof document !== "undefined") {
      document.getElementById("viewer-canonical-participant-entry")?.scrollIntoView?.({ block: "nearest" });
    }
  };

  return (
    <div class="stage-hero stage-hero--compact" data-stage-state={gameplaySummary()?.blockerKind || "ready"}>
      <div class="stage-hero__topline">
        <div class="stack stack--hero">
          <div class="stage-hero__eyebrow-row">
            <div class="stage-hero__eyebrow">{tr(locale(), "工业世界指挥桌", "Industrial World Command Desk")}</div>
            <InlineHelpTip
              locale={locale()}
              id="viewer-stage-scale-tip"
              label={tr(locale(), "打开表现层比例说明", "Open presentation scale guidance")}
              title={tr(locale(), "表现层说明", "Presentation Notes")}
              lines={[
                presentationScale().markerTruthNote,
                presentationScale().zoomTruthNote,
                presentationScale().softwareSafeNote,
              ]}
            />
          </div>
          <div class="stage-hero__title">
            {gameplaySummary()?.goalTitle || tr(locale(), "进入世界，先看局势，再做动作", "Read the world first, then act.")}
          </div>
          <Show when={gameplaySummary()?.personalSubjectDetail}><div class="stage-hero__lede">{gameplaySummary().personalSubjectDetail}</div></Show>
          <div class="stage-hero__lede">
            {gameplaySummary()?.nextStepHint
              || gameplaySummary()?.objective
              || tr(
                locale(),
                "这张入口页优先保留世界、目标和关键动作；高级诊断与治理能力按需展开。",
                "This entry keeps the world, objective, and primary actions in front. Advanced diagnostics and governance stay on demand.",
            )}
          </div>
        </div>
        <ViewerEntryMenu />
      </div>
      <Show when={selectedDescriptor()}>
        {(selected) => (
          <div class="badge-row stage-hero__selection">
            <Badge class="badge badge--accent">{tr(locale(), "当前选择", "Current Selection")}</Badge>
            <Show when={selected().displayName}>
              {(name) => <Badge class="badge badge--good">{`${name()} · ${selected().kindCopy}`}</Badge>}
            </Show>
            <Badge>{selected().rawId}</Badge>
            <a
              class="stage-hero__selection-action"
              href="#viewer-details-panel"
              onClick={focusViewerAnchor}
            >
              {tr(locale(), "去指挥 →", "Command →")}
            </a>
          </div>
        )}
      </Show>
      <div class="hero-focus-grid hero-focus-grid--compact">
        <div class="hero-focus-card">
          <div class="hero-focus-card__label">{tr(locale(), "局势", "Situation")}</div>
          <div class={gameplayStageToneClass(gameplaySummary()?.stageStatus)}>
            {stageLabel()}
          </div>
          <div class="hero-focus-card__detail">{gameplayProgressLabel(gameplaySummary()?.progressPercent, locale())}</div>
          <Show when={gameplaySummary()?.blockerLabel}>
            <div class="hero-focus-card__detail" data-testid="stage-hero-blocker-status" data-blocker-kind={gameplaySummary()?.blockerKind || ""}>
              {`${tr(locale(), "阻塞：", "Blocker: ")}${gameplaySummary().blockerLabel}${gameplaySummary()?.blockerDetail ? ` · ${gameplaySummary().blockerDetail}` : ""}`}
            </div>
          </Show>
          <Show when={progressPercent() !== null}>
            <div
              class="gameplay-progress-meter"
              role="progressbar"
              aria-label={tr(locale(), "阶段进度", "Stage progress")}
              aria-valuemin="0"
              aria-valuemax="100"
              aria-valuenow={progressPercent()}
            >
              <div class="gameplay-progress-meter__fill" style={{ width: `${progressPercent()}%` }} />
            </div>
          </Show>
        </div>
        <div class="hero-focus-card">
          <div class="hero-focus-card__label">{tr(locale(), "已接受意图", "Accepted Intent")}</div>
          <div class="hero-focus-card__value hero-focus-card__value--body">{acceptedIntentTitle()}</div>
          <div class="hero-focus-card__detail">{acceptedIntentDetail()}</div>
        </div>
        <div
          class="hero-focus-card hero-focus-card--next-step"
          data-testid="viewer-next-step-card"
          data-participant-entry-state={participantEntry()?.state || undefined}
        >
          <div class="hero-focus-card__label">{tr(locale(), "下一步", "Next Step")}</div>
          <div class="hero-focus-card__value hero-focus-card__value--body">{nextStepCopy()}</div>
          <Show when={participantEntry()?.active}>
            <div class="hero-focus-card__detail">
              <Badge class={participantEntry().state === "rejected" ? "badge badge--warn" : "badge badge--accent"}>
                {participantEntry().label}
              </Badge>
            </div>
            <div class="toolbar">
              <button
                type="button"
                class="route-handoff-btn route-handoff-btn--primary"
                data-testid="stage-hero-canonical-entry-cta"
                onClick={openCanonicalParticipantEntry}
              >
                {participantEntry().ctaLabel}
              </button>
            </div>
          </Show>
        </div>
        <div class="hero-focus-card" data-testid="viewer-identity-card">
          <div class="hero-focus-card__label">{tr(locale(), "当前身份", "Current Identity")}</div>
          <div class="hero-focus-card__value hero-focus-card__value--body">{identityKindLabel()}</div>
          <div class="hero-focus-card__detail">{identityDetail()}</div>
          <div class="hero-focus-card__detail">{identityMeta()}</div>
        </div>
      </div>
      <Show when={recommendedAction()}>
        {(action) => (
          <div class="stage-hero__secondary-action" data-hero-secondary-action="true">
            <CalloutCard
              title={tr(locale(), "推荐动作", "Recommended Action")}
              badge={tr(
                locale(),
                ({
                  claim_first_agent: "首次认领",
                  claim_starter_oc: "新手资金",
                  claim_agent: "认领",
                  request_snapshot: "快照刷新",
                  step: "单步推进",
                  play: "实时推进",
                  pause: "暂停推进",
                  agent_chat: "对话指令",
                  reprioritize: "目标重排",
                  gameplay_action: "玩法动作",
                })[action().executeKind] || "就绪",
                action().executeKind || "ready",
              )}
              badgeClass="badge badge--good"
            >
              <div class="feedback-summary">
                {action().label || action().actionId || tr(locale(), "当前存在一条更合适的推进动作。", "One action is currently the best next move.")}
              </div>
              <div
                class="feedback-detail"
                id={gameplayActionDisabledReason(action(), gameplaySummary(), locale()) ? gameplayActionBlockedReasonId(action()) : undefined}
              >
                {gameplayActionDisabledReason(action(), gameplaySummary(), locale())
                  || gameplayActionDetail(action(), gameplaySummary(), locale())}
              </div>
              <div class="toolbar" aria-label={tr(locale(), "下一步动作", "Next Move action")}>
                <button
                  type="button"
                  data-testid={gameplayActionTestId(action(), "recommended")}
                  class={gameplayActionButtonClass(action())}
                  aria-busy={gameplayActionButtonBusyAttrs(action())}
                  disabled={gameplayActionButtonDisabled(action(), gameplaySummary(), locale())}
                  aria-describedby={gameplayActionDisabledReason(action(), gameplaySummary(), locale()) ? gameplayActionBlockedReasonId(action()) : undefined}
                  onClick={() => renderGameplayAction(action())}
                >
                  {gameplayActionDisplayLabel(action(), locale())}
                </button>
              </div>
            </CalloutCard>
          </div>
        )}
      </Show>
      <Show when={gameplaySummary()?.blockerKind === "runtime_snapshot_empty_entities"}>
        <EmptyEntityRecoveryCard
          locale={locale()}
          gameplay={gameplaySummary}
          title={tr(locale(), "恢复世界快照", "Recover World Snapshot")}
        />
      </Show>
      <div class="stage-hero__mobile-shortcuts" aria-label={tr(locale(), "移动端快速入口", "Mobile quick actions")}>
        <a class="mobile-rail__link" href="#viewer-targets-panel" onClick={focusViewerAnchor}>{tr(locale(), "选择目标", "Select Target")}</a>
        <a class="mobile-rail__link" href="#viewer-details-panel" onClick={focusViewerAnchor}>{tr(locale(), "进入指挥", "Command")}</a>
      </div>
      <Show when={core.state.connectionStatus !== "connected"}>
        <CalloutCard
          title={tr(locale(), "世界连接需要注意", "World Connection Needs Attention")}
          badge={connectionStatusLabel(core.state.connectionStatus, locale())}
          badgeClass={core.connectionBadgeClass()}
          variant="warn"
        >
          <div class="feedback-summary">
            {tr(
              locale(),
              "首屏优先展示世界与目标；只有连接异常时，才把连接状态抬到这里提示你。",
              "This entry keeps the world and target first, and only elevates connection status when it needs attention.",
            )}
          </div>
        </CalloutCard>
      </Show>
    </div>
  );
}
