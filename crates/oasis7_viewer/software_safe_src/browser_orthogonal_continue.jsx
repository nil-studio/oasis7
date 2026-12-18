import { createSignal, onCleanup, Show } from "solid-js";
import { continueBrowserOutbox } from "./browser_orthogonal_recovery.js";

export function BrowserOrthogonalContinue(props) {
  const tr = (cn, en) => String(props.locale()).startsWith("zh") ? cn : en;
  const [status, setStatus] = createSignal("");
  let active;
  onCleanup(() => active?.abort());
  async function resume() {
    if (active) return;
    const operation = active = new AbortController();
    setStatus("working");
    try {
      const result = await continueBrowserOutbox(operation.signal);
      if (!operation.signal.aborted) setStatus(result);
    } catch {
      if (!operation.signal.aborted) setStatus("unknown");
    } finally {
      operation.abort();
      active = null;
    }
  }
  return <section class="stack">
    <p>{tr("核对当前账号在此设备上的待发请求，必要时重发原件。不会创建新动作。",
      "Check this account’s saved requests on this device and resend originals if needed. No new actions will be created.")}</p>
    <button type="button" disabled={status() === "working"} onClick={resume}>
      {tr("继续核对待发请求", "Continue saved requests")}
    </button>
    <Show when={status()}><p role="status">{({
      working: tr("正在核对签名回执…", "Checking signed receipts…"),
      reconciled: tr("已核对，当前没有待发请求。", "Reconciled. No requests remain in the queue."),
      pending: tr("仍有原件等待服务端确认。", "Some originals still need server confirmation."),
      unknown: tr("无法确认结果。请核对账号、本机存储和服务连接后重试。",
        "Result unconfirmed. Check your account, local storage and connection before retrying."),
    })[status()]}</p></Show>
  </section>;
}
