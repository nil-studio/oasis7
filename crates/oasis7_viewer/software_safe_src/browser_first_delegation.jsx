import { createSignal, onCleanup, Show } from "solid-js";
import { inspectBrowserResources, submitFirstBrowserOperation } from "./browser_orthogonal_recovery.js";
import { FIRST_DELEGATION } from "./orthogonal_browser_session.js";
import { ensureModelConnectionStyles } from "./model_connection_styles.js";

export function BrowserFirstDelegation(props) {
  ensureModelConnectionStyles();
  const { tr, entry, approved } = props;
  const [consent, setConsent] = createSignal(false);
  const [registered, setRegistered] = createSignal(false);
  const [status, setStatus] = createSignal("");
  const [snapshot, setSnapshot] = createSignal(null);
  const [reading, setReading] = createSignal(false);
  const [readError, setReadError] = createSignal(false);
  const binding = () => ({
    config: props.config, accountId: props.accountId, agentId: approved.agentId, ownerKey: props.ownerKey,
    verify: () => entry.verifyFirstDelegation(approved),
  });
  let active;
  onCleanup(() => active?.abort());
  const working = () => status() === "working" || reading();
  async function inspect() {
    if (active) return;
    const controller = active = new AbortController();
    setConsent(false);
    setSnapshot(null);
    setReading(true);
    setReadError(false);
    try {
      const result = await inspectBrowserResources(controller.signal, binding());
      if (!controller.signal.aborted) setSnapshot(result);
    } catch {
      if (!controller.signal.aborted) setReadError(true);
    } finally {
      controller.abort();
      active = null;
      setReading(false);
    }
  }
  async function submit() {
    if (active || !consent()) return;
    const controller = active = new AbortController();
    const operation = registered() ? "intent" : "delegate";
    setConsent(false);
    setStatus("working");
    setSnapshot(null);
    setReadError(false);
    try {
      const result = await submitFirstBrowserOperation(controller.signal, binding(), operation);
      if (controller.signal.aborted) return;
      setRegistered(result === "registered");
      setStatus(result);
    } catch (error) {
      if (controller.signal.aborted) return;
      const code = error?.code;
      if (["agent_busy", "locks_unavailable"].includes(code)) setStatus("busy");
      else if (["legacy_state_unknown", "legacy_migration_required"].includes(code)) setStatus("blocked");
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
    <button type="button" aria-busy={reading() ? "true" : undefined} disabled={working()} onClick={inspect}>
      {reading() ? tr("核对签名中…", "Verifying signatures…") : tr("读取签名资源快照", "Read signed resources")}
    </button>
    <Show when={readError()}><p role="alert">{tr("无法核实资源。请检查当前账号、委托和网关连接。", "Could not verify resources. Check your account, delegation and gateway connection.")}</p></Show>
    <Show keyed when={snapshot()}>{({ view, continuation }) =>
      <div role="status">
        <p>{tr("提交时刻", "Commit tick")} {view.commit_tick} · {tr("电力", "Electricity")} {view.electricity} · {tr("数据", "Data")} {view.data}</p>
        <Show when={continuation.retained}>
          <p>{tr("本机仍有待确认的签名原件。请使用“继续核对待发请求”。", "Signed originals are still pending on this device. Use Continue saved requests.")}</p>
        </Show>
      </div>}
    </Show>
    <Show when={!finished()}>
      <p class="model-connection-panel__compact-strip" data-testid="first-delegation-quota-strip">
        {registered()
          ? tr("单次建厂投入上限：12 结构框架 · 4 加热线圈 · 6 耐火砖 · 10 电力", "Build cap: 12 frames · 4 coils · 6 bricks · 10 electricity")
          : `${tr("委托期限与累计额度", "Delegation lifetime & quota")}: ${FIRST_DELEGATION.lifetimeTicks} ticks · ${FIRST_DELEGATION.maxQuotaSpend}`}
      </p>
      <label>
        <input type="checkbox" checked={consent()} disabled={working()} onChange={event => setConsent(event.currentTarget.checked)} />
        {registered()
          ? tr("确认提交 1 次冶炼厂 MK1 建设（原件可由继续核对重发）。", "Submit one Smelter MK1 build (saved original can resend via Continue).")
          : tr("登记或核对本世界本机委托（不自动建厂）。", "Register or verify local delegation in this world (no auto-build).")}
      </label>
      <button type="button" aria-busy={status() === "working" ? "true" : undefined} disabled={working() || !consent()} onClick={submit}>
        {registered() ? tr("签名并提交冶炼厂建设", "Sign and submit Smelter build")
          : tr("登记或核对首次委托", "Register or verify first delegation")}
      </button>
    </Show>
    <Show when={status()}><p role={["working", "registered", "reconciled"].includes(status()) ? "status" : "alert"}>{({
      working: tr("正在核对世界和签名…", "Verifying the world and signatures…"),
      registered: tr("委托已确认。尚未提交建设。", "Delegation verified. This step did not submit a build."),
      reconciled: tr("签名请求已核对。请查看世界中的建设结果。", "Request reconciled. Check the build outcome in the world."),
      busy: tr("无法独占此操作。请关闭其他执行页面并确认浏览器支持锁。", "Exclusive access is unavailable. Close other active tabs and check browser lock support."),
      blocked: tr("无法确认旧托管执行已停用。请部署方核实后再继续。", "Ask the deployment operator to confirm hosted execution is disabled before continuing."),
      changed: tr("玩家或世界绑定已变化。请重新核对登录和原件。", "Player or world binding changed. Verify your account and saved requests."),
      other: tr("已有其他委托或委托即将过期。不会自动替换，请在原设备核对。", "A different delegation exists or this one is expiring. Check the original device. No delegation was replaced."),
      pending: tr("建设结果未确认。请先“继续核对待发请求”，再查看世界结果。空队列不能证明建设成功，请勿重复提交。", "Build unconfirmed. Use Continue saved requests and check the world. An empty queue does not prove success. Do not submit another build."),
      old_epoch_proof: tr("旧会话仍需签名证明，请保留原件。", "Earlier sessions still require signed proof. Keep your originals."),
      unknown: tr("尚未确认委托。请保留本机数据，重新核对登记结果。", "Delegation unconfirmed. Keep your browser data and verify registration again."),
    })[status()]}</p></Show>
  </section>;
}
