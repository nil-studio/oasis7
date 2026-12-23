import { createEffect, createSignal, onCleanup, onMount, Show } from "solid-js";
import { LocalGameGate } from "./viewer_local_gate.jsx";
import { createTrialFlow, FirstIronTrial } from "./viewer_first_iron_trial.jsx";
import * as core from "./legacy_core.js";
import { Badge, EmptyState } from "./viewer_ui_primitives.jsx";
import { HostedTestLoginOptIn, shouldShowHostedTestLogin } from "./viewer_hosted_test_login_view.jsx";
import { PasskeyAccountSurface, hostedAccountGateCopy } from "./viewer_passkey_account_surface.jsx";
import { keepFocusInDialog } from "./viewer_modal_focus.js";
import { isHostedPublicJoinDeploymentMode } from "./software_safe_constants.js";
import {
  gameplayActionButtonBusyAttrs,
  gameplayActionButtonClass,
  gameplayActionButtonDisabled,
  gameplayActionDisabledReason,
  gameplayActionDisplayLabel,
  gameplayActionTestId,
} from "./viewer_gameplay_action_helpers.js";
import { pixelWorldBlockerPresentation } from "./pixel_world_presentation.js";

function uiLocale() {
  return core.state.uiLocale;
}

function tr(locale, zh, en) {
  return core.isLocaleZh(locale) ? zh : en;
}

function localeCode(locale) {
  return core.isLocaleZh(locale) ? "zh" : "en";
}

export function HostedLoginForm(props) {
  return <PasskeyAccountSurface
    gateLocale={props.beginHandoff ? localeCode(props.locale) : undefined}
    locale={localeCode(props.locale ?? uiLocale())}
    beginHandoff={props.beginHandoff}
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

function trapDialogFocus(event) {
  const dialogRef = event.currentTarget;
  if (event.key !== "Tab" || !dialogRef) {
    return;
  }
  const focusables = focusableElements(dialogRef);
  if (focusables.length === 0) {
    event.preventDefault();
    dialogRef.focus();
    return;
  }
  const first = focusables[0];
  const last = focusables[focusables.length - 1];
  if (event.shiftKey && document.activeElement === first) {
    event.preventDefault();
    last.focus();
  } else if (!event.shiftKey && document.activeElement === last) {
    event.preventDefault();
    first.focus();
  }
}

export function HostedLoginGate(props) {
  return <Show when={props.admissionRequired ?? shouldShowHostedLoginGate()}>
    {/* Adapter #10343. Only a host with world-authorized admission can select this path. */}
    <Show keyed when={typeof props.requestAdmission === "function" && props.requestAdmission}
      fallback={<TrialAccountDialog openAccount={props.openAccount} />}>
      {admit => <LocalGameGate requestAdmission={admit} openAccount={props.openAccount} onKeyDown={trapDialogFocus}
        mapConfig={props.mapConfig} locale={localeCode(uiLocale())}
        onV2Detected={() => core.disableLegacyHostedSession()}
        onSessionInvalidated={() => core.invalidateHostedAccountSession()} />}
    </Show>
  </Show>;
}

function TrialAccountDialog(props) {
  const flow = createTrialFlow();
  if (shouldShowHostedTestLogin() || props.openAccount) flow.open("account");
  const t = (zh, en) => tr(uiLocale(), zh, en);
  const accountPage = () => flow.page() === "account";
  const [accountSignedIn, setAccountSignedIn] = createSignal(false);
  const accountCopy = () => hostedAccountGateCopy(accountSignedIn(), uiLocale());
  const locale = () => uiLocale();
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

  createEffect(() => {
    flow.page();
    flow.trial();
    queueMicrotask(() => {
      if (!dialogRef?.isConnected || dialogRef.contains(document.activeElement) &&
          document.activeElement !== dialogRef && !document.activeElement.closest("[hidden]")) return;
      const first = dialogRef.querySelector(".trial-mission .trial-action:not([disabled])") || focusableElements(dialogRef)[0];
      (first?.hasAttribute("data-trial-back") ? dialogRef : first || dialogRef).focus();
    });
  });

  function leaveAccount() {
    // Keep pending ceremonies mounted, but discard unsubmitted secret/OTP drafts.
    for (const field of dialogRef.querySelectorAll('input[type="password"],input[autocomplete="one-time-code"]')) {
      field.value = "";
      field.dispatchEvent(new Event("input", { bubbles: true }));
    }
    if (accountSignedIn() || flow.trial()) flow.start();
    else flow.open("welcome");
  }

  return (
      <div
        class="auth-gate"
        data-viewer-fixture-state="hosted_login_gate"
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
                {accountPage() ? accountCopy().title : t("第一炉铁", "First iron")}
              </h1>
            </div>
            <Show when={accountPage()}><Badge class="badge badge--warn">{accountCopy().badge}</Badge></Show>
          </div>
          <Show when={flow.page() === "welcome"}>
            <div class="trial-mission">
              <p>{t("带机器人 R7 去小行星采矿，炼出第一批铁锭。", "Guide R7 on an asteroid and smelt your first iron ingots.")}</p>
              <small>{t("免注册 · 优先用本机 AI，也可直接手动玩。", "Use on-device AI or play manually. No sign-up required.")}</small>
              <button type="button" class="trial-action" onClick={() => flow.start()}>
                {flow.trial() ? t("继续试玩", "Resume trial") : t("开始试玩", "Start trial")}
              </button>
              <button type="button" onClick={() => flow.open("account")}>{t("已有账号？登录", "Have an account? Sign in")}</button>
            </div>
          </Show>
          <Show when={flow.page() === "play"}><FirstIronTrial flow={flow} t={t} /></Show>
          <div hidden={!accountPage()} style={{ display: accountPage() ? "block" : "none" }}>
            <Show when={!accountSignedIn() && flow.saving()} fallback={<div class="feedback-summary">{accountCopy().summary}</div>}>
              <p>{t("用通行密钥创建账号或登录，成功后会保存本机记录并申请入场。", "Create an account or sign in with a passkey to save locally and request entry.")}</p>
            </Show>
            <Show when={accountSignedIn()}>
              <Show when={flow.saved()}>{saved =>
                <p>{t("此账号在本机的教学记录 · ", "Tutorial on this browser · ")}
                  {saved().route === "near" ? t("近矿", "Near mine") : t("远矿", "Far mine")} · {t("3 铁锭", "3 ingots")}</p>}
              </Show>
              <Show when={flow.saveFailed()}><p role="status">{t("未能保存本机记录。可以重试保存或手动进入世界。", "Local save failed. Retry or enter manually.")}</p></Show>
              <Show when={flow.trial()?.done}>
                <button type="button" onClick={() => flow.save(flow.accountId())}>{t("保存教学记录到此账号（仅本机）", "Save tutorial to this account locally")}</button>
              </Show>
              <button type="button" onClick={leaveAccount}>{t("体验第一炉铁", "Try first iron")}</button>
            </Show>
            <HostedLoginForm
              beginHandoff={flow.beginHandoff}
              onAccountState={state => { setAccountSignedIn(state.signedIn); flow.accountChanged(state); }}
              locale={locale()}
            />
            <HostedTestLoginOptIn core={core} locale={locale} tr={tr} />
            <Show when={core.state.auth.rebindNotice || (core.state.auth.error !== "viewer auth bootstrap is unavailable" && core.state.auth.error)}>
              <EmptyState>{core.state.auth.rebindNotice || core.state.auth.error}</EmptyState>
            </Show>
            <Show when={!accountSignedIn()}>
              <button type="button" data-trial-back="" onClick={leaveAccount}>
                {flow.trial() ? t("返回试玩", "Back to trial") : t("返回", "Back")}
              </button>
            </Show>
          </div>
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
          <Badge>{`agents=${gameplay().entityCounts.agents}`}</Badge>
          <Badge>{`locations=${gameplay().entityCounts.locations}`}</Badge>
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
  const { observeViewerStateRevision, buildViewerEntryUrls } = props;
  const locale = () => uiLocale();
  const viewerEntryUrls = () => buildViewerEntryUrls(locale());

  return (
    <details class="entry-menu">
      <summary class="entry-menu__toggle">{tr(locale(), "入口", "Entry")}</summary>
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
          <Badge>{`locale=${localeCode(locale())}`}</Badge>
        </div>
        <div class="feedback-detail">{viewerEntryUrls().softwareSafeUrl}</div>
        <Show when={isHostedPublicJoinDeploymentMode(core.state.hostedAccess?.deployment_mode) && core.state.auth.available}>
          <details aria-label="账号与安全">
            <summary>{tr(locale(), "账号与安全", "Account and Security")}</summary>
            <div style={{ "max-height": "60vh", overflow: "auto" }}><HostedLoginForm locale={locale()} /></div>
          </details>
        </Show>
      </div>
    </details>
  );
}
