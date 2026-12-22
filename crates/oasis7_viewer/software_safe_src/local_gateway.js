const byId = id => document.getElementById(id);
const buttons = document.querySelectorAll("button");
function message(text, error = false) {
  byId("status").textContent = text;
  byId("status").toggleAttribute("data-error", error);
}

function draw(view) {
  byId("electricity").textContent = view.electricity;
  byId("data").textContent = view.data;
  byId("simulation").textContent = view.simulation_tick;
  byId("sequence").textContent = view.last_committed_seq ?? "暂无";
  byId("tick").textContent = "签名快照 · 提交时刻 " + view.commit_tick;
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
  window.addEventListener("pagehide", () => lifetime.abort(), { once: true });
  window.addEventListener("pageshow", event => { if (event.persisted) location.reload(); });
  byId("world").textContent = config.world.world_id;
  byId("agent").textContent = config.agentId;
  let busy = false;
  async function perform(operation) {
    if (busy) return;
    busy = true;
    for (const button of buttons) button.disabled = true;
    message("正在核对世界与签名…");
    try {
      await navigator.locks.request("oasis7:browser-outbox:" + lockKey, { mode: "exclusive", ifAvailable: true }, async lock => {
        if (!lock) throw Object.assign(new Error("busy"), { code: "agent_busy" });
        const signal = lifetime.signal;
        const guard = async kind => {
          signal.throwIfAborted();
          if (["authority", "resume", "view"].includes(kind)) return;
          if (kind !== (operation === "continue" ? "intent" : operation)
            || !sameBinding(config, await localConfig())
            || (await localOwner(config)).publicKeyHex !== master.publicKeyHex) throw new Error("binding changed");
          signal.throwIfAborted();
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
          if (result?.retained) {
            message("还有 " + result.retained + " 个操作待确认，请稍后恢复。");
            return;
          }
          // Viewing never posts an intent, resumes a pending registration or
          // clears an original. Session progress alone cannot prove a receipt.
          const view = await session.view(config.agentId, guard);
          draw(view);
          if (operation === "delegate") message("已授权，可以建造冶炼炉。");
          else if (operation === "intent" || operation === "continue") message("已核对待确认操作并刷新资源。");
          else message("已验证此世界的资源快照。");
        } finally { signal.removeEventListener("abort", close); close(); }
      });
    } catch (error) {
      const known = {
        session_missing: "请先授权建造。",
        delegate_pending: "上次授权尚未确认。再次点击授权可恢复原请求。",
        outbox_uninitialized: "授权尚未完成。请再次点击授权。",
        action_exists: "首次建造已提交过。请恢复待确认操作或刷新资源。",
        agent_busy: "其他标签页正在处理此世界的操作。",
      };
      message(known[error?.code] ?? "未能核实结果。请检查启动器连接，再恢复待确认操作。", true);
    } finally {
      busy = false;
      for (const button of buttons) button.disabled = false;
    }
  }
  for (const button of buttons) button.addEventListener("click", () => perform(button.id));
  await perform("view");
}

start().catch(() => {
  message("无法核实本地身份或世界配置。请从启动器使用原浏览器配置重新进入。", true);
});
