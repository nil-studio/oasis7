import { createEffect, createSignal, onCleanup, onMount, Show } from "solid-js";
import { accountErrorNotice, createPasskeyAccountClient, mountPasskeyAccount } from "./viewer_passkey_account_module.js";

export function PasskeyAccountSurface(props) {
  let containerRef;
  let root;
  let probingStatusRef;
  let surface;
  let alive = true;
  let probeSeq = 0;
  const client = createPasskeyAccountClient();
  const [probing, setProbing] = createSignal(true);
  const [failureState, setFailureState] = createSignal(null);
  const activeLocale = () => props.gateLocale ?? props.locale;
  const isZh = () => !String(activeLocale() || "").trim().toLowerCase().startsWith("en");
  const useLegacyFallback = () => Boolean(props.legacyForm && failureState()?.status === 404);
  const error = () => {
    const failure = failureState();
    if (!failure || useLegacyFallback()) return "";
    const locale = activeLocale();
    const unavailable = [401, 404, 503].includes(failure.status);
    return unavailable
      ? (isZh() ? `账号服务暂时不可用（Identity v2，HTTP ${failure.status}）` : `Identity v2 is unavailable (HTTP ${failure.status})`)
      : accountErrorNotice(failure, isZh() ? "能力检查" : "Capability check", locale);
  };
  createEffect(() => {
    const nextLocale = activeLocale();
    surface?.setLocale?.(nextLocale);
  });
  function focusReadySurface() {
    queueMicrotask(() => {
      const dialog = containerRef?.closest('[role="dialog"]');
      const active = typeof document !== "undefined" ? document.activeElement : null;
      const shouldTransferFocus = !active
        || active === document.body
        || active === dialog
        || active === probingStatusRef;
      if (alive && !containerRef?.closest("[hidden]") && shouldTransferFocus) {
        const target = containerRef?.querySelector('input:not([disabled]),button:not([disabled])')
          || dialog?.querySelector('input:not([disabled]),button:not([disabled])');
        target?.focus();
      }
    });
  }
  async function probeCapabilities(preserveFocusOnRetry = false) {
    const seq = ++probeSeq;
    setFailureState(null);
    setProbing(true);
    if (preserveFocusOnRetry) {
      queueMicrotask(() => {
        if (alive && probing()) probingStatusRef?.focus();
      });
    }
    props.onAccountState?.({ signedIn: false, phase: "probing" });
    try {
      const initialCapabilities = await client.capabilities();
      if (!alive || seq !== probeSeq) return;
      setProbing(false);
      props.onV2Detected?.();
      surface?.dispose();
      surface = mountPasskeyAccount(root, {
        client,
        initialCapabilities,
        onInitialProbeSettled: focusReadySurface,
        gateLocale: props.gateLocale,
        locale: activeLocale(),
        existingOnly: props.existingOnly,
        onJoinWorld: props.onJoinWorld,
        onAccountState: props.onAccountState,
        onSessionInvalidated: props.onSessionInvalidated,
      });
      surface.setLocale?.(activeLocale());
    } catch (failure) {
      if (!alive || seq !== probeSeq) return;
      setProbing(false);
      setFailureState(failure);
      if (props.legacyForm && failure?.status === 404) {
        props.onAccountState?.({ signedIn: false, phase: "anonymous", legacyFallback: true });
      } else {
        props.onAccountState?.({ signedIn: false, phase: "service_error", status: failure?.status ?? null });
      }
      focusReadySurface();
    }
  }
  onMount(() => {
    void probeCapabilities(false);
  });
  onCleanup(() => { alive = false; ++probeSeq; surface?.dispose(); });
  return <div ref={containerRef} class="stack" aria-busy={probing() ? "true" : undefined}>
    <Show when={!useLegacyFallback()} fallback={typeof props.legacyForm === "function" ? props.legacyForm() : props.legacyForm}>
      <div ref={root} class="stack hosted-passkey-account" />
      <Show when={probing() && !failureState()}>
        <div
          ref={probingStatusRef}
          role="status"
          tabIndex={-1}
          class="empty"
          data-testid="hosted-auth-probing-status"
        >
          {isZh() ? "正在检查当前登录状态与可用账号入口，请稍候…" : "Checking current sign-in status and available account entry…"}
        </div>
      </Show>
      <Show when={error()}>
        <div role="alert" class="empty" data-testid="hosted-auth-probe-error">{error()}</div>
        <button type="button" onClick={() => { void probeCapabilities(true); }}>
          {isZh() ? "重试连接账号服务" : "Retry account service"}
        </button>
      </Show>
    </Show>
  </div>;
}

export function hostedAccountGateCopy(stateOrSignedIn, locale) {
  const zh = String(locale || "").toLowerCase().startsWith("zh");
  const signedIn = typeof stateOrSignedIn === "object" && stateOrSignedIn !== null
    ? Boolean(stateOrSignedIn.signedIn)
    : Boolean(stateOrSignedIn);
  if (signedIn) return {
    phase: "signed_in",
    badgeTone: "warn",
    title: zh ? "进入世界开始游戏" : "Enter the World to Play",
    badge: zh ? "账号已登录，等待入场" : "Signed in · world entry pending",
    summary: zh ? "账号已登录。请选择进入世界；世界控制确认后才能聊天与探索。" : "Your account is signed in. Enter the world to establish control before chatting and exploring.",
  };
  const phase = typeof stateOrSignedIn === "object" && stateOrSignedIn !== null && typeof stateOrSignedIn.phase === "string"
    ? stateOrSignedIn.phase
    : "anonymous";
  const title = zh ? "登录后进入游戏" : "Sign In to Play";
  if (phase === "probing") return {
    phase: "probing",
    badgeTone: "neutral",
    title,
    badge: zh ? "正在检查登录状态" : "Checking sign-in status",
    summary: zh ? "正在连接账号服务并确认当前浏览器的登录状态，请稍候…" : "Connecting to the account service and checking your current sign-in status…",
  };
  if (phase === "session_expired") return {
    phase: "session_expired",
    badgeTone: "warn",
    title,
    badge: zh ? "登录会话已失效" : "Session expired",
    summary: zh ? "上次登录会话已过期或已退出（不代表账号被删除）。请重新登录，或先清理残留会话再创建新账号。" : "Your previous sign-in session expired or ended (your account was not deleted). Sign in again, or clear the expired session before creating a new account.",
  };
  if (phase === "service_error") return {
    phase: "service_error",
    badgeTone: "warn",
    title,
    badge: zh ? "账号服务异常" : "Account service error",
    summary: zh ? "当前无法确认登录状态。请查看下方诊断信息并点击重试；服务故障不代表账号丢失。" : "Unable to verify sign-in status right now. Check the diagnostics below and retry; service outages do not erase your account.",
  };
  return {
    phase: "anonymous",
    badgeTone: "warn",
    title,
    badge: zh ? "尚未登录" : "Not signed in",
    summary: zh ? "先登录或创建账号，再进入世界，开始聊天与探索。" : "Sign in or create an account, then enter the world to chat and explore.",
  };
}
