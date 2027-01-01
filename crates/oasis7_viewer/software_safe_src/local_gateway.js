const byId = id => document.getElementById(id);
const buttons = document.querySelectorAll(".controls button");

const LOCALE_PREFIX = "oasis7.viewer.locale.v1";
function normalizeLocaleTag(raw) {
  const value = String(raw || "").trim().toLowerCase();
  if (value === "zh" || value.startsWith("zh-") || value.startsWith("zh_")) return "zh";
  if (value === "en" || value.startsWith("en-") || value.startsWith("en_")) return "en";
  return null;
}
function storageSegment() {
  const pathname = location.pathname || "/";
  return pathname === "/" || pathname === "/viewer.html" ? "viewer" : pathname;
}
function persistGatewayLocale(locale) {
  try {
    localStorage.setItem(`${LOCALE_PREFIX}:${storageSegment()}`, locale);
  } catch (_) {}
}
function detectInitialGatewayLocale() {
  try {
    for (const key of [`${LOCALE_PREFIX}:${storageSegment()}`, `${LOCALE_PREFIX}:viewer`, "oasis7:viewer:ui-locale:viewer"]) {
      const matched = normalizeLocaleTag(localStorage.getItem(key));
      if (matched) return matched;
    }
    const rawPrefs = localStorage.getItem("oasis7.viewer.preferences.v1");
    if (rawPrefs) {
      const direct = normalizeLocaleTag(rawPrefs);
      if (direct) return direct;
      const parsed = JSON.parse(rawPrefs);
      const fromJson = normalizeLocaleTag(parsed?.uiLocale ?? parsed?.locale);
      if (fromJson) return fromJson;
    }
  } catch (_) {}
  try {
    const tags = Array.isArray(navigator.languages) && navigator.languages.length > 0
      ? navigator.languages
      : [navigator.language];
    for (const tag of tags) {
      const matched = normalizeLocaleTag(tag);
      if (matched) return matched;
    }
  } catch (_) {}
  return "en";
}

let currentLocale = detectInitialGatewayLocale();
let connectedWorldId = null;
let lastSnapshot = null;
let lastStatus = { key: "reading_identity", count: 0, error: false };

function pickCopy(zh, en) {
  return currentLocale === "zh" ? zh : en;
}

const STATUS_COPY = {
  reading_identity: () => pickCopy("正在读取本地身份…", "Reading local identity…"),
  verifying_world: () => pickCopy("正在核对世界与签名…", "Verifying world and signatures…"),
  retained_after_op: n => pickCopy(
    "还有 " + n + " 个操作待确认，请稍后恢复。",
    (n === 1 ? "1 action" : n + " actions") + " still awaiting confirmation; resume shortly.",
  ),
  delegated_ready: () => pickCopy("已授权，可以建造冶炼炉。", "Authorized. Ready to build the smelter."),
  verified_pending_refreshed: () => pickCopy("已核对待确认操作并刷新资源。", "Verified pending actions and refreshed resources."),
  verified_snapshot: () => pickCopy("已验证此世界的资源快照。", "Verified resource snapshot for this world."),
  gateway_reconnecting: () => pickCopy(
    "网关连接中断，正在重新核对资源。不会自动提交操作。",
    "Gateway connection interrupted; re-verifying resources. No action will be submitted automatically.",
  ),
  binding_changed: () => pickCopy(
    "世界或身份已变化。请从启动器使用原浏览器配置重新进入。",
    "World or identity changed. Re-enter from the Launcher using the original browser profile.",
  ),
  session_missing: () => pickCopy("请先授权建造。", "Authorize construction first."),
  delegate_pending: () => pickCopy(
    "上次授权尚未确认。再次点击授权可恢复原请求。",
    "Previous authorization is unconfirmed. Click Authorize Build again to recover the original request.",
  ),
  outbox_uninitialized: () => pickCopy("授权尚未完成。请再次点击授权。", "Authorization is incomplete. Click Authorize Build again."),
  action_exists: () => pickCopy(
    "首次建造已提交过。请恢复待确认操作或刷新资源。",
    "The first build was already submitted. Resume pending actions or refresh resources.",
  ),
  agent_busy: () => pickCopy("其他标签页正在处理此世界的操作。", "Another tab is currently processing an action for this world."),
  verify_failed: () => pickCopy(
    "未能核实结果。请检查启动器连接，再恢复待确认操作。",
    "Could not verify the outcome. Check the Launcher connection, then resume pending actions.",
  ),
  startup_read_unavailable: () => pickCopy(
    "本地世界网关暂时不可达。请确认启动器仍在运行，然后点击“刷新资源”重试。",
    "Local world gateway is temporarily unreachable. Confirm the Launcher is running, then click \"Refresh Resources\" to retry.",
  ),
  owner_key_missing: () => pickCopy(
    "此浏览器配置中缺少原本地世界签名密钥。请使用绑定时的原浏览器配置从启动器重新打开。",
    "Original local world signing key is missing in this browser profile. Reopen from the Launcher using the enrolled browser profile.",
  ),
  owner_key_mismatch: () => pickCopy(
    "此浏览器的本地签名密钥与当前本地世界所有者不一致（可能世界已重建）。请从启动器重新打开或绑定。",
    "This browser's local signing key does not match the current local world owner (the world may have been recreated). Reopen or enroll from the Launcher.",
  ),
  startup_failed: () => pickCopy(
    "无法核实本地身份或世界配置。请从启动器使用原浏览器配置重新进入。",
    "Cannot verify local identity or world configuration. Re-enter from the Launcher using the original browser profile.",
  ),
};

function renderStatus() {
  const formatter = STATUS_COPY[lastStatus.key] || STATUS_COPY.verify_failed;
  const statusNode = byId("status");
  if (!statusNode) return;
  statusNode.textContent = formatter(lastStatus.count);
  statusNode.toggleAttribute("data-error", Boolean(lastStatus.error));
  statusNode.setAttribute("role", lastStatus.error ? "alert" : "status");
}

function setStatus(key, { count = 0, error = false } = {}) {
  lastStatus = { key, count, error };
  renderStatus();
}

function clearSnapshot() {
  lastSnapshot = null;
  for (const id of ["electricity", "data", "simulation", "sequence"]) byId(id).textContent = "—";
  byId("tick").textContent = pickCopy("等待签名快照", "Awaiting signed snapshot");
  byId("pending").textContent = "";
}

function draw(snapshot) {
  lastSnapshot = snapshot;
  const { view, continuation } = snapshot;
  byId("electricity").textContent = view.electricity;
  byId("data").textContent = view.data;
  byId("simulation").textContent = view.simulation_tick;
  byId("sequence").textContent = view.last_committed_seq ?? pickCopy("暂无", "None");
  byId("tick").textContent = pickCopy(
    "签名快照 · 提交时刻 " + view.commit_tick,
    "Signed snapshot · Commit tick " + view.commit_tick,
  );
  byId("pending").textContent = continuation.oldEpochRequiresProof.length
    ? pickCopy("旧会话仍需签名证明，请保留本机数据。", "A previous session still requires signed proof; keep local browser data.")
    : continuation.retained
    ? pickCopy(
      "本机还有 " + continuation.retained + " 个原件待确认。请点击“恢复待确认操作”。",
      (continuation.retained === 1 ? "1 signed original" : continuation.retained + " signed originals")
        + " pending confirmation on this device. Click \"Resume Pending Actions\".",
    )
    : "";
}

function renderLocaleChrome() {
  const isZh = currentLocale === "zh";
  document.documentElement.lang = isZh ? "zh-CN" : "en";
  document.title = isZh ? "Oasis7 · 本地工坊" : "Oasis7 · Local Workshop";
  const staticPairs = [
    ["workshop-label", "本地工坊", "Local Workshop"],
    ["builder-label", "建造者", "Builder"],
    ["observations", "资源与进度", "Resources & Progress"],
    ["electricity-label", "电力", "Electricity"],
    ["data-label", "数据", "Data"],
    ["simulation-label", "模拟时刻", "Simulation Tick"],
    ["sequence-label", "最近提交序号", "Last Committed Sequence"],
    ["construction", "建造初级冶炼炉", "Build Starter Smelter"],
    [
      "construction-cost",
      "首次建造消耗 22 份材料和 10 电力。授权有效期为 100 个提交时刻，支出上限为 32。",
      "The first build spends 22 materials and 10 electricity. Authorization lasts 100 commit ticks with a spend cap of 32.",
    ],
    [
      "construction-recovery",
      "重新连接时只刷新资源。点击“恢复待确认操作”会核对回执，并按需重发已签名的原件。",
      "Reconnecting only refreshes resources. Clicking \"Resume Pending Actions\" verifies receipts and resends signed originals if needed.",
    ],
    ["delegate", "授权建造", "Authorize Build"],
    ["intent", "建造冶炼炉", "Build Smelter"],
    ["continue", "恢复待确认操作", "Resume Pending Actions"],
    ["view", "刷新资源", "Refresh Resources"],
    [
      "gateway-footer",
      "签名密钥保存在此浏览器中。请使用同一浏览器配置进入世界，并保留站点数据。",
      "Signing keys stay in this browser. Enter the world with the same browser profile and keep site data.",
    ],
  ];
  for (const [id, zh, en] of staticPairs) {
    const node = byId(id);
    if (node) node.textContent = isZh ? zh : en;
  }
  const toggle = byId("locale-toggle");
  if (toggle) {
    toggle.textContent = isZh ? "English" : "中文";
    toggle.setAttribute("aria-label", isZh ? "Switch to English" : "切换到简体中文");
  }
  if (connectedWorldId == null && byId("world")) {
    byId("world").textContent = pickCopy("正在连接…", "Connecting…");
  }
  if (lastSnapshot) draw(lastSnapshot);
  else clearSnapshot();
  renderStatus();
}

renderLocaleChrome();
byId("locale-toggle")?.addEventListener("click", () => {
  currentLocale = currentLocale === "zh" ? "en" : "zh";
  persistGatewayLocale(currentLocale);
  renderLocaleChrome();
});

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
  connectedWorldId = config.world.world_id;
  byId("world").textContent = connectedWorldId;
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
    setStatus("verifying_world");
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
          if (result?.retained) setStatus("retained_after_op", { count: result.retained });
          else if (operation === "delegate") setStatus("delegated_ready");
          else if (operation === "intent" || operation === "continue") setStatus("verified_pending_refreshed");
          else setStatus("verified_snapshot");
        } finally { signal.removeEventListener("abort", close); close(); }
      });
    } catch (error) {
      if (signal.aborted) return;
      clearSnapshot();
      // Reconnect only with fresh, signed GETs. An interrupted write must
      // never be turned into an implicit Continue or a new paid action.
      if (operation === "view" && error?.code === "read_unavailable" && attempt < delays.length) {
        setStatus("gateway_reconnecting");
        retry = setTimeout(() => perform("view", attempt + 1), delays[attempt]);
        return;
      }
      const known = new Set([
        "binding_changed",
        "session_missing",
        "delegate_pending",
        "outbox_uninitialized",
        "action_exists",
        "agent_busy",
      ]);
      setStatus(known.has(error?.code) ? error.code : "verify_failed", { error: true });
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

start().catch(error => {
  if (error?.code === "read_unavailable") {
    setStatus("startup_read_unavailable", { error: true });
    const refreshButton = byId("view");
    if (refreshButton) {
      refreshButton.disabled = false;
      refreshButton.addEventListener("click", () => location.reload(), { once: true });
    }
    return;
  }
  if (error?.code === "owner_key_missing" || error?.code === "owner_key_mismatch") {
    setStatus(error.code, { error: true });
    return;
  }
  setStatus("startup_failed", { error: true });
});
