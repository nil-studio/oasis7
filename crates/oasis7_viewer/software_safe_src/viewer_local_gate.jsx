import { canStartHostedMap } from "./browser_participant_entry.js";
import { createSignal, onCleanup, onMount, Show } from "solid-js";
import { createViewerLocalEntry, localCapabilities } from "./viewer_local_entry.js";
import { createPasskeyAccountClient } from "./viewer_passkey_account_module.js";
import { PasskeyAccountSurface } from "./viewer_passkey_account_surface.jsx";
import { keepFocusInDialog } from "./viewer_modal_focus.js";
import { DeviceControlPanel } from "./viewer_device_control_panel.jsx";
import { MiningBelt } from "./viewer_entry_mining_belt.jsx";

const LOCAL_GATE_ERROR_PHASES = new Set([
  "world_full",
  "not_eligible",
  "control_elsewhere",
  "render_failed",
  "authentication_failed",
  "local_identity_changed",
  "account_changed",
  "session_expired",
  "rate_limited",
  "entry_unavailable",
  "world_unavailable",
]);

// Adapter #10343. The host must resolve the original participant and any in-flight
// registration, verify the account again and observe signal before admitting.
// Authentication here never creates an Owner, selects a world or grants control.
export function LocalGameGate(props) {
  const t = (zh, en) => String(props.locale || "").trim().toLowerCase().startsWith("zh") ? zh : en;
  const client = createPasskeyAccountClient();
  const controller = new AbortController();
  const { signal } = controller;
  const [result, setResult] = createSignal({ phase: "checking" });
  const [accountOpen, setAccountOpen] = createSignal(Boolean(props.openAccount));
  const [devices, setDevices] = createSignal(false);
  const [confirmRetiredReset, setConfirmRetiredReset] = createSignal(false);
  const [busy, setBusy] = createSignal(false);
  let entry, namespace, dialog, previous, releaseFocus, retiredResetTriggerRef, retiredResetCancelRef;
  const phase = () => result().phase;
  const isErrorPhase = () => LOCAL_GATE_ERROR_PHASES.has(phase())
    || /^(indexeddb_|local_identity_(corrupt|storage|commit)|webcrypto_)/.test(phase());

  function validate(reply, action) {
    if (signal.aborted) throw new Error("stale");
    const caps = localCapabilities(reply, location.origin);
    if (namespace && namespace !== caps.namespace) throw new Error("deployment_changed");
    namespace = caps.namespace;
    props.onV2Detected?.();
    const enabled = (!props.mapConfig || (reply.registration_enabled === true && caps.enrollment_recovery === true))
      && caps.enrollment_enabled && caps.first_bind_available === true && reply.passkey?.available === true;
    if (action === "enroll" && !enabled) throw Object.assign(new Error(), { code: "registration_closed" });
    return enabled;
  }

  async function readSession(expected) {
    const s = await client.session();
    const id = s?.account?.account_id;
    if (s?.api_version !== 2 || s.ok !== true || s.authentication?.state !== "authenticated"
        || typeof id !== "string" || !id.trim() || id.length > 512) throw new Error("invalid_session");
    if (expected && id !== expected) throw Object.assign(new Error(), { code: "account_changed" });
    return s.account;
  }

  async function admit(accountId, original) {
    if (typeof accountId !== "string" || !accountId.trim()) throw new Error("invalid_account");
    await readSession(accountId);
    if (signal.aborted) return;
    setAccountOpen(false);
    setResult({ phase: "admitting" });
    // The host unmounts this dialog after actual admission. A fulfilled promise
    // is not proof that control is available or that the map can be rendered.
    let status;
    try {
      const outcome = await props.requestAdmission({ accountId, signal, ...(original ? { original } : {}) });
      status = outcome?.phase;
      if (!signal.aborted && (status === "control_elsewhere" || status === "control_inactive" || (status === "control_confirmed"
        && typeof outcome.remaining === "string" && /^[1-9][0-9]{0,19}$/.test(outcome.remaining)))) {
        setResult({ phase: status, account: { account_id: accountId }, remaining: outcome.remaining });
        return;
      }
      if (!signal.aborted && (status === "verify_world" || (status === "confirm_original"
        && /^[0-9a-f]{64}$/.test(outcome.original)))) {
        setResult({ phase: status, account: { account_id: accountId }, original: outcome.original });
        return;
      }
    }
    catch (error) { status = error?.code; }
    if (signal.aborted) return;
    const known = ["world_full", "not_eligible", "control_elsewhere", "render_failed", "world_unavailable", "account_changed", "session_expired", "rate_limited", "registration_closed", "indexeddb_unavailable"];
    setResult({ phase: known.includes(status) ? status : "world_pending" });
  }

  let enrolling = false, canStart = false;
  // The account client refreshes CSRF just before every write. Recheck
  // enrollment and protection availability there as well as on the first probe.
  const guard = check => reply => {
    validate(reply, enrolling ? "enroll" : "inspect");
    check(reply);
  };
  const localClient = {
    ...client,
    async capabilities() {
      const reply = await client.capabilities();
      canStart = validate(reply, enrolling ? "enroll" : "inspect");
      return reply;
    },
    localOptions: (body, check) => client.localOptions(body, guard(check)),
    localComplete: (body, check) => client.localComplete(body, guard(check)),
  };

  async function act(action, expected) {
    if (busy() || signal.aborted || phase() === "world_pending") return;
    setConfirmRetiredReset(false);
    setBusy(true);
    enrolling = action === "enroll";
    try {
      if (action === "send_original") return await admit(expected, result().original);
      if (action === "continue") return await admit(expected);
      // The database caches its open promise, including an initial access denial.
      // Reopen on explicit inspection after permissions change. Never clear the store.
      if (action === "inspect" && phase() === "indexeddb_unavailable") {
        entry?.close();
        entry = undefined;
      }
      if (enrolling && props.mapConfig && !await canStartHostedMap(props.mapConfig, signal)) {
        if (!signal.aborted) setResult({ phase: "registration_closed" });
        return;
      }
      if (signal.aborted) return;
      entry ??= createViewerLocalEntry({ client: localClient });
      const next = await entry.run(action);
      if (signal.aborted) return;
      if (next.phase === "account_ready" && action !== "inspect") return await admit(next.accountId);
      if (["account_ready", "existing_session"].includes(next.phase)) {
        const account = await readSession(next.accountId);
        if (!signal.aborted) setResult({ phase: "existing_session", account });
      } else if (["new_player", "enroll_retry"].includes(next.phase)) {
        const available = canStart && (!props.mapConfig || await canStartHostedMap(props.mapConfig, signal));
        if (!signal.aborted) setResult(available ? next : { phase: "registration_closed" });
      } else setResult(next);
    } catch (error) {
      if (!signal.aborted) {
        setAccountOpen(false);
        setResult({ phase: ["session_expired", "account_changed"].includes(error?.code)
          ? error.code : "entry_unavailable" });
      }
    } finally {
      enrolling = false;
      if (!signal.aborted) { setBusy(false); focus(); }
    }
  }

  function presentation() {
    const retry = t("重新核对", "Check again");
    const play = t("继续游戏", "Continue playing");
    const signIn = t("请使用绑定的通行密钥登录。", "Sign in with your linked passkey.");
    switch (phase()) {
      case "checking": return [t("正在核对本机身份…", "Checking this browser…")];
      case "new_player": return [t("指挥采矿机器人，建起第一座工厂。", "Start with a mining robot. Build your first factory."), t("开始游戏", "Start game"), "enroll"];
      case "existing_session": return [t("已登录，进入前将核对玩家归属。", "Signed in. Your player will be verified before entry."), play, "continue"];
      case "resume_available": return [t("已找到本机身份。", "Local identity found."), play, "resume"];
      case "enroll_retry": return [t("上次登记未完成，可用原本机身份重试。", "Registration did not finish. Retry with the same local identity."), t("重试登记", "Retry registration"), "enroll"];
      case "outcome_unknown": return result().nextAction === "resume"
        ? [t("上次登记结果未知，先核对原身份。", "Registration is uncertain. Verify the original identity."), t("用本机身份核对", "Verify local identity"), "resume"]
        : [t("正在等待账号服务确认上次操作。", "Waiting for the account service to confirm your last request."), retry, "inspect"];
      case "admitting": return [t("正在核对世界归属与控制权…", "Checking player and control rights…")];
      case "verify_world": return [t("正在等待世界确认角色和地图。", "Waiting for the world to confirm your player and map."), retry, "continue"];
      case "confirm_original": return [t("上次角色登记尚未发出。", "Your saved player registration was not sent."),
        t("继续原登记", "Continue saved registration"), "send_original"];
      case "world_pending": return [t("世界准入尚未确认，请等待原请求结果。", "World admission is unconfirmed. Wait for the original request.")];
      case "world_full": return [t("世界已满，请稍后再试。", "The world is full. Try again later."), retry, "inspect"];
      case "not_eligible": return [t("当前账号暂无进入资格。", "This account is not eligible to enter.")];
      case "control_inactive": return [t("角色已保留，当前没有可用的生产授权。请在原设备上核对授权。", "Your player is saved. Check production access on the original device."), retry, "continue"];
      case "control_confirmed": return [t(`已核对本机授权，剩余 ${result().remaining} 批。请核对原工厂和报价。`, `Device verified for ${result().remaining} more batches. Verify the original factory and quote before production.`), retry, "continue"];
      case "control_elsewhere": return [t("其他设备正在控制该角色，请先在原设备确认交接。", "Your player is controlled elsewhere. Confirm handover on the original device."), retry, "inspect"];
      case "render_failed": return [t("地图加载失败，请检查图形支持后刷新页面。", "Map loading failed. Check graphics support and reload.")];
      case "registration_closed": return [t("暂不开放新登记，已有账号仍可登录。", "New registration is closed. Existing accounts can still sign in."), retry, "inspect"];
      case "local_identity_retired": return [signIn];
      case "authentication_failed": return [t("服务端未找到本机保存的原身份（可能节点已重建）。可登录已有账号，或重置本机身份重新开始。", "The server did not find this browser's saved local identity (the node may have been rebuilt). Sign in with an existing account, or reset local identity to start fresh."), t("重置本机身份并重新开始", "Reset local identity & start fresh"), "reset_local"];
      case "local_identity_changed": return [t("本机身份已变化，请重新核对。", "The local identity changed. Verify it again."), retry, "inspect"];
      case "account_changed": return [t("账号已变化，请重新核对。", "The account changed. Verify it again."), retry, "inspect"];
      case "session_expired": return [t("上次登录已失效（会话过期不代表账号已删除）。可清理失效会话后继续，或登录已有账号。", "Previous sign-in expired (this does not delete your account). Clear the expired session to continue, or sign in."), t("清理失效会话", "Clear expired session"), "clear_stale_session"];
      case "rate_limited": return [t("请求过于频繁，请稍后再试。", "Too many requests. Try again later."), retry, "inspect"];
      default:
        if (/^(indexeddb_|local_identity_(corrupt|storage|commit)|webcrypto_)/.test(phase()))
          return [t("无法读取本机身份。请检查浏览器存储权限，勿清除站点数据。", "Cannot read the local identity. Check storage permissions without clearing site data."), retry, "inspect"];
        return [t("暂时无法核对入口，请检查连接后重试。", "Entry is unavailable. Check your connection and try again."), retry, "inspect"];
    }
  }

  function focus() {
    queueMicrotask(() => {
      if (!dialog?.isConnected || signal.aborted || dialog.contains(document.activeElement) && document.activeElement !== dialog) return;
      (dialog.querySelector("button:not(:disabled)") || dialog).focus();
    });
  }
  onMount(() => {
    previous = document.activeElement;
    releaseFocus = keepFocusInDialog(() => dialog);
    dialog.focus();
    if (!accountOpen()) void act("inspect");
  });
  onCleanup(() => {
    controller.abort();
    entry?.close();
    releaseFocus?.();
    if (previous?.isConnected) previous.focus?.();
  });

  return <div class="auth-gate local-gate" role="dialog" aria-modal="true" aria-labelledby="local-entry-title"
    tabIndex="-1" ref={dialog} onKeyDown={props.onKeyDown}>
    <section class="auth-gate__dialog local-gate__panel" classList={{ "local-gate__account": accountOpen() }}>
      <Show when={!devices()} fallback={<DeviceControlPanel accountId={result().account?.account_id}
        t={t} open={props.requestAdmission} back={() => { setDevices(false); focus(); }} />}>
      <Show when={!accountOpen()} fallback={<>
        <h1 id="local-entry-title">{t("游戏账号", "Game account")}</h1>
        <PasskeyAccountSurface locale={props.locale} gateLocale={props.locale} existingOnly
          onV2Detected={props.onV2Detected} onSessionInvalidated={props.onSessionInvalidated}
          onJoinWorld={account => act("continue", account.account_id)} />
        <button type="button" class="button--secondary" disabled={busy()} onClick={() => {
          if (dialog.querySelector('.hosted-passkey-account[aria-busy="true"]')) return;
          setAccountOpen(false); void act("inspect");
        }}>{t("返回", "Back")}</button>
      </>}>
        <div class="local-gate__art">
          <MiningBelt />
          <h1 id="local-entry-title">OASIS<span>7</span></h1>
        </div>
        <div class="local-gate__body">
          <p role={!busy() && isErrorPhase() ? "alert" : "status"}><Show when={result().account?.display_name}>{name => <b>{name()} · </b>}</Show>{presentation()[0]}</p>
          <Show when={presentation()[1]}><button type="button" class="local-gate__play"
            aria-busy={busy() ? "true" : undefined}
            disabled={busy()} onClick={() => act(presentation()[2], result().account?.account_id)}>
            {presentation()[1]}
          </button></Show>
          <Show when={["session_expired", "authentication_failed"].includes(phase())}>
            <button type="button" class="local-gate__login" aria-busy={busy() ? "true" : undefined} disabled={busy()} onClick={() => act("inspect")}>
              {t("重新核对", "Check again")}
            </button>
          </Show>
          <Show when={phase() === "local_identity_retired"}>
            <Show when={confirmRetiredReset()} fallback={
              <button ref={retiredResetTriggerRef} type="button" class="local-gate__login" disabled={busy()} onClick={() => {
                setConfirmRetiredReset(true);
                queueMicrotask(() => { if (!signal.aborted && retiredResetCancelRef?.isConnected) retiredResetCancelRef.focus(); });
              }}>
                {t("原通行密钥已丢失或节点已重建？", "Lost passkey or server rebuilt?")}
              </button>
            }>
              <small>{t("重置只会清理此浏览器的旧绑定标记，原受保护账号不会被删除也不会自动合并。确认重置本机身份吗？", "Resetting only clears this browser's retired binding marker; any original protected account is neither deleted nor merged. Reset local identity?")}</small>
              <button type="button" class="local-gate__login" aria-busy={busy() ? "true" : undefined} disabled={busy()} onClick={() => act("reset_retired_local")}>
                {t("确认重置本机身份并重新开始", "Confirm reset & start fresh")}
              </button>
              <button ref={retiredResetCancelRef} type="button" class="local-gate__login" disabled={busy()} onClick={() => {
                setConfirmRetiredReset(false);
                queueMicrotask(() => { if (!signal.aborted && retiredResetTriggerRef?.isConnected) retiredResetTriggerRef.focus(); });
              }}>
                {t("保留原登录提示", "Keep passkey sign-in")}
              </button>
            </Show>
          </Show>
          <Show when={!["checking", "admitting", "world_pending"].includes(phase())}>
            <button type="button" class="local-gate__login" disabled={busy()} onClick={() => { setAccountOpen(true); focus(); }}>
              {result().account ? t("账号与安全", "Account & security") : t("已有账号登录", "Sign in")}
            </button>
          </Show>
          <Show when={result().account?.account_id && ["existing_session", "control_elsewhere", "control_inactive", "control_confirmed"].includes(phase())}>
            <button type="button" class="local-gate__login" disabled={busy()} onClick={() => { setDevices(true); focus(); }}>
              {t("设备交接与原厂生产", "Device transfer and production")}
            </button>
          </Show>
          <Show when={["new_player", "enroll_retry", "resume_available"].includes(phase())}>
            <small>{t("绑定前，清除浏览器数据或换设备可能丢失进度。", "Until you link your account, clearing browser data or changing devices can cost you access.")}</small>
          </Show>
        </div>
      </Show>
      </Show>
    </section>
  </div>;
}
