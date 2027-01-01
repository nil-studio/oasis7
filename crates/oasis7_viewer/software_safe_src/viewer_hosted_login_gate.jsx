import { localeCode, tr } from "./viewer_i18n.js";
import { localizeAuthNoticeText } from "./viewer_auth_notice_i18n.js";
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { LocalGameGate } from "./viewer_local_gate.jsx";
import * as core from "./domain_models/viewer_state_selectors.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { HostedTestLoginOptIn } from "./viewer_hosted_test_login_view.jsx";
import { PasskeyAccountSurface, hostedAccountGateCopy } from "./viewer_passkey_account_surface.jsx";
import { keepFocusInDialog } from "./viewer_modal_focus.js";
import { isHostedPublicJoinDeploymentMode } from "./software_safe_constants.js";
import {
  gameplayActionDisabledReason,
} from "./viewer_gameplay_action_helpers.js";
import { pixelWorldBlockerPresentation } from "./pixel_world_presentation.js";
import { ensureSafeAlternativeStyles } from "./safe_alternative_styles.js";

function uiLocale() {
  return core.state.uiLocale;
}

export function HostedLoginForm(props) {
  return <PasskeyAccountSurface
    gateLocale={props.gateLocale}
    locale={localeCode(props.locale ?? uiLocale())}
    onAccountState={props.onAccountState}
    onJoinWorld={(account, options) => core.joinHostedAccountWorld(account, options)}
    onV2Detected={() => core.disableLegacyHostedSession()}
    onSessionInvalidated={() => core.invalidateHostedAccountSession()} />;
}

export function shouldShowHostedLoginGate() {
  return !core.state.auth.available
    && isHostedPublicJoinDeploymentMode(core.state.hostedAccess?.deployment_mode);
}

function focusableElements(root) {
  return [...root.querySelectorAll(
    [
      "a[href], summary",
      "button:not([disabled])",
      "input:not([disabled])",
      "select:not([disabled])",
      "textarea:not([disabled])",
      "[tabindex]:not([tabindex='-1'])",
    ].join(","),
  )].filter((element) => !element.closest("[hidden], [inert]") && !element.hasAttribute("aria-hidden") && (!element.closest("details:not([open])") || element.tagName === "SUMMARY"));
}

function globalControlFocusables() {
  if (typeof document === "undefined") {
    return [];
  }
  return [...document.querySelectorAll("[data-viewer-global-control] button:not([disabled])")]
    .filter((element) => !element.closest("[hidden], [inert]") && !element.hasAttribute("aria-hidden"));
}

function trapDialogFocus(event) {
  const dialogRef = event.currentTarget;
  if (event.key !== "Tab" || !dialogRef) {
    return;
  }
  const dialogFocusables = focusableElements(dialogRef);
  const globals = globalControlFocusables();
  if (dialogFocusables.length === 0) {
    event.preventDefault();
    (globals[0] || dialogRef).focus();
  }
  const firstDialog = dialogFocusables[0];
  const lastDialog = dialogFocusables[dialogFocusables.length - 1];
  if (event.shiftKey && document.activeElement === firstDialog) {
    event.preventDefault();
    (globals[globals.length - 1] || lastDialog).focus();
  } else if (!event.shiftKey && document.activeElement === lastDialog) {
    event.preventDefault();
    (globals[0] || firstDialog).focus();
  }
}

export function HostedLoginGate(props) {
  return <Show when={props.admissionRequired ?? shouldShowHostedLoginGate()}>
    {/* Adapter #10343. Only a host with world-authorized admission can select this path. */}
    <Show keyed when={typeof props.requestAdmission === "function" && props.requestAdmission}
      fallback={<AccountDialog />}>
      {admit => <LocalGameGate requestAdmission={admit} openAccount={props.openAccount} onKeyDown={trapDialogFocus}
        mapConfig={props.mapConfig} locale={localeCode(uiLocale())}
        onV2Detected={() => core.disableLegacyHostedSession()}
        onSessionInvalidated={() => core.invalidateHostedAccountSession()} />}
    </Show>
  </Show>;
}

function isLegacyBootstrapAuthError(error) {
  return error === "viewer auth bootstrap is unavailable"
    || error === "viewer auth bootstrap is incomplete";
}

function AccountDialog() {
  const [accountGateState, setAccountGateState] = createSignal({ signedIn: false, phase: "probing" });
  const effectiveGateState = () => {
    const current = accountGateState();
    if (current?.signedIn) return current;
    if (current?.phase === "anonymous" && core.state.auth.source === "hosted_account_cookie"
      && Boolean(core.state.auth.error || core.state.auth.revokeReason)) {
      return { ...current, phase: "session_expired" };
    }
    return current;
  };
  const accountCopy = () => hostedAccountGateCopy(effectiveGateState(), uiLocale());
  const locale = () => uiLocale();
  const gateAuthNotice = () => {
    if (accountCopy().phase === "probing" && core.state.auth.source !== "hosted_account_cookie") {
      return "";
    }
    if (core.state.auth.rebindNotice) return core.state.auth.rebindNotice;
    return isLegacyBootstrapAuthError(core.state.auth.error) ? "" : (core.state.auth.error || "");
  };
  const gateAuthNoticeIsError = () => Boolean(!core.state.auth.rebindNotice && core.state.auth.error && !isLegacyBootstrapAuthError(core.state.auth.error));
  let dialogRef;
  let previousFocus = null;
  let releaseFocusGuard = () => {};

  onMount(() => {
    previousFocus = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    releaseFocusGuard = keepFocusInDialog(() => dialogRef);
    queueMicrotask(() => {
      const firstFocusable = dialogRef ? focusableElements(dialogRef)[0] : null;
      (firstFocusable || dialogRef)?.focus();
    });
  });

  onCleanup(() => {
    releaseFocusGuard();
    if (previousFocus && document.contains(previousFocus)) {
      previousFocus.focus();
    }
  });

  return (
      <div
        class="auth-gate"
        data-viewer-fixture-state="hosted_login_gate"
        data-auth-gate-phase={accountCopy().phase}
        aria-busy={accountCopy().phase === "probing" ? "true" : "false"}
        role="dialog"
        aria-modal="true"
        aria-labelledby="hosted-login-gate-title"
        tabIndex="-1"
        ref={dialogRef}
        onKeyDown={trapDialogFocus}
      >
        <div class="auth-gate__dialog">
          <div class="auth-gate__header">
            <div>
              <div class="panel__eyebrow">{tr(locale(), "欢迎来到 Oasis7", "Welcome to Oasis7")}</div>
              <h1 id="hosted-login-gate-title" class="auth-gate__title">
                {accountCopy().title}
              </h1>
            </div>
            <Badge class={accountCopy().badgeTone === "neutral" ? "badge" : "badge badge--warn"}>{accountCopy().badge}</Badge>
          </div>
          <div class="feedback-summary">{accountCopy().summary}</div>
          <HostedLoginForm
            locale={locale()}
            gateLocale={localeCode(locale())}
            onAccountState={state => setAccountGateState(state || { signedIn: false, phase: "anonymous" })}
          />
          <HostedTestLoginOptIn core={core} locale={locale} tr={tr} />
          <Show when={gateAuthNotice()}>
            <div role={gateAuthNoticeIsError() ? "alert" : "status"} data-testid="hosted-login-gate-notice">
              <EmptyState>{localizeAuthNoticeText(gateAuthNotice(), locale())}</EmptyState>
            </div>
          </Show>
        </div>
      </div>
  );
}

export function EmptyEntityRecoveryCard(props) {
  const { CalloutCard } = props;
  const locale = () => props.locale ?? uiLocale();
  const gameplay = () => (typeof props.gameplay === "function" ? props.gameplay() : props.gameplay);
  const blockerPresentation = () => pixelWorldBlockerPresentation(gameplay()?.blockerKind, locale());
  const firstAgentClaimAction = () =>
    (gameplay()?.availableActions || []).find((action) => action.actionId === "claim_first_agent");
  const firstAgentClaimDisabledReason = () =>
    gameplayActionDisabledReason(firstAgentClaimAction(), gameplay(), locale());

  return (
    <CalloutCard
      class="empty-entity-recovery"
      kind="empty_world_recovery"
      title={props.title ?? tr(locale(), "认领第一个 Agent", "Claim Your First Agent")}
      badge={blockerPresentation().label}
      badgeClass={firstAgentClaimAction() && !firstAgentClaimDisabledReason() ? "badge badge--good" : "badge badge--warn"}
      variant={firstAgentClaimAction() && !firstAgentClaimDisabledReason() ? null : "warn"}
    >
      <div class="feedback-summary">
        {firstAgentClaimDisabledReason() || blockerPresentation().reason}
      </div>
      <div class="feedback-detail">{gameplay()?.nextStepHint || blockerPresentation().nextAction}</div>
      <Show when={gameplay()?.entityCounts}>
        <div class="badge-row">
          <Badge>{tr(locale(), `行动体 ${gameplay().entityCounts.agents}`, `Agents: ${gameplay().entityCounts.agents}`)}</Badge>
          <Badge>{tr(locale(), `地点 ${gameplay().entityCounts.locations}`, `Locations: ${gameplay().entityCounts.locations}`)}</Badge>
        </div>
      </Show>
      <div class="feedback-detail">
        {firstAgentClaimAction()
          ? tr(
              locale(),
              "认领提交后等待链上提交与快照同步；同步完成后第一个 Agent 会出现在世界里。",
              "After submitting the claim, wait for chain submission and snapshot sync; the first Agent appears once the committed world updates.",
            )
          : tr(
              locale(),
              "如果页面仍提供“刷新快照”动作，先从当前入口重拉一次；如果数量仍然是 0，就需要修复或重启运行时世界引导流程。",
              "If the page still exposes a refresh action, pull a fresh snapshot from the current entry first. If the counts stay at 0, repair or restart the runtime world bootstrap.",
            )}
      </div>
    </CalloutCard>
  );
}

export function ViewerEntryMenu(props) {
  ensureSafeAlternativeStyles();
  const { buildViewerEntryUrls } = props;
  const locale = () => uiLocale();
  const viewerEntryUrls = () => buildViewerEntryUrls(locale());
  let detailsRef;
  let summaryRef;

  onMount(() => {
    if (typeof document === "undefined") return;
    const handlePointerDown = (event) => {
      if (!detailsRef?.open) return;
      const targetNode = event.target;
      if (targetNode instanceof Node && !detailsRef.contains(targetNode)) {
        detailsRef.open = false;
      }
    };
    document.addEventListener("pointerdown", handlePointerDown);
    onCleanup(() => document.removeEventListener("pointerdown", handlePointerDown));
  });

  return (
    <details
      class="entry-menu"
      ref={detailsRef}
      onKeyDown={(event) => {
        if (event.key === "Escape" && detailsRef?.open) {
          event.preventDefault();
          event.stopPropagation();
          detailsRef.open = false;
          summaryRef?.focus?.();
        }
      }}
    >
      <summary class="entry-menu__toggle" ref={summaryRef}>{tr(locale(), "入口", "Entry")}</summary>
      <div class="entry-menu__panel stack">
        <div>
          <div class="panel__title panel__title--spaced">
            {tr(locale(), "语言与账号入口", "Language and Account Entry")}
          </div>
          <div class="feedback-detail">
            {tr(
              locale(),
              "主玩法继续留在当前页面；在这里切换语言或管理账号安全。",
              "Primary gameplay stays on this page. Change language or manage account security here.",
            )}
          </div>
        </div>
        <div class="toolbar">
          <button
            data-locale="zh"
            disabled={locale() === "zh"}
            onClick={() => core.setViewerLocale("zh")}
          >
            中文
          </button>
          <button
            data-locale="en"
            disabled={locale() === "en"}
            onClick={() => core.setViewerLocale("en")}
          >
            English
          </button>
        </div>
        <div class="badge-row">
          <Badge>{tr(locale(), "当前语言：简体中文", "Language: English")}</Badge>
        </div>
        <div class="feedback-detail">{viewerEntryUrls().softwareSafeUrl}</div>
        <Show when={isHostedPublicJoinDeploymentMode(core.state.hostedAccess?.deployment_mode) && core.state.auth.available}>
          <details aria-label={tr(locale(), "账号与安全", "Account and Security")}>
            <summary>{tr(locale(), "账号与安全", "Account and Security")}</summary>
            <div class="entry-menu__account-scroll"><HostedLoginForm locale={locale()} onAccountState={(next) => core.syncHostedAccountSignInIntent(next)} /></div>
          </details>
        </Show>
      </div>
    </details>
  );
}
