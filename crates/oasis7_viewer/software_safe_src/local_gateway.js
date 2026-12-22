const byId = id => document.getElementById(id);
const buttons = document.querySelectorAll("button");
function message(text, error = false) {
  byId("status").textContent = text;
  byId("status").toggleAttribute("data-error", error);
}

function clearSnapshot() {
  for (const id of ["electricity", "data", "simulation", "sequence"]) byId(id).textContent = "—";
  byId("tick").textContent = "等待签名快照";
  byId("pending").textContent = "";
}

function draw({ view, continuation }) {
  byId("electricity").textContent = view.electricity;
  byId("data").textContent = view.data;
  byId("simulation").textContent = view.simulation_tick;
  byId("sequence").textContent = view.last_committed_seq ?? "暂无";
  byId("tick").textContent = "签名快照 · 提交时刻 " + view.commit_tick;
  byId("pending").textContent = continuation.oldEpochRequiresProof.length
    ? "旧会话仍需签名证明，请保留本机数据。"
    : continuation.retained ? "本机还有 " + continuation.retained + " 个原件待确认。请点击“恢复待确认操作”。" : "";
}

function sameBinding(initial, now) {
  return initial.servicePublicKey === now.servicePublicKey && initial.ownerPublicKey === now.ownerPublicKey
    && initial.agentId === now.agentId && initial.playerId === now.playerId
    && initial.world.world_id === now.world.world_id && initial.world.genesis_digest === now.world.genesis_digest;
}

async function start() {
  // The bounded gateway admits one stream per connection. Chromium may
  // exhaust its REFUSED_STREAM retries when it discovers sibling imports
  // simultaneously. Load dependencies in order before importing consumers.
  const style = document.createElement("link");
  style.rel = "stylesheet";
  style.href = "/local_gateway.css";
  await new Promise((resolve, reject) => {
    style.onload = resolve;
    style.onerror = reject;
    document.head.append(style);
  });
  const { localConfig, localOwner } = await import("./local_gateway_config.js");
  await import("./browser_game_protocol.js");
  await import("./orthogonal_browser_control.js");
  await import("./orthogonal_browser_outbox.js");
  await import("./orthogonal_browser_client.js");
  const { openBrowserDelegatedSession } = await import("./orthogonal_browser_session.js");
  const config = await localConfig();
  const master = await localOwner(config);
  const endpoint = location.origin;
  const actor = master.publicKeyHex.match(/../g).map(byte => parseInt(byte, 16));
  const partitionJson = JSON.stringify({ world: config.world, service: config.servicePublicKey, actor });
  const lockKey = JSON.stringify([config.world.world_id, config.world.genesis_digest, config.servicePublicKey, master.publicKeyHex]);
  const lifetime = new AbortController();
  const { signal } = lifetime;
  const delays = [1000, 3000, 8000];
  let retry, reconnect = false;
  window.addEventListener("pagehide", () => { lifetime.abort(); clearTimeout(retry); }, { once: true });
  window.addEventListener("pageshow", event => { if (event.persisted) location.reload(); });
  byId("world").textContent = config.world.world_id;
  byId("agent").textContent = config.agentId;
  let busy = false;
  async function checkBinding() {
    signal.throwIfAborted();
    if (!sameBinding(config, await localConfig())
      || (await localOwner(config)).publicKeyHex !== master.publicKeyHex) {
      throw Object.assign(new Error("binding changed"), { code: "binding_changed" });
    }
    signal.throwIfAborted();
  }
  async function perform(operation, attempt = 0) {
    if (busy || signal.aborted) return;
    clearTimeout(retry);
    busy = true;
    for (const button of buttons) button.disabled = true;
    message("正在核对世界与签名…");
    try {
      await navigator.locks.request("oasis7:browser-outbox:" + lockKey, { mode: "exclusive", ifAvailable: true }, async lock => {
        if (!lock) throw Object.assign(new Error("busy"), { code: "agent_busy" });
        await checkBinding();
        const guard = async kind => {
          signal.throwIfAborted();
          if (["authority", "resume", "view"].includes(kind)) return;
          if (kind !== (operation === "continue" ? "intent" : operation)) throw new Error("unexpected operation");
          await checkBinding();
        };
        signal.throwIfAborted();
        const session = await openBrowserDelegatedSession({ endpoint, partitionJson, timeoutMs: 30000 }, master,
          { createNew: operation === "delegate" });
        const close = () => session.close();
        signal.addEventListener("abort", close, { once: true });
        try {
          signal.throwIfAborted();
          let result;
          if (operation === "delegate") {
            await session.registerFirst(guard);
          } else if (operation === "intent") {
            result = await session.executeFirst({
              action_id: "build_factory_smelter_mk1", target_agent_id: config.agentId,
              actor_agent_id: null, player_id: config.playerId, public_key: null, auth: null,
            }, guard);
          } else if (operation === "continue") {
            result = await session.continueExisting(guard);
          }

          // Viewing never posts an intent, resumes a pending registration or
          // clears an original. Session progress alone cannot prove a receipt.
          const snapshot = await session.inspectResources(config.agentId, guard);
          await checkBinding();
          draw(snapshot);
          if (result?.retained) message("还有 " + result.retained + " 个操作待确认，请稍后恢复。");
          else if (operation === "delegate") message("已授权，可以建造冶炼炉。");
          else if (operation === "intent" || operation === "continue") message("已核对待确认操作并刷新资源。");
          else message("已验证此世界的资源快照。");
        } finally { signal.removeEventListener("abort", close); close(); }
      });
    } catch (error) {
      if (signal.aborted) return;
      clearSnapshot();
      // Reconnect only with fresh, signed GETs. An interrupted write must
      // never be turned into an implicit Continue or a new paid action.
      if (operation === "view" && error?.code === "read_unavailable" && attempt < delays.length) {
        message("网关连接中断，正在重新核对资源。不会自动提交操作。");
        retry = setTimeout(() => perform("view", attempt + 1), delays[attempt]);
        return;
      }
      const known = {
        binding_changed: "世界或身份已变化。请从启动器使用原浏览器配置重新进入。",
        session_missing: "请先授权建造。",
        delegate_pending: "上次授权尚未确认。再次点击授权可恢复原请求。",
        outbox_uninitialized: "授权尚未完成。请再次点击授权。",
        action_exists: "首次建造已提交过。请恢复待确认操作或刷新资源。",
        agent_busy: "其他标签页正在处理此世界的操作。",
      };
      message(known[error?.code] ?? "未能核实结果。请检查启动器连接，再恢复待确认操作。", true);
    } finally {
      busy = false;
      for (const button of buttons) button.disabled = signal.aborted;
      if (reconnect) {
        reconnect = false;
        void perform("view");
      }
    }
  }
  window.addEventListener("online", () => {
    if (busy) reconnect = true;
    else void perform("view");
  }, { signal });
  for (const button of buttons) button.addEventListener("click", () => perform(button.id), { signal });
  await perform("view");
}

start().catch(() => {
  message("无法核实本地身份或世界配置。请从启动器使用原浏览器配置重新进入。", true);
});
