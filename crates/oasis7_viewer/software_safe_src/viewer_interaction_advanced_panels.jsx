import { localeCode, tr } from "./viewer_i18n.js";
import { createEffect, createSignal, Show } from "solid-js";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { isHostedPublicJoinDeploymentMode } from "./software_safe_constants.js";

export function localizeAssetPolicyToken(rawValue, locale) {
  const value = String(rawValue || "").trim();
  if (!value || value === "-") {
    return tr(locale, "未配置", "Unset");
  }
  const normalized = value.toLowerCase();
  if (normalized === "preview_only") return tr(locale, "仅预览", "Preview only");
  if (normalized === "blocked" || normalized === "restricted") return tr(locale, "受限", "Blocked");
  if (normalized === "disabled" || normalized === "unavailable") return tr(locale, "未开放", "Unavailable");
  if (normalized === "enabled" || normalized === "available") return tr(locale, "已开放", "Available");
  if (normalized === "strong_auth" || normalized === "backend_approval" || normalized === "strong_auth_required") {
    return tr(locale, "强认证审批", "Strong auth required");
  }
  if (normalized === "player_session" || normalized === "player_session_required") {
    return tr(locale, "需玩家会话", "Player session");
  }
  if (normalized === "guest_only" || normalized === "unauthenticated") {
    return tr(locale, "访客受限", "Sign-in required");
  }
  return value.replace(/_/g, " ");
}

export function InteractionAdvancedPanels(props) {
  const {
    locale,
    PanelSection,
    FeedbackCard,
    promptVersionState,
    promptOverridesVisible,
    promptSettingsSummary,
    canControlSelectedAgent,
    promptSettingsButtonLabel,
    promptControlsEnabled,
    promptControlDisabledReason,
    authSurface,
    promptFeedback,
    promptFeedbackDisplay,
    promptRecoveryRequired,
    mainTokenTransferCapability,
    assetLaneStatusText,
    mainTokenTransferPolicy,
    assetLaneDetail,
  } = props;

  const [draftDirty, setDraftDirty] = createSignal(Boolean(core.state.promptDraft.dirty));
  const [draftRevision, setDraftRevision] = createSignal(0);
  const [showApprovalCode, setShowApprovalCode] = createSignal(false);
  const [confirmPromptRollback, setConfirmPromptRollback] = createSignal(false);
  let lastRollbackContextKey;

  createEffect(() => {
    const ver = promptVersionState().currentVersion;
    const sel = core.state.selectedId;
    const nextRollbackKey = `${sel ?? ""}::${ver ?? ""}`;
    if (lastRollbackContextKey !== undefined && nextRollbackKey !== lastRollbackContextKey) {
      setConfirmPromptRollback(false);
    }
    lastRollbackContextKey = nextRollbackKey;
    const isCoreDirty = Boolean(core.state.promptDraft.dirty);
    setDraftDirty(isCoreDirty);
    if (!isCoreDirty) {
      setDraftRevision((rev) => rev + 1);
    }
  });

  const markPromptDraftDirty = () => {
    core.updatePromptDraftIntent({ dirty: true });
    if (!draftDirty()) {
      setDraftDirty(true);
    }
  };

  const resetPromptDraft = () => {
    const previousChatDirty = core.selectChatDraft().dirty;
    core.syncAgentInteractionDrafts(true);
    core.updateChatDraftIntent({ dirty: previousChatDirty });
    setDraftDirty(false);
    setConfirmPromptRollback(false);
    setDraftRevision((rev) => rev + 1);
    core.requestRender();
  };

  const promptSummaryBadge = () => {
    const ver = promptVersionState().currentVersion;
    if (draftDirty()) {
      return tr(locale(), `v${ver} · 草稿未应用`, `v${ver} · Unsaved`);
    }
    return `v${ver}`;
  };

  return (
    <>
      <details class="diagnostic command-surface__advanced-details">
        <summary class="diagnostic-summary-row">
          <span>{tr(locale(), "高级提示词设置", "Advanced Prompt Settings")}</span>
          <span
            class={`badge ${draftDirty() ? "badge--warn" : "badge--diagnostic"} diagnostic-summary-row__pill`}
            data-testid="advanced-prompt-summary-pill"
          >
            {promptSummaryBadge()}
          </span>
        </summary>
        <PanelSection class="command-surface__advanced-panel" title={tr(locale(), "高级控制", "Advanced Controls")}>
          <div class="badge-row">
            <Badge>{tr(locale(), `生效版本 v${promptVersionState().currentVersion}`, `Active v${promptVersionState().currentVersion}`)}</Badge>
            <Badge>{tr(locale(), `回滚目标 v${promptVersionState().nextRollbackTargetVersion}`, `Rollback target v${promptVersionState().nextRollbackTargetVersion}`)}</Badge>
            <Show when={promptVersionState().restoredFromVersion != null}>
              <Badge>{tr(locale(), `恢复自 v${promptVersionState().restoredFromVersion}`, `Restored from v${promptVersionState().restoredFromVersion}`)}</Badge>
            </Show>
            <Badge class={promptOverridesVisible() ? "badge badge--good" : "badge"}>
              {promptOverridesVisible()
                ? tr(locale(), "已展开", "Expanded")
                : tr(locale(), "默认收起", "Folded by default")}
            </Badge>
            <Show when={!core.isLocaleZh(locale())}>
              <span class="sr-only" data-testid="prompt-override-state-token">
                {promptOverridesVisible() ? "state=expanded" : "state=hidden_by_default"}
              </span>
            </Show>
            <Show when={draftDirty()}>
              <Badge class="badge badge--warn">{tr(locale(), "草稿未应用", "Unsaved draft")}</Badge>
            </Show>
          </div>
          <Show when={!promptOverridesVisible()}>
            <div class="feedback-detail">{promptSettingsSummary()}</div>
          </Show>
          <div class="toolbar">
            <button
              type="button"
              data-prompt-visibility-toggle="1"
              aria-expanded={promptOverridesVisible() ? "true" : "false"}
              disabled={!canControlSelectedAgent()}
              onClick={() => core.togglePromptOverridesVisible()}
            >
              {promptSettingsButtonLabel()}
            </button>
          </div>
        </PanelSection>
        <Show when={promptOverridesVisible()}>
          <PanelSection class="command-surface__prompt-panel" title={tr(locale(), "提示词覆盖", "Prompt Overrides")}>
            <div class="feedback-detail">
              {[promptVersionState().summary, promptVersionState().detail].filter(Boolean).join(" ")}
            </div>
            <Show when={!promptControlsEnabled()}>
              <div class="feedback-detail" data-prompt-readiness="blocked" role="status" aria-live="polite">{promptControlDisabledReason()}</div>
            </Show>
            <Show when={draftDirty()}>
              <div class="command-surface__prompt-dirty-bar" data-testid="prompt-dirty-banner" role="status" aria-live="polite">
                <Badge class="badge badge--warn">{tr(locale(), "未应用草稿修改", "Unsaved Draft Edits")}</Badge>
                <span class="command-surface__prompt-dirty-copy">
                  {tr(locale(), "本地编辑尚未提交到世界运行时；可先预览效果或一键恢复当前生效配置。", "Local edits have not been applied to the world runtime yet; preview first or restore the active profile.")}
                </span>
                <button
                  type="button"
                  class="secondary command-surface__prompt-reset"
                  data-testid="prompt-reset-draft"
                  onClick={resetPromptDraft}
                >
                  {tr(locale(), "重置草稿", "Reset Draft")}
                </button>
              </div>
            </Show>
            <Show
              when={
                authSurface().capabilities.prompt_control.enabled
                && isHostedPublicJoinDeploymentMode(core.state.hostedAccess?.deployment_mode)
              }
            >
              <div class="field">
                <div class="toolbar">
                  <label for="strong-auth-approval-code">{tr(locale(), "后端审批码", "Backend Approval Code")}</label>
                  <button
                    type="button"
                    class="secondary"
                    data-testid="toggle-strong-auth-code-visibility"
                    aria-pressed={showApprovalCode() ? "true" : "false"}
                    onClick={() => setShowApprovalCode((v) => !v)}
                  >
                    {showApprovalCode() ? tr(locale(), "隐藏审批码", "Hide code") : tr(locale(), "显示审批码", "Show code")}
                  </button>
                </div>
                <input
                  id="strong-auth-approval-code"
                  type={showApprovalCode() ? "text" : "password"}
                  autocomplete="off"
                  value={core.state.strongAuth.approvalCode || ""}
                  onInput={(event) => {
                    core.updateStrongAuthApprovalCodeIntent(event.currentTarget.value);
                  }}
                />
              </div>
            </Show>
            <div class="field">
              <label for="prompt-system">{tr(locale(), "系统提示词覆盖", "System Prompt Override")}</label>
              <textarea
                id="prompt-system"
                rows="3"
                disabled={!promptControlsEnabled()}
                value={(draftRevision(), core.state.promptDraft.systemPrompt)}
                onInput={(event) => {
                  core.updatePromptDraftIntent({ systemPrompt: event.currentTarget.value });
                  markPromptDraftDirty();
                }}
              />
            </div>
            <div class="field">
              <label for="prompt-short">{tr(locale(), "短期目标覆盖", "Short-Term Goal Override")}</label>
              <textarea
                id="prompt-short"
                rows="2"
                disabled={!promptControlsEnabled()}
                value={(draftRevision(), core.state.promptDraft.shortTermGoal)}
                onInput={(event) => {
                  core.updatePromptDraftIntent({ shortTermGoal: event.currentTarget.value });
                  markPromptDraftDirty();
                }}
              />
            </div>
            <div class="field">
              <label for="prompt-long">{tr(locale(), "长期目标覆盖", "Long-Term Goal Override")}</label>
              <textarea
                id="prompt-long"
                rows="2"
                disabled={!promptControlsEnabled()}
                value={(draftRevision(), core.state.promptDraft.longTermGoal)}
                onInput={(event) => {
                  core.updatePromptDraftIntent({ longTermGoal: event.currentTarget.value });
                  markPromptDraftDirty();
                }}
              />
            </div>
            <div class="toolbar">
              <button
                type="button"
                data-prompt-action="preview"
                disabled={!promptControlsEnabled()}
                onClick={() => core.sendPromptControl("preview", null)}
              >
                {tr(locale(), "预览提示词", "Preview Prompt")}
              </button>
              <button
                type="button"
                data-prompt-action="apply"
                disabled={!promptControlsEnabled()}
                onClick={() => core.sendPromptControl("apply", null)}
              >
                {tr(locale(), "应用提示词", "Apply Prompt")}
              </button>
            </div>
            <div class="toolbar command-surface__rollback-actions">
              <div class="field field--inline-flex">
                <label for="prompt-rollback-version">{tr(locale(), "下一次回滚目标版本", "Next Rollback Target Version")}</label>
                <input
                  id="prompt-rollback-version"
                  type="number"
                  min="0"
                  step="1"
                  disabled={!promptControlsEnabled()}
                  value={(draftRevision(), Number(core.state.promptDraft.rollbackTargetVersion || 0))}
                  onInput={(event) => {
                    setConfirmPromptRollback(false);
                    core.updatePromptDraftIntent({ rollbackTargetVersion: event.currentTarget.value });
                    core.requestRender();
                  }}
                />
              </div>
              <Show
                when={confirmPromptRollback()}
                fallback={
                  <button
                    type="button"
                    data-prompt-action="rollback"
                    disabled={!promptControlsEnabled()}
                    onClick={() => setConfirmPromptRollback(true)}
                  >
                    {tr(locale(), "回滚提示词", "Rollback Prompt")}
                  </button>
                }
              >
                <button
                  type="button"
                  data-testid="prompt-confirm-rollback"
                  data-prompt-action="confirm-rollback"
                  disabled={!promptControlsEnabled()}
                  onClick={() => {
                    setConfirmPromptRollback(false);
                    core.sendPromptControl("rollback", {
                      toVersion: Number(core.state.promptDraft.rollbackTargetVersion || 0),
                    });
                  }}
                >
                  {tr(locale(), "确认回滚", "Confirm Rollback")}
                </button>
                <button
                  type="button"
                  class="secondary"
                  data-testid="prompt-cancel-rollback"
                  onClick={() => setConfirmPromptRollback(false)}
                >
                  {tr(locale(), "取消", "Cancel")}
                </button>
              </Show>
            </div>
            <Show when={promptFeedback()}>
              {(feedback) => <FeedbackCard feedback={feedback()} display={promptFeedbackDisplay()} />}
            </Show>
            <Show when={promptRecoveryRequired()}>
              <div class="toolbar" data-prompt-recovery="binding">
                <button type="button" data-testid="prompt-recovery-cta" data-prompt-recovery-action="refresh-binding" onClick={() => void core.refreshPromptControlBinding()}>
                  {tr(locale(), "刷新权限与 Agent 绑定", "Refresh authority and Agent binding")}
                </button>
              </div>
            </Show>
            <Show when={core.state.strongAuth.lastGrantActionId}>
              {(() => {
                const formatGrantExpiry = (rawMs, activeLocale) => {
                  const ms = Number(rawMs);
                  if (!Number.isFinite(ms) || ms <= 0) return "-";
                  try {
                    return new Intl.DateTimeFormat(localeCode(activeLocale) === "zh" ? "zh-CN" : "en-US", {
                      year: "numeric",
                      month: "short",
                      day: "2-digit",
                      hour: "2-digit",
                      minute: "2-digit",
                      timeZone: "UTC",
                      timeZoneName: "short",
                    }).format(new Date(ms));
                  } catch {
                    return new Date(ms).toISOString();
                  }
                };
                return (
                  <div role="status" data-testid="strong-auth-grant-status">
                    <EmptyState>
                      {tr(
                        locale(),
                        `最近授权动作：${core.state.strongAuth.lastGrantActionId} · 有效期至：${formatGrantExpiry(core.state.strongAuth.lastGrantExpiresAtUnixMs, locale())}`,
                        `Last grant: ${core.state.strongAuth.lastGrantActionId} · Expires at: ${formatGrantExpiry(core.state.strongAuth.lastGrantExpiresAtUnixMs, locale())}`,
                      )}
                    </EmptyState>
                  </div>
                );
              })()}
            </Show>
            <Show when={core.state.strongAuth.lastGrantError}>
              <div role="alert" data-testid="strong-auth-grant-error">
                <EmptyState class="empty--danger">{core.state.strongAuth.lastGrantError}</EmptyState>
              </div>
            </Show>
          </PanelSection>
        </Show>
      </details>
      <details class="diagnostic command-surface__asset-details">
        <summary class="diagnostic-summary-row">
          <span>{tr(locale(), "资产 / 治理通道", "Asset / Governance Lane")}</span>
          <span
            class={`badge ${mainTokenTransferCapability().enabled ? "badge--good" : "badge--diagnostic"} diagnostic-summary-row__pill`}
            data-testid="asset-lane-summary-pill"
          >
            {assetLaneStatusText()}
          </span>
        </summary>
        <PanelSection class="command-surface__asset-panel" title={tr(locale(), "后置能力", "Deferred Surface")}>
          <div class="badge-row">
            <Badge class={mainTokenTransferCapability().enabled ? "badge badge--good" : "badge badge--warn"}>
              {tr(locale(), `主代币转账: ${assetLaneStatusText()}`, `Main token transfer: ${assetLaneStatusText()}`)}
            </Badge>
            <Badge>
              {tr(
                locale(),
                `认证要求: ${localizeAssetPolicyToken(mainTokenTransferPolicy()?.required_auth, locale())}`,
                `Auth: ${localizeAssetPolicyToken(mainTokenTransferPolicy()?.required_auth, locale())}`,
              )}
            </Badge>
            <Badge>
              {tr(
                locale(),
                `开放状态: ${localizeAssetPolicyToken(mainTokenTransferPolicy()?.availability, locale())}`,
                `Availability: ${localizeAssetPolicyToken(mainTokenTransferPolicy()?.availability, locale())}`,
              )}
            </Badge>
          </div>
          <div class="feedback-detail">{assetLaneDetail()}</div>
          <Show when={mainTokenTransferPolicy()?.reason}>
            <div class="feedback-detail">{mainTokenTransferPolicy().reason}</div>
          </Show>
        </PanelSection>
      </details>
    </>
  );
}
