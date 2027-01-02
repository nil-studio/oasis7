import { createEffect, createSignal, onCleanup, Show } from "solid-js";
import { ensureModelConnectionStyles } from "./model_connection_styles.js";
import { createScopedEpochTracker } from "./domain_models/scoped_epoch_tracker.js";

// A separate capability/readiness surface; it never accepts a provider key or writes world state.
export function BrowserDeviceModelPanel(props) {
  ensureModelConnectionStyles();
  const read = (value) => typeof value === "function" ? value() : value;
  const tr = (cn, en) => String(read(props.locale) || "en").startsWith("zh") ? cn : en;
  const [snapshot, setSnapshot] = createSignal(null), [availability, setAvailability] = createSignal("unchecked");
  const [busy, setBusy] = createSignal(false), [consent, setConsent] = createSignal(false), [error, setError] = createSignal("");
  const epochTracker = createScopedEpochTracker();
  let active, unsubscribe, controller;
  const refresh = () => setSnapshot(active?.snapshot() ?? null);
  createEffect(() => {
    const next = read(props.session);
    epochTracker.invalidate(); controller?.abort(); unsubscribe?.();
    active = next; setAvailability("unchecked"); setBusy(false); setConsent(false); setError("");
    unsubscribe = next?.subscribe(refresh); refresh();
  });
  onCleanup(() => { epochTracker.dispose(); controller?.abort(); unsubscribe?.(); });
  const notice = (code) => code === "device_model_unsupported"
    ? tr("模型或任务语言/结构化输出不受支持。", "The model or task language/structured output is unsupported.")
    : tr("检查未完成或已停止。请核对设备、浏览器权限和可用资源，不会自动下载或回退。", "Check did not complete or was stopped. Review device, browser permissions and resources; no automatic download or fallback.");
  async function run(action) {
    if (busy() || !active) return;
    const isCurrent = epochTracker.next(), session = active;
    controller?.abort(); const operation = new AbortController(); controller = operation;
    setBusy(true); setError("");
    try {
      const result = await action(session, operation.signal);
      if (isCurrent() && !operation.signal.aborted && typeof result === "string") setAvailability(result);
    } catch (failure) {
      if (isCurrent() && !operation.signal.aborted) setError(notice(failure?.code));
    } finally {
      if (isCurrent()) { setBusy(false); setConsent(false); refresh(); }
    }
  }
  function stop() {
    epochTracker.invalidate(); controller?.abort(); setBusy(false); setConsent(false); setError("");
    props.onStop?.();
    refresh();
  }
  const ready = () => read(props.executionReady) === true;
  const shouldOpen = () => (props.defaultOpen === false
    ? (availability() !== "unchecked" || Boolean(error()) || Boolean(snapshot()?.checked))
    : true);
  const summaryBadge = () => (snapshot()?.checked
    ? tr("已就绪", "Verified")
    : availability() === "available"
      ? tr("待验证连接", "Installed")
      : availability() === "unavailable"
        ? tr("不支持", "Unavailable")
        : tr("按需检查", "Optional"));
  return <details class="model-connection-panel" aria-busy={busy() ? "true" : undefined} open={shouldOpen() ? true : undefined}>
    <summary>
      <span>{tr("设备本地 AI", "On-device AI")}</span>
      <span class={`badge ${snapshot()?.checked ? "badge--good" : availability() === "unavailable" ? "badge--warn" : "badge--accent"}`} data-testid="device-model-summary-badge">{summaryBadge()}</span>
    </summary>
    <p class="model-connection-panel__compact-strip" data-testid="device-model-compact-strip">
      {tr("本机浏览器已安装模型 · 无需 Key · 仅验英文输入输出", "Installed browser model · no key · English-only adapter")}
    </p>
    <details class="diagnostic" data-testid="device-model-rules-disclosure">
      <summary>{tr("设备资源与运行限额细则", "Device resource & run-limit details")}</summary>
      <p>{tr("不向远端供应商发送数据，消耗本机内存、电力与时间；中文界面不代表模型支持中文任务。单轮最多 8 次调用、131072 UTF-8 字节预留、120 秒（单次输出 ≤8192 字节）；未知用量保留预留且不自动回退。", "No remote provider calls; consumes local memory, power and time (Chinese UI does not imply Chinese task support). Run limits: ≤8 calls, 131072 reserved UTF-8 bytes, 120s (≤8192 output bytes/call); unknown usage remains reserved with no auto-fallback.")}</p>
    </details>
    <p role="status">{busy() ? `${tr("正在检查设备模型…", "Checking on-device model…")} · ` : ""}{({
      unchecked: tr("尚未检查设备能力", "Device capability not checked"),
      available: tr("已安装；仍需明确确认工具检查", "Installed; explicit tool check still required"),
      downloadable: tr("模型未安装；不会自动下载", "Model not installed; no automatic download"),
      downloading: tr("模型尚在下载；等待设备就绪", "Model downloading; wait for the device"),
      unavailable: tr("当前浏览器或设备不支持", "Unavailable on this browser or device"),
    })[availability()]} · {snapshot()?.checked ? tr("工具连接检查通过", "Tool connectivity check passed") : tr("尚未验证工具连接", "Tool connection not verified")}</p>
    <Show when={error()}><p role="alert">{error()}</p></Show>
    <button type="button" aria-busy={busy() ? "true" : undefined} disabled={busy() || !snapshot() || snapshot()?.phase === "running"} onClick={() => void run((session, signal) => session.availability({ signal }))}>{tr("检查设备能力", "Check device capability")}</button>
    <Show when={!ready()}><p class="model-connection-panel__hint">{tr("先核对当前任务并登记执行身份，再检查模型。", "Inspect the task and register executor before checking the model.")}</p></Show>
    <label class="model-connection-panel__check"><input type="checkbox" checked={consent()} disabled={!ready() || busy() || availability() !== "available" || snapshot()?.phase === "running"} onChange={event => setConsent(event.currentTarget.checked)} />
      {tr("同意最多两次本地工具检查，消耗设备资源，不写游戏世界，不下载模型。", "Consent to at most two local tool-check calls using device resources; no world writes or model download.")}</label>
    <div class="model-connection-panel__actions">
      <button type="button" aria-busy={busy() ? "true" : undefined} disabled={!ready() || busy() || !consent() || !snapshot() || availability() !== "available" || snapshot()?.phase === "running"} onClick={() => { const current = snapshot(); if (!current) return; void run((session, signal) => session.probe(current.revision, { confirmed: true, signal })); }}>{tr("检查本地模型连接", "Check local model connection")}</button>
      <button type="button" onClick={stop}>{tr("停止设备模型检查与新决策", "Stop device check and new decisions")}</button>
    </div>
    <p data-testid="device-model-budget-line">{tr("本轮已预留次数 / 字节", "Run calls / bytes reserved")}: {snapshot()?.callsReserved ?? 0}/8 · {snapshot()?.bytesReserved ?? 0}/131072 · ≤8192 B · 120s</p>
  </details>;
}
