import { createSignal, onCleanup, Show } from "solid-js";
import { submitFirstBrowserOperation } from "./browser_orthogonal_recovery.js";
import { FIRST_DELEGATION } from "./orthogonal_browser_session.js";

export function BrowserFirstDelegation(props) {
  const { tr, entry, approved } = props;
  const [consent, setConsent] = createSignal(false);
  const [registered, setRegistered] = createSignal(false);
  const [status, setStatus] = createSignal("");
  let active;
  onCleanup(() => active?.abort());
  const working = () => status() === "working";
  async function submit() {
    if (active || !consent()) return;
    const controller = active = new AbortController();
    const operation = registered() ? "intent" : "delegate";
    setConsent(false);
    setStatus("working");
    try {
      const result = await submitFirstBrowserOperation(controller.signal, {
        config: props.config, accountId: props.accountId, agentId: approved.agentId, ownerKey: props.ownerKey,
        verify: () => entry.verifyFirstDelegation(approved),
      }, operation);
      if (controller.signal.aborted) return;
      setRegistered(result === "registered");
      setStatus(result);
    } catch (error) {
      if (controller.signal.aborted) return;
      const code = error?.code;
      if (["agent_busy", "locks_unavailable"].includes(code)) setStatus("busy");
      else if (["legacy_run_active", "legacy_state_unknown", "legacy_migration_required"].includes(code)) setStatus("blocked");
      else if (["account_changed", "binding_changed", "owner_mismatch", "owner_original_scope_changed"].includes(code)) setStatus("changed");
      else if (code === "session_exists" || code === "session_expiring") setStatus("other");
      else if (operation === "intent" || code === "action_exists") setStatus("pending");
      else setStatus("unknown");
    } finally {
      controller.abort();
      active = null;
    }
  }
  const finished = () => ["pending", "reconciled", "old_epoch_proof", "other", "changed"].includes(status());
  return <section class="stack" aria-label={tr("首厂签名委托", "First factory delegation")}>
    <h3>{tr("使用本机委托建设首厂", "Build your first factory with a local delegation")}</h3>
    <p>{tr("当前世界和 Agent", "World and Agent")}: {props.config.world.world_id} · {approved.agentId}</p>
    <Show when={!finished()}>
      <label>
        <input type="checkbox" checked={consent()} disabled={working()} onChange={event => setConsent(event.currentTarget.checked)} />
        {registered()
          ? tr("确认提交一次冶炼厂 MK1 建设，最多消耗 12 个结构框架、4 个加热线圈、6 块耐火砖和 10 电力。请求保存后可由继续核对重发原件。",
            "Submit one Smelter MK1 build using up to 12 structural frames, 4 heat coils, 6 refractory bricks and 10 electricity. Continue can resend the saved original.")
          : tr("仅登记或核对此世界的本机委托，授权游戏动作与签名读取。不会自动建设。有效期和累计额度上限",
            "Register or verify a local delegation for gameplay and signed reads in this world. Building requires separate confirmation. Lifetime and total quota limit")
            + " · " + FIRST_DELEGATION.lifetimeTicks + " ticks · " + FIRST_DELEGATION.maxQuotaSpend}
      </label>
      <button type="button" disabled={working() || !consent()} onClick={submit}>
        {registered() ? tr("签名并提交冶炼厂建设", "Sign and submit Smelter build")
          : tr("登记或核对首次委托", "Register or verify first delegation")}
      </button>
    </Show>
    <Show when={status()}><p role="status">{({
      working: tr("正在核对世界和签名…", "Verifying the world and signatures…"),
      registered: tr("委托已确认。尚未提交建设。", "Delegation verified. This step did not submit a build."),
      reconciled: tr("签名请求已核对。请查看世界中的建设结果。", "Request reconciled. Check the build outcome in the world."),
      busy: tr("无法独占此操作。请关闭其他执行页面并确认浏览器支持锁。", "Exclusive access is unavailable. Close other active tabs and check browser lock support."),
      blocked: tr("无法确认旧托管执行已停止。请先核对并停止旧执行，再核对原件。", "Hosted execution may still be active. Check and stop it before reconciling originals."),
      changed: tr("玩家或世界绑定已变化。请重新核对登录和原件。", "Player or world binding changed. Verify your account and saved requests."),
      other: tr("已有其他委托或委托即将过期。不会自动替换，请在原设备核对。", "A different delegation exists or this one is expiring. Check the original device. No delegation was replaced."),
      pending: tr("建设结果未确认。请先“继续核对待发请求”，再查看世界结果。空队列不能证明建设成功，请勿重复提交。", "Build unconfirmed. Use Continue saved requests and check the world. An empty queue does not prove success. Do not submit another build."),
      old_epoch_proof: tr("旧会话仍需签名证明，请保留原件。", "Earlier sessions still require signed proof. Keep your originals."),
      unknown: tr("尚未确认委托。请保留本机数据，重新核对登记结果。", "Delegation unconfirmed. Keep your browser data and verify registration again."),
    })[status()]}</p></Show>
  </section>;
}
