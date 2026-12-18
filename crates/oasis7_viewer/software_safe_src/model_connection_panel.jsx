import { modelConnectionStyles } from "./model_connection_styles.js";
import { createSignal, For, onCleanup, onMount, Show } from "solid-js";
import { createViewerModelConnectionClient } from "./viewer_model_connection_client.js";
const COPY = {
 deployment_unavailable: ["当前部署未启用旧托管连接管理。", "Legacy connection management is disabled on this deployment."],
 authentication_required: ["请先登录当前玩家账号。", "Sign in to the current player account."],
 authentication_failed: ["无法验证当前账号，请重新登录。", "Unable to verify the current account. Sign in again."],
 budget_exhausted: ["本次连接的调用预算已用尽。", "The connection budget is exhausted."],
 rate_limited: ["请求过于频繁，请稍后刷新状态。", "Too many requests. Refresh the status later."],
 model_unavailable: ["当前模型不可用，请刷新连接状态。", "The model is unavailable. Refresh the connection status."],
 transport_failed: ["请求结果尚未确认。请刷新状态，核对原操作。", "The request result is unconfirmed. Refresh the status and check the original operation."],
 session_expired: ["会话已过期，请重新登录。", "The session expired. Sign in again."],
 version_conflict: ["连接已被其他页面修改，请核对刷新后的状态再操作。", "Another page changed this connection. Review the refreshed state before continuing."],
 game_executor_unavailable: ["当前部署没有可用的游戏执行器。", "No game executor is available on this deployment."],
 legacy_execution_disabled: ["旧托管执行已关闭。", "Legacy hosted execution is disabled."],
 invalid_request: ["连接请求无效，请刷新并重新确认。", "The connection request is invalid. Refresh and confirm again."],
 connection_capacity_exceeded: ["连接存储容量已满，已有连接仍可管理。", "Connection storage is full. Existing connections remain manageable."],
 list_changed: ["连接列表在读取时发生变化，请重新刷新，已知连接仍可核对和管理。", "The connection list changed while reading. Refresh again to check your connections."],
 request_failed: ["连接服务暂不可用，请刷新状态或稍后重试。", "The connection service is unavailable. Refresh status or try again later."],
};
const STATE = {
 checking: ["检查中", "Checking"], ready: ["模型可用", "Model ready"],
 blocked: ["模型连接受限", "Model connection blocked"], revoked: ["已断开并忘记", "Disconnected and forgotten"], expired: ["会话已过期", "Session expired"],
 running: ["执行器正在运行", "Executor running"], stopped: ["已停止新决策", "New decisions stopped"],
 idle: ["尚未开始执行", "Execution not started"], unavailable: ["游戏执行器不可用", "Game executor unavailable"],
};
export function ModelConnectionPanel(props) {
 const client = props.client || createViewerModelConnectionClient();
 const read = (value) => typeof value === "function" ? value() : value;
 const zh = () => String(read(props.locale) || "en").startsWith("zh");
 const tr = (cn, en) => zh() ? cn : en;
 const message = (code) => (COPY[code] || COPY.request_failed)[zh() ? 0 : 1];
 const visibleRunState = ({ run_state, execution }) => {
  if (run_state === "running" || execution?.phase === "running") return "running";
  if (execution != null && !["finished", "stopped"].includes(execution.phase)) return "unknown";
  return run_state;
 };
 const stateLabel = (state) => (STATE[state] || ["状态未知", "Status unknown"])[zh() ? 0 : 1];
 const [capabilities, setCapabilities] = createSignal(null);
 const [connections, setConnections] = createSignal([]);
 const [selectedId, setSelectedId] = createSignal("");
 const [busy, setBusy] = createSignal(false);
 const [error, setError] = createSignal("");
 const [now, setNow] = createSignal(Date.now());
 let disposed = false, refreshGeneration = 0;
 const manageable = (cap) => cap?.ok === true && cap.enabled === true && cap.authenticated === true;
 const available = () => manageable(capabilities());
 const selected = () => connections().find((connection) => connection.id === selectedId());
 const expired = (connection) => !connection || ["expired", "revoked"].includes(connection.state) || !connection.expires_at_ms || !connection.absolute_expires_at_ms || now() >= Math.min(connection.expires_at_ms, connection.absolute_expires_at_ms);
 const apply = (connection) => {
  if (disposed) return;
  refreshGeneration++;
  setConnections((previous) => { const current = previous.find((value) => value.id === connection.id); if (current && current.version > connection.version) return previous; return current ? previous.map((value) => value.id === connection.id ? connection : value) : [...previous, connection]; });
 };
 function discardUnavailable(connection, failure) {
  if (failure.status !== 404 && failure.status !== 401 && !["authentication_required", "authentication_failed"].includes(failure.code)) return;
  refreshGeneration++;
  setConnections(previous => previous.filter(value => value.id !== connection.id));
  if (selectedId() === connection.id) setSelectedId("");
  if (failure.status === 401 || ["authentication_required", "authentication_failed"].includes(failure.code)) setCapabilities(null);
 }
 async function refresh({ clearError = true } = {}) {
  const generation = ++refreshGeneration;
  let capabilityRead = false;
  try {
   const cap = await client.capabilities();
   if (disposed || generation !== refreshGeneration) return;
   setCapabilities(cap);
   capabilityRead = true;
   if (!manageable(cap)) { setConnections([]); setSelectedId(""); return; }
   const items = await client.list();
   if (disposed || generation !== refreshGeneration) return;
   setConnections(items);
   if (clearError) setError("");
   if (!items.some((item) => item.id === selectedId())) setSelectedId(items[0]?.id || "");
  } catch (failure) {
   if (!disposed && generation === refreshGeneration) {
    setError(message(failure.code));
    if (!capabilityRead) setCapabilities(null);
    // A failed history page must not hide a known live connection. Read its
    // current authority/version independently without claiming list completeness.
    const current = selected();
    if (capabilityRead && current) {
     try { const value = await client.read(current); if (!disposed && generation === refreshGeneration) apply(value); }
     catch (readFailure) { if (!disposed && generation === refreshGeneration) discardUnavailable(current, readFailure); }
    }
   }
  }
 }
 async function act(action) {
  if (busy()) return;
  setBusy(true); setError("");
  try { await action(); } catch (failure) { if (!disposed) { setError(message(failure.code)); await refresh({ clearError: false }); } }
  finally { if (!disposed) setBusy(false); }
 }
 onMount(() => {
  void refresh();
  const clock = setInterval(() => setNow(Date.now()), 1000);
  const visible = () => { setNow(Date.now()); if (document.visibilityState === "visible") void refresh(); };
  document.addEventListener("visibilitychange", visible);
  onCleanup(() => { disposed = true; refreshGeneration++; clearInterval(clock); document.removeEventListener("visibilitychange", visible); });
 });
 return <details class="model-connection-panel" data-testid="model-connection-panel">
  <style>{modelConnectionStyles}</style>
  <summary>{tr("旧托管模型连接管理", "Legacy hosted connection management")}</summary>
  <Show when={error()}><p role="alert">{error()}</p></Show>
  <Show when={available()} fallback={<p role="status">{capabilities() ? message(capabilities().reason || (capabilities().authenticated ? "request_failed" : "authentication_required")) : tr("正在核对部署与登录状态。", "Checking deployment and sign-in.")}</p>}>
   <p>{tr("仅核对、停止或忘记旧托管连接。开始浏览器运行前必须确认旧执行已停止。", "Check, stop or forget legacy connections. Confirm legacy execution has stopped before starting in the browser.")}</p>
   <Show when={connections().length}><label>{tr("本会话连接", "Session connections")}<select value={selectedId()} onChange={(event) => setSelectedId(event.currentTarget.value)} disabled={busy()}><For each={connections()}>{(item) => <option value={item.id}>{capabilities()?.presets?.find((value) => value.id === item.preset_id)?.model_id || tr("模型配置", "Model configuration")} · {stateLabel(item.state)}</option>}</For></select></label></Show>
   <Show when={selected()}>{(current) => <div class="model-connection-panel__connection">
    <p role="status">{current().state === "revoked" ? stateLabel("revoked") : expired(current()) ? stateLabel("expired") : stateLabel(current().state)} · {stateLabel(visibleRunState(current()))}</p>
    <p>{tr("已占用调用预算 / token", "Call budget used / tokens reserved")}: {current().calls_spent ?? "—"} / {current().tokens_reserved ?? "—"}</p>
    <Show when={current().error_code}><p role="status">{message(current().error_code)}</p></Show>
    <div class="model-connection-panel__actions">
     <button type="button" disabled={busy() || current().state === "revoked"} onClick={() => void act(async () => { apply(await client.stop(current())); })}>{tr("停止新决策", "Stop new decisions")}</button>
     <button type="button" disabled={busy() || current().state === "revoked"} onClick={() => void act(async () => { apply(await client.forget(current())); })}>{tr("断开并忘记", "Disconnect and forget")}</button>
    </div>
    <p>{tr("停止保留本次有效连接；忘记会停用凭证。两者都不撤销供应商 Key、不保证已发调用退款，也不取消已提交世界作业。未知结果须按原操作核对。", "Stop retains the valid session connection; forget disables its credential. Neither revokes the provider key, refunds sent calls, nor cancels submitted world jobs. Unknown outcomes require original-operation lookup.")}</p>
   </div>}</Show>
  </Show>
  <button type="button" disabled={busy()} onClick={() => void refresh()}>{tr("刷新连接状态", "Refresh connection status")}</button>
 </details>;
}
