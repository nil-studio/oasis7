import { createSignal, onCleanup, Show } from "solid-js";
import { continueBrowserOutbox } from "./browser_orthogonal_recovery.js";

// Only local, actionable failures can select a message. An error can never
// claim a signed success, and raw issuer or storage details stay off screen.
const knownFailures = new Set([
  "account_changed", "sign_in_required", "identity_missing", "session_missing",
  "delegate_pending", "revoke_pending", "outbox_uninitialized", "outbox_recovery_required",
  "agent_busy", "locks_unavailable", "legacy_run_active", "legacy_migration_required", "legacy_state_unknown",
]);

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
    } catch (failure) {
      if (!operation.signal.aborted) setStatus(knownFailures.has(failure?.code) ? failure.code : "unknown");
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
      sign_in_required: tr("请用保存请求时的账号登录，再核对。", "Sign in with the account that saved these requests, then retry."),
      account_changed: tr("核对时账号已切换。请切回原账号后再核对。", "The account changed. Switch back to the original account and retry."),
      identity_missing: tr("未找到此账号在当前世界的本机玩家身份。请在原设备和浏览器中继续。", "No local player identity was found for this account and world. Use the original browser on the original device."),
      session_missing: tr("本机尚无可继续的委托会话。请先核对原设备和账号。", "No saved delegation is available here. Check the original device and account."),
      delegate_pending: tr("委托登记原件仍待确认。请先核对登记结果，不要重复登记。", "The original delegation is awaiting confirmation. Check its outcome before registering again."),
      revoke_pending: tr("撤销委托的原件仍待确认。请先核对撤销结果。", "The original revocation is awaiting confirmation. Check its outcome before continuing."),
      outbox_uninitialized: tr("此会话尚未完成发件箱初始化。请先核对原会话。", "Outbox setup is incomplete. Check the original session first."),
      outbox_recovery_required: tr("无法核对本机发件箱。请保留本机数据，恢复原记录后再试。", "The local Outbox could not be verified. Keep browser data and restore the original records before retrying."),
      agent_busy: tr("另一个页面正在处理本账号的原件。请稍后再试。", "Another tab is handling these requests. Try again later."),
      locks_unavailable: tr("浏览器无法独占发送，已保留原件。", "Browser locking is unavailable. Originals have been retained."),
      legacy_run_active: tr("旧托管执行仍在运行，已暂停重发。请先停止旧执行，再核对原件。", "A hosted run is still active. Stop it before retrying the saved requests."),
      legacy_migration_required: tr("服务仍允许旧托管执行，已暂停重发。请等部署方关闭旧执行后再试。", "Hosted execution is still enabled. Retry when the deployment has disabled it."),
      legacy_state_unknown: tr("无法确认旧托管执行已停止，已暂停重发。请稍后再核对。", "Could not confirm that hosted execution stopped. Replay is paused. Check again later."),
      old_epoch_proof: tr("旧会话原件仍需服务端证明。请保留数据，待证明可用后再核对。", "Earlier sessions still need server proof. Keep browser data and retry when proof is available."),
      unknown: tr("无法确认结果。请核对账号、本机存储和服务连接后重试。",
        "Result unconfirmed. Check your account, local storage and connection before retrying."),
    })[status()]}</p></Show>
  </section>;
}
